//! `likes-sync server`: Likes Sync on a server without a screen. Syncs on schedule
//! and serves the web API and the web interface; meant to sit behind a reverse proxy
//! that adds HTTPS. See docs/SERVER.md.

use likes_core::t;
use std::io::{BufRead, IsTerminal, Write};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use likes_core::secrets::SecretStore;
use likes_daemon::web::{self, ServerConfig};
use likes_daemon::{App, Mode};

/// `args`: what follows `server` on the command line. Returns the exit code.
pub fn main(args: &[String]) -> i32 {
    match run(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", t!(cli.error, e = format_args!("{e:#}")));
            1
        }
    }
}

fn run(args: &[String]) -> Result<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["serve"] => serve(),
        ["check"] => check(),
        ["health"] => health(),
        ["password"] => password(),
        ["token", "create", name, rest @ ..] => {
            let read_only = match rest {
                [] => false,
                ["--read-only"] => true,
                _ => bail!(t!(cli.bad_options, options = rest.join(" "))),
            };
            token_create(name, read_only)
        }
        ["token", "list"] => token_list(),
        ["token", "revoke", id] => token_revoke(id),
        ["-h" | "--help" | "help"] => {
            print!("{}", t!(cli.server_usage));
            Ok(())
        }
        ["-V" | "--version"] => {
            println!("likes-sync {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => bail!(
            "{}\n\n{}",
            t!(cli.unknown_command, command = args.join(" ")),
            t!(cli.server_usage)
        ),
    }
}

fn secrets() -> Result<SecretStore> {
    SecretStore::default_location()
}

/// Settings and paths, as `serve` would use them.
fn check() -> Result<()> {
    let cfg = ServerConfig::from_env()?;
    let settings = likes_core::config::Settings::load()?;
    let auth = secrets()?.web_auth()?;
    let proxies = match cfg.trusted_proxies.len() {
        0 => t!(cli.none).to_string(),
        n => t!(cli.proxies, count = n),
    };
    println!(
        "{}",
        t!(
            cli.check,
            listen = cfg.listen,
            public = cfg.public_url.as_ref().map_or(t!(cli.not_set), |p| p.url.as_str()),
            proxies = proxies,
            config = likes_core::paths::config_file()?.display(),
            data = likes_core::paths::data_dir()?.display(),
            storage = settings.storage_root.display(),
            password = if auth.password_hash.is_some() {
                t!(cli.password_set)
            } else {
                t!(cli.password_unset)
            },
            tokens = auth.tokens.len(),
        )
    );
    Ok(())
}

/// GET /healthz on the configured address; exit code 0 when it answers.
fn health() -> Result<()> {
    use std::io::Read;
    let cfg = ServerConfig::from_env()?;
    let mut addr = cfg.listen;
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            [127, 0, 0, 1].into()
        } else {
            std::net::Ipv6Addr::LOCALHOST.into()
        });
    }
    let timeout = std::time::Duration::from_secs(5);
    let mut s = std::net::TcpStream::connect_timeout(&addr, timeout)
        .with_context(|| t!(cli.no_answer, addr = addr))?;
    s.set_read_timeout(Some(timeout))?;
    write!(s, "GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?;
    let mut answer = String::new();
    s.read_to_string(&mut answer)?;
    if !answer.starts_with("HTTP/1.1 200") {
        bail!(t!(cli.server_answered, answer = answer.lines().next().unwrap_or("")));
    }
    println!("ok");
    Ok(())
}

fn serve() -> Result<()> {
    // a service manager (systemd, Docker) keeps stderr; Windows has no such place
    let _log = likes_daemon::init_logging(cfg!(windows).then_some("likes-sync-server.log"))?;
    likes_daemon::wait_for_previous();
    let cfg = ServerConfig::from_env()?;
    if cfg.public_url.is_none() && !cfg.listen.ip().is_loopback() {
        tracing::warn!(
            "listening on {} without LIKES_SYNC_PUBLIC_URL: put it behind a proxy with HTTPS",
            cfg.listen
        );
    }
    let Some(_instance) = likes_core::instance::SingleInstance::acquire("likes-sync-daemon") else {
        bail!(t!(cli.already_running, dir = likes_core::paths::data_dir()?.display()));
    };
    if secrets()?.web_password_hash()?.is_none() {
        bail!(t!(cli.password_needed));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let code = rt.block_on(async move {
        let stop = Arc::new(tokio::sync::Notify::new());
        let exit = Arc::new(std::sync::atomic::AtomicI32::new(0));
        let (s1, s2, e2) = (stop.clone(), stop.clone(), exit.clone());
        let app = App::new(
            Mode::Server(cfg),
            Box::new(move || s1.notify_one()),
            // a supervisor (systemd, Docker) starts it again; 75 = "try again"
            Box::new(move || {
                e2.store(75, std::sync::atomic::Ordering::SeqCst);
                s2.notify_one();
            }),
        )?;
        likes_daemon::start(&app);
        if !app.status().web.running {
            bail!(t!(cli.web_failed, error = app.status().web.error.unwrap_or_default()));
        }
        tracing::info!("likes-sync {} started in server mode", env!("CARGO_PKG_VERSION"));
        tokio::select! {
            _ = stop.notified() => {}
            _ = shutdown_signal() => tracing::info!("stopping"),
        }
        Ok::<_, anyhow::Error>(exit.load(std::sync::atomic::Ordering::SeqCst))
    })?;
    rt.shutdown_timeout(std::time::Duration::from_secs(5));
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// Asks in a terminal without echo; reads one line from stdin otherwise.
fn read_password() -> Result<String> {
    if std::io::stdin().is_terminal() {
        let p = rpassword::prompt_password(t!(cli.new_password))?;
        let again = rpassword::prompt_password(t!(cli.repeat_password))?;
        if p != again {
            bail!(t!(cli.passwords_differ));
        }
        return Ok(p);
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).context("read stdin")?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn password() -> Result<()> {
    let p = read_password()?;
    let hash = web::hash_password(&p)?;
    secrets()?.set_web_password_hash(Some(hash))?;
    println!("{}", t!(cli.password_saved));
    Ok(())
}

fn token_create(name: &str, read_only: bool) -> Result<()> {
    let (token, t) = web::new_token(name, read_only)?;
    secrets()?.add_api_token(t.clone())?;
    let mut out = std::io::stdout().lock();
    let title = if read_only {
        t!(cli.token_line_read_only, name = t.name, id = t.id)
    } else {
        t!(cli.token_line, name = t.name, id = t.id)
    };
    writeln!(out, "{title}")?;
    writeln!(out, "{token}")?;
    writeln!(out, "{}", t!(cli.token_keep))?;
    Ok(())
}

fn token_list() -> Result<()> {
    let tokens = secrets()?.api_tokens()?;
    if tokens.is_empty() {
        println!("{}", t!(cli.no_tokens));
    }
    for t in tokens {
        println!(
            "{}  {}  {:<8}{}",
            t.id,
            t.created.format("%Y-%m-%d"),
            if t.read_only { t!(cli.access_read) } else { t!(cli.access_full) },
            t.name
        );
    }
    Ok(())
}

fn token_revoke(id: &str) -> Result<()> {
    if !secrets()?.remove_api_token(id)? {
        bail!(t!(cli.no_token, id = id));
    }
    println!("{}", t!(cli.token_revoked, id = id));
    Ok(())
}
