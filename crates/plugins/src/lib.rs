//! Services from plugins. What such a service is, the program reads from its
//! `plugin.toml` (likes_core::plugins); this crate runs its `plugin.wasm` and offers it
//! as a [`Connector`], so nothing else knows a plugin from a built-in service. The
//! contract with the code is plugins/wit/plugin.wit.

mod net;
mod package;
mod runtime;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use likes_core::model::{AuthMode, MediaKind, MediaRef, Platform, Post, Source};
use likes_core::protocol::{PluginCheck, PluginState};
use likes_core::secrets::Credential;
use likes_core::service::manifest::{Client, Described, Manifest};
use likes_providers::connector::{self, ClientAuth, Connector, OAuthFlow};
use likes_providers::{FileRequest, Page, Provider, ProviderError};

use exports::likes_sync::plugin::service::{Error, Session};
use likes_sync::plugin::{host, types};
use runtime::{Runtime, limited};

pub use host::{HttpError, Response};
pub use net::{Allowed, Net};
pub use package::Unpacked;

wasmtime::component::bindgen!({
    path: "../../plugins/wit",
    world: "plugin",
    imports: { default: async },
    exports: { default: async },
});

/// Most posts on a page.
const MAX_POSTS: usize = 1000;
/// Most bytes a plugin may keep with the sign-in.
const MAX_SESSION: usize = 64 << 10;

/// The plugins that are on.
static RUNNING: Mutex<Vec<Arc<Service>>> = Mutex::new(Vec::new());

/// Reads the plugins and makes their services work.
pub fn start() {
    reload(None);
    for p in likes_core::plugins::list().plugins {
        match p.state {
            PluginState::On => tracing::info!("plugin {} {}", p.name, p.version),
            PluginState::Off => tracing::info!("plugin {} {}: off", p.name, p.version),
            PluginState::OtherVersion => tracing::warn!(
                "plugin left out: {}: made for another version of the program",
                p.name
            ),
            PluginState::Broken(reason) => tracing::warn!("plugin left out: {}: {reason}", p.name),
        }
    }
}

/// Reads the plugins again after a change. `changed`: the id of the one with new code;
/// the others go on with what they have compiled.
pub fn reload(changed: Option<&str>) {
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut old = std::mem::take(&mut *running);
    if let Some(id) = changed {
        old.retain(|s| s.manifest().id != id);
    }
    for p in likes_core::plugins::load() {
        let manifest = p.described.manifest;
        if let Some(i) = old.iter().position(|s| *s.manifest() == manifest) {
            running.push(old.swap_remove(i));
            continue;
        }
        let manifest = Arc::new(manifest);
        match net::Web::new(&manifest) {
            Ok(web) => {
                running.push(Arc::new(Service::new(manifest, &p.wasm, Arc::new(web))));
            }
            Err(e) => tracing::error!("plugin {}: {e}", manifest.id),
        }
    }
    connector::set_added(running.iter().map(|s| s.clone() as Arc<dyn Connector>).collect());
}

/// Checks a plugin's folder without adding it: the description, the code and whether
/// the two sides understand each other.
pub async fn check(folder: &Path) -> Result<Described> {
    let (plugin, _) = likes_core::plugins::read(folder)?;
    let manifest = Arc::new(plugin.described.manifest.clone());
    let service = Service::new(manifest.clone(), &plugin.wasm, Arc::new(net::Web::new(&manifest)?));
    // refusing the address is an answer too
    let answer = service.addresses(None, "https://example.com/picture.jpg").await;
    if let Err(e) = answer
        && !e.is::<ProviderError>()
    {
        return Err(e);
    }
    Ok(plugin.described)
}

/// Looks at a plugin's file for the user to decide on it.
pub async fn look(package: &[u8]) -> PluginCheck {
    match Unpacked::checked(package).await {
        Ok(new) => {
            let id = new.described.manifest.id.as_str();
            let list = likes_core::plugins::list();
            let installed =
                list.plugins.into_iter().find(|p| p.id.is_some_and(|p| p.as_str() == id));
            PluginCheck::Good {
                installed: installed.map(|p| (p.version, p.hosts)),
                described: Box::new(new.described),
            }
        }
        Err(e) => PluginCheck::Bad(format!("{e:#}")),
    }
}

/// One plugin as a service.
pub struct Service {
    platform: Platform,
    runtime: Arc<Runtime>,
    oauth: Option<&'static OAuthFlow>,
    files: Option<reqwest::Client>,
}

