//! Runs the code of a plugin. Every call gets a fresh instance with a limit on memory,
//! on the instructions it executes and on time.

use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use likes_core::service::manifest::Manifest;
use tokio::sync::OnceCell;
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

use crate::host::{self, HttpError, Request, Response};
use crate::net::{self, Net};
use crate::{Plugin, PluginPre, types};

pub(crate) const MAX_CODE: u64 = 32 << 20;
const MAX_MEMORY: usize = 128 << 20;
/// Instructions of one call: a few seconds of work.
const FUEL: u64 = 5_000_000_000;
/// Instructions between the moments other tasks get their turn.
const TURN: u64 = 10_000_000;
/// One call with all its requests.
const TIME: Duration = Duration::from_secs(300);
const MAX_REQUESTS: u32 = 100;

static ENGINE: LazyLock<Engine> = LazyLock::new(|| {
    let mut config = Config::new();
    config.consume_fuel(true);
    Engine::new(&config).expect("the engine for plugins")
});

pub(crate) struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    manifest: Arc<Manifest>,
    net: Arc<dyn Net>,
    requests: u32,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl types::Host for State {}

impl host::Host for State {
    async fn http(&mut self, request: Request) -> Result<Response, HttpError> {
        self.requests += 1;
        if self.requests > MAX_REQUESTS {
            return Err(HttpError::Failed("too many requests in one call".into()));
        }
        let request = net::check(&self.manifest, request)?;
        self.net.send(request).await
    }

    async fn log(&mut self, message: String) {
        tracing::info!("plugin {}: {}", self.manifest.id, crate::line(&message, 1000));
    }

    async fn language(&mut self) -> String {
        likes_core::i18n::current().code().into()
    }
}

/// The code of one plugin, compiled when it is first needed. The compiled code is not
/// kept on the disk: wasmtime would run whatever is in such a file.
pub(crate) struct Runtime {
    pub manifest: Arc<Manifest>,
    /// Read at the start, or why not: a new version may take the place of the file.
    wasm: Result<Vec<u8>, String>,
    net: Arc<dyn Net>,
    code: OnceCell<PluginPre<State>>,
}

impl Runtime {
    pub fn new(manifest: Arc<Manifest>, wasm: &Path, net: Arc<dyn Net>) -> Self {
        let wasm = read(wasm).map_err(|e| format!("{e:#}"));
        Self { manifest, wasm, net, code: OnceCell::new() }
    }

    async fn compile(&self) -> Result<PluginPre<State>> {
        let wasm = self.wasm.clone().map_err(|e| anyhow!("plugin.wasm: {e}"))?;
        tokio::task::spawn_blocking(move || {
            let component = Component::new(&ENGINE, wasm).map_err(plain)?;
            let mut linker = Linker::<State>::new(&ENGINE);
            wasmtime_wasi::p2::add_to_linker_async(&mut linker).map_err(plain)?;
            Plugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s).map_err(plain)?;
            PluginPre::new(linker.instantiate_pre(&component).map_err(plain)?).map_err(plain)
        })
        .await?
        .context("plugin.wasm")
    }

    /// A fresh instance. It has the clock and random numbers; no files, no variables, no
    /// sockets, and what it prints goes nowhere.
    pub async fn instance(&self) -> Result<(Store<State>, Plugin)> {
        let code = self.code.get_or_try_init(|| self.compile()).await?;
        let wasi = WasiCtx::builder()
            .allow_tcp(false)
            .allow_udp(false)
            .allow_ip_name_lookup(false)
            .build();
        let state = State {
            wasi,
            table: ResourceTable::new(),
            limits: StoreLimitsBuilder::new().memory_size(MAX_MEMORY).build(),
            manifest: self.manifest.clone(),
            net: self.net.clone(),
            requests: 0,
        };
        let mut store = Store::new(&ENGINE, state);
        store.limiter(|s| &mut s.limits);
        store.set_fuel(FUEL).map_err(plain)?;
        store.fuel_async_yield_interval(Some(TURN)).map_err(plain)?;
        let plugin = limited(code.instantiate_async(&mut store)).await?;
        Ok((store, plugin))
    }
}

fn read(wasm: &Path) -> Result<Vec<u8>> {
    if std::fs::metadata(wasm)?.len() > MAX_CODE {
        bail!("larger than {} MB", MAX_CODE >> 20);
    }
    Ok(std::fs::read(wasm)?)
}

/// Waits for a call; what went wrong inside it in one line.
pub(crate) async fn limited<T>(call: impl Future<Output = wasmtime::Result<T>>) -> Result<T> {
    match tokio::time::timeout(TIME, call).await {
        Ok(done) => done.map_err(|e| {
            tracing::debug!("{e:?}");
            anyhow!("the plugin broke off: {}", e.root_cause())
        }),
        Err(_) => bail!("the plugin did not finish in {} minutes", TIME.as_secs() / 60),
    }
}

fn plain(e: wasmtime::Error) -> anyhow::Error {
    anyhow!("{e:#}")
}
