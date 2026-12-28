//! Desktop loopback page. A redirect alone never submits a code to the provider.
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::Html,
    routing::{get, post},
};
use likes_core::i18n;
use likes_core::model::Platform;
use likes_core::t;
use likes_providers::oauth::{PendingLogin, REDIRECT_PORT};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

struct Attempt {
    platform: Platform,
    state: String,
    reply: oneshot::Sender<Option<String>>,
}

type Pending = Arc<Mutex<Option<Attempt>>>;

#[derive(Default)]
pub(crate) struct Receiver {
    pending: Pending,
    running: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Receiver {
    // Listen while the desktop daemon is open, including when a user starts
    // login from a different machine's web UI. Never bind a LAN interface.
    pub fn start(&self) {
        if let Err(e) = self.listen() {
            tracing::warn!("OAuth callback unavailable: {e}");
        }
    }

    fn listen(&self) -> Result<()> {
        let mut running = self.running.lock().unwrap();
        if running.as_ref().is_some_and(|t| !t.is_finished()) {
            return Ok(());
        }
        let socket = std::net::TcpListener::bind(("127.0.0.1", REDIRECT_PORT))
            .with_context(|| t!(error.port_busy, port = REDIRECT_PORT))?;
        socket.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(socket)?;
        let app = router(self.pending.clone());
        *running = Some(tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::warn!("OAuth callback stopped: {e}");
            }
        }));
        Ok(())
    }

    /// Reserve the local callback before handing the link to any browser.
    pub fn prepare(&self, login: &PendingLogin) -> Result<oneshot::Receiver<Option<String>>> {
        self.listen()?;
        reserve(&self.pending, login)
    }

    pub fn cancel(&self, platform: Platform) -> bool {
        cancel(&self.pending, platform)
    }

    pub async fn wait(
        &self,
        login: &PendingLogin,
        result: oneshot::Receiver<Option<String>>,
    ) -> Result<Option<String>> {
        wait_for(&self.pending, login, result).await
    }

    pub async fn authorize(&self, login: &PendingLogin) -> Result<Option<String>> {
        let result = self.prepare(login)?;
        if let Err(e) = open::that_detached(&login.url) {
            self.cancel(login.platform);
            return Err(e).context("open browser");
        }
        self.wait(login, result).await
    }
}

fn reserve(pending: &Pending, login: &PendingLogin) -> Result<oneshot::Receiver<Option<String>>> {
    let mut slot = pending.lock().unwrap();
    if slot.is_some() {
        anyhow::bail!(t!(error.window_open));
    }
    let (reply, result) = oneshot::channel();
    *slot = Some(Attempt { platform: login.platform, state: login.state.clone(), reply });
    Ok(result)
}

fn cancel(pending: &Pending, platform: Platform) -> bool {
    let mut slot = pending.lock().unwrap();
    if slot.as_ref().is_some_and(|a| a.platform == platform) {
        let _ = slot.take().unwrap().reply.send(None);
        return true;
    }
    false
}

async fn wait_for(
    pending: &Pending,
    login: &PendingLogin,
    result: oneshot::Receiver<Option<String>>,
) -> Result<Option<String>> {
    let answer = tokio::time::timeout(Duration::from_secs(600), result).await;
    let mut slot = pending.lock().unwrap();
    if slot.as_ref().is_some_and(|a| a.platform == login.platform && a.state == login.state) {
        slot.take();
    }
    answer.context(t!(error.confirm_timeout))?.context(t!(error.sign_in_interrupted))
}

fn router(pending: Pending) -> Router {
    Router::new().route("/callback", get(page)).route("/decision", post(decide)).with_state(pending)
}

#[derive(Deserialize)]
struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

/// Where the service sends the browser back to, without the path.
fn return_origin(p: Platform) -> Option<&'static str> {
    p.oauth_login()?.redirect_uri.strip_suffix("/callback")
}

fn origin(headers: &HeaderMap) -> Option<&'static str> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    Platform::all().filter_map(return_origin).find(|url| url.strip_prefix("http://") == Some(host))
}

fn matches_attempt(attempt: &Attempt, state: &str, origin: &str) -> bool {
    attempt.state == state && return_origin(attempt.platform) == Some(origin)
}