impl Service {
    /// The manifest has been checked. The OAuth part stays in memory for good.
    pub fn new(manifest: Arc<Manifest>, wasm: &Path, net: Arc<dyn Net>) -> Self {
        let keep = |s: &str| -> &'static str { s.to_owned().leak() };
        let oauth = manifest.sign_in.oauth.as_ref().map(|o| {
            let extra: Vec<_> = o.extra.iter().map(|(k, v)| (keep(k), keep(v))).collect();
            &*Box::leak(Box::new(OAuthFlow {
                token_url: keep(&o.token_url),
                client: match o.client {
                    Client::Basic => ClientAuth::Basic,
                    Client::Id => ClientAuth::Id,
                    Client::IdAndSecret => ClientAuth::IdAndSecret,
                },
                scope: keep(&o.scope),
                extra: extra.leak(),
                pkce: o.pkce,
                refusal_signs_out: o.refusal_signs_out,
            }))
        });
        let files = net::file_client(&manifest)
            .inspect_err(|e| tracing::error!("plugin {}: {e}", manifest.id))
            .ok();
        Self {
            platform: Platform::stored(&manifest.id).expect("a checked id"),
            runtime: Arc::new(Runtime::new(manifest, wasm, net)),
            oauth,
            files,
        }
    }

    fn manifest(&self) -> &Manifest {
        &self.runtime.manifest
    }

    async fn addresses(
        &self,
        session: Option<&Session>,
        url: &str,
    ) -> Result<Vec<types::FileRequest>> {
        let (mut store, plugin) = self.runtime.instance().await?;
        let service = plugin.likes_sync_plugin_service();
        let found = limited(service.call_file_requests(&mut store, session, url)).await?;
        Ok(found.map_err(refusal)?)
    }
}

#[async_trait]
impl Connector for Service {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn build(&self, mode: AuthMode, cred: Credential) -> Result<Option<Arc<dyn Provider>>> {
        let ways = &self.manifest().sign_in;
        let has = match mode {
            AuthMode::Cookie => ways.site.is_some(),
            AuthMode::OAuth => ways.oauth.is_some() || ways.app_password.is_some(),
        };
        Ok(has.then(|| {
            Arc::new(Reader {
                platform: self.platform,
                runtime: self.runtime.clone(),
                session: session(self.manifest(), mode, cred),
            }) as Arc<dyn Provider>
        }))
    }

    fn oauth(&self) -> Option<&'static OAuthFlow> {
        self.oauth
    }

    async fn sign_in_with_app_password(&self, name: &str, password: &str) -> Result<Credential> {
        let Some(way) = self.platform.app_password_login() else {
            anyhow::bail!(likes_core::t!(error.no_app_password, platform = self.platform.title()));
        };
        // the account's main password must not reach the plugin
        if !way.looks_right.passes(password.trim()) {
            anyhow::bail!("{}", way.wrong.get());
        }
        let (mut store, plugin) = self.runtime.instance().await?;
        let service = plugin.likes_sync_plugin_service();
        let new = limited(service.call_sign_in(&mut store, name.trim(), password.trim())).await?;
        credential(new.map_err(refusal)?)
    }

    async fn refresh(&self, client_id: &str, cred: &Credential) -> Result<Credential> {
        if self.oauth.is_some() {
            return likes_providers::oauth::refresh_token(self.platform, client_id, cred).await;
        }
        let old = session(self.manifest(), AuthMode::OAuth, cred.clone());
        let (mut store, plugin) = self.runtime.instance().await?;
        let service = plugin.likes_sync_plugin_service();
        let new = limited(service.call_refresh(&mut store, &old)).await?;
        let mut new = credential(new.map_err(refusal)?)?;
        new.username = new.username.or_else(|| cred.username.clone());
        Ok(new)
    }

    async fn file_requests(
        &self,
        login: Option<(AuthMode, Credential)>,
        url: &str,
    ) -> Result<Vec<FileRequest>> {
        let login = login.map(|(mode, cred)| session(self.manifest(), mode, cred));
        let advice = self.addresses(login.as_ref(), url).await?;
        let none = advice.is_empty();
        let mut requests: Vec<FileRequest> = advice
            .into_iter()
            .take(20)
            .filter(|r| is_allowed(self.manifest(), &r.url))
            .map(|r| {
                Ok(FileRequest {
                    headers: net::headers(&r.headers).map_err(|e| anyhow!(e))?,
                    url: r.url,
                    referer: r.referer.map(Into::into),
                    optional: r.optional,
                })
            })
            .collect::<Result<_>>()?;
        if none {
            requests.push(FileRequest::plain(url));
            requests.retain(|r| is_allowed(self.manifest(), &r.url));
        }
        Ok(requests)
    }

    /// Never the program's usual one: it would follow a redirect anywhere.
    fn file_client(&self) -> Option<reqwest::Client> {
        self.files.clone()
    }
}

fn is_allowed(manifest: &Manifest, url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| net::allowed(manifest, &u))
}

/// What the plugin sees of a sign-in: no keys of the user's app, no token it has no use
/// for, and only the cookies it named.
fn session(manifest: &Manifest, mode: AuthMode, cred: Credential) -> Session {
    let named = |name: &str| {
        manifest.sign_in.site.as_ref().is_some_and(|s| {
            s.cookies.iter().chain(&s.optional_cookies).any(|c| c == name)
                || s.account_cookie.as_ref().is_some_and(|c| c.name == name)
        })
    };
    let renews_itself = mode == AuthMode::OAuth && manifest.sign_in.app_password.is_some();
    Session {
        username: cred.username,
        access_token: cred.access_token,
        refresh_token: cred.refresh_token.filter(|_| renews_itself),
        expires_at: cred.expires_at,
        cookies: cred.cookies.into_iter().filter(|(name, _)| named(name)).collect(),
        data: cred.data.into_iter().collect(),
    }
}

fn credential(s: Session) -> Result<Credential> {
    let texts = [&s.username, &s.access_token, &s.refresh_token].into_iter().flatten();
    let pairs = s.data.iter().flat_map(|(k, v)| [k, v]);
    if texts.chain(pairs).map(String::len).sum::<usize>() > MAX_SESSION {
        anyhow::bail!("the plugin keeps too much with the sign-in");
    }
    Ok(Credential {
        username: s.username.map(|n| line(&n, 200)),
        access_token: s.access_token,
        refresh_token: s.refresh_token,
        expires_at: s.expires_at,
        data: s.data.into_iter().collect::<BTreeMap<_, _>>(),
        ..Default::default()
    })
}

fn refusal(e: Error) -> ProviderError {
    match e {
        Error::Auth(text) => ProviderError::Auth(line(&text, 300)),
        Error::RateLimited(secs) => {
            ProviderError::RateLimited(Duration::from_secs(u64::from(secs).clamp(1, 3600)))
        }
        Error::Other(text) => ProviderError::Other(anyhow!(line(&text, 300))),
    }
}

/// A text from a plugin as one line of at most `max` characters.
fn line(s: &str, max: usize) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(max).collect()
}

/// Reads the feeds for one sign-in.
struct Reader {
    platform: Platform,
    runtime: Arc<Runtime>,
    session: Session,
}

impl Reader {
    fn post(&self, p: types::Post) -> Option<Post> {
        if p.id.is_empty() || p.id.len() > 200 || p.id.chars().any(char::is_control) {
            tracing::warn!("plugin {}: a post without a usable id", self.runtime.manifest.id);
            return None;
        }
        let media = p.media.into_iter().filter_map(|m| {
            if !is_allowed(&self.runtime.manifest, &m.url) {
                tracing::warn!(
                    "plugin {}: a file of post {} is not on its hosts",
                    self.runtime.manifest.id,
                    p.id
                );
                return None;
            }
            let kind = match m.kind {
                types::MediaKind::Image => MediaKind::Image,
                types::MediaKind::Gif => MediaKind::Gif,
                types::MediaKind::Video => MediaKind::Video,
            };
            Some(MediaRef { url: m.url, kind })
        });
        Some(Post {
            platform: self.platform,
            media: media.collect(),
            // it is opened in a browser
            permalink: if p.link.starts_with("https://") {
                line(&p.link, 2000)
            } else {
                String::new()
            },
            author: line(&p.author, 200),
            title: p.title.chars().take(10_000).collect(),
            created_at: p.created_at.and_then(|t| chrono::DateTime::from_timestamp(t, 0)),
            community: p.community.map(|c| line(&c, 200)),
            nsfw: p.nsfw,
            id: p.id,
        })
    }
}

#[async_trait]
impl Provider for Reader {
    fn platform(&self) -> Platform {
        self.platform
    }

    async fn whoami(&self) -> likes_providers::Result<String> {
        let (mut store, plugin) = self.runtime.instance().await?;
        let service = plugin.likes_sync_plugin_service();
        let name = limited(service.call_whoami(&mut store, &self.session)).await?;
        name.map(|n| line(&n, 200)).map_err(refusal)
    }

    async fn fetch_page(
        &self,
        source: Source,
        cursor: Option<String>,
    ) -> likes_providers::Result<Page> {
        let feed = self
            .runtime
            .manifest
            .feed_key(source.as_str())
            .with_context(|| format!("no feed {}", source.as_str()))?;
        let (mut store, plugin) = self.runtime.instance().await?;
        let service = plugin.likes_sync_plugin_service();
        let call = service.call_fetch_page(&mut store, &self.session, feed, cursor.as_deref());
        let page = limited(call).await?.map_err(refusal)?;
        if page.posts.len() > MAX_POSTS {
            return Err(anyhow!("more than {MAX_POSTS} posts on a page").into());
        }
        Ok(Page {
            posts: page.posts.into_iter().filter_map(|p| self.post(p)).collect(),
            // the same place again would never end
            next: page.next.filter(|n| Some(n) != cursor.as_ref()),
        })
    }
}