async fn page(
    State(pending): State<Pending>,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(origin) = origin(&headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let state = query.state.as_deref().unwrap_or_default();
    let mut slot = pending.lock().unwrap();
    let local = slot.as_ref().is_some_and(|a| matches_attempt(a, state, origin));
    // the service whose server sign-ins come back to this address
    let on_server = Platform::all().find(|&p| {
        p.oauth_login().is_some_and(|o| o.on_server) && return_origin(p) == Some(origin)
    });
    let mode = if query.error.is_some() || query.code.as_deref().is_none_or(str::is_empty) {
        if local {
            let _ = slot.take().unwrap().reply.send(None);
        }
        "error"
    } else if local {
        "desktop"
    } else if state.starts_with("server-") && on_server.is_some() {
        "server"
    } else {
        "expired"
    };
    // Only a constant mode enters HTML. Never reflect the URL, state or code.
    let html = i18n::with(crate::web::language_of(&headers), || {
        i18n::fill_page(&include_str!("callback.html").replace("{{mode}}", mode))
    });
    // the title may be a plugin's
    let title = on_server.map_or("", |p| p.service().title);
    let title = title.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    let html = html.replace("{service}", &title);
    ([
        ("cache-control","no-store"),
        ("referrer-policy","no-referrer"),
        ("content-security-policy","default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"),
    ],Html(html)).into_response()
}

#[derive(Deserialize)]
struct Decision {
    state: String,
    code: String,
    confirm: bool,
}

async fn decide(
    State(pending): State<Pending>,
    headers: HeaderMap,
    Json(data): Json<Decision>,
) -> StatusCode {
    let Some(origin) = origin(&headers) else {
        return StatusCode::FORBIDDEN;
    };
    if headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(origin)
        || data.code.is_empty()
    {
        return StatusCode::FORBIDDEN;
    }
    let mut slot = pending.lock().unwrap();
    if !slot.as_ref().is_some_and(|a| matches_attempt(a, &data.state, origin)) {
        return StatusCode::GONE;
    }
    match slot.take().unwrap().reply.send(data.confirm.then_some(data.code)) {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::GONE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn only_explicit_local_decision_consumes_desktop_attempt() {
        for confirm in [true, false] {
            let (reply, mut rx) = oneshot::channel();
            let pending = Attempt { platform: Platform::TUMBLR, state: "local".into(), reply };
            let app = router(Arc::new(Mutex::new(Some(pending))));
            for (state, mode) in
                [("local", "desktop"), ("server-abc", "server"), ("other", "expired")]
            {
                let req = Request::get(format!("/callback?state={state}&code=example-code"))
                    .header(header::HOST, "localhost:65010")
                    .body(Body::empty())
                    .unwrap();
                let res = app.clone().oneshot(req).await.unwrap();
                assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
                let html =
                    String::from_utf8(to_bytes(res.into_body(), 16384).await.unwrap().to_vec())
                        .unwrap();
                assert!(html.contains(&format!(r#"data-mode="{mode}""#)));
                assert!(!html.contains("example-code"));
                assert!(matches!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
            }
            let local = "http://localhost:65010";
            for (origin, state, status) in [
                ("https://example.org", "local", StatusCode::FORBIDDEN),
                (local, "server-abc", StatusCode::GONE),
                (local, "local", StatusCode::NO_CONTENT),
                (local, "local", StatusCode::GONE),
            ] {
                let data =
                    serde_json::json!({"state":state, "code":"example-code", "confirm":confirm});
                let req = Request::post("/decision")
                    .header(header::HOST, "localhost:65010")
                    .header(header::ORIGIN, origin)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(data.to_string()))
                    .unwrap();
                assert_eq!(app.clone().oneshot(req).await.unwrap().status(), status);
            }
            assert_eq!(rx.await.unwrap().as_deref(), confirm.then_some("example-code"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn alternate_browser_cancels_only_its_own_attempt_and_times_out() {
        let pending = Pending::default();
        for platform in [Platform::X, Platform::REDDIT] {
            let login = likes_providers::oauth::begin(platform, "test-client").unwrap();
            let rx = reserve(&pending, &login).unwrap();
            assert!(reserve(&pending, &login).is_err());
            assert!(!cancel(&pending, Platform::PIXIV));
            assert!(cancel(&pending, platform));
            assert!(!cancel(&pending, platform));
            assert_eq!(wait_for(&pending, &login, rx).await.unwrap(), None);
            let rx = reserve(&pending, &login).unwrap();
            assert!(wait_for(&pending, &login, rx).await.is_err());
            assert!(pending.lock().unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn copied_link_confirms_once_without_sharing_state_or_code_in_html() {
        for p in [Platform::X, Platform::REDDIT] {
            let slot = Pending::default();
            let login = likes_providers::oauth::begin(p, "test-client").unwrap();
            let rx = reserve(&slot, &login).unwrap();
            let app = router(slot.clone());
            let host = "127.0.0.1:65010";
            let response = app
                .clone()
                .oneshot(
                    Request::get(format!("/callback?state={}&code=fictional", login.state))
                        .header(header::HOST, host)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let text =
                String::from_utf8(to_bytes(response.into_body(), 16384).await.unwrap().to_vec())
                    .unwrap();
            assert!(text.contains("data-mode=\"desktop\""));
            assert!(!text.contains(&login.state) && !text.contains("fictional"));
            for (state, expected) in [
                ("wrong", StatusCode::GONE),
                (login.state.as_str(), StatusCode::NO_CONTENT),
                (login.state.as_str(), StatusCode::GONE),
            ] {
                let body = serde_json::json!({"state":state,"confirm":true,"code":"fictional"});
                let request = Request::post("/decision")
                    .header(header::HOST, host)
                    .header(header::ORIGIN, "http://127.0.0.1:65010")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap();
                assert_eq!(app.clone().oneshot(request).await.unwrap().status(), expected);
            }
            assert_eq!(wait_for(&slot, &login, rx).await.unwrap().as_deref(), Some("fictional"));
        }
    }
}
