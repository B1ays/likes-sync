//! `likes-sync server`: Likes Sync on a server without a screen. Syncs on schedule
//! and serves the web API and the web interface; meant to sit behind a reverse proxy
//! that adds HTTPS. See docs/SERVER.md.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use likes_core::secrets::SecretStore;
use likes_daemon::web::{self, ServerConfig};
use likes_daemon::{App, Mode};

const USAGE: &str = "\
likes-sync server — Likes Sync на сервере, без экрана

Команды:
  likes-sync server [serve]              запустить (синхронизация и веб-API)
  likes-sync server password             задать пароль для входа в браузере
                                         (спросит в терминале или прочитает строку из stdin)
  likes-sync server token create <название> [--read-only]
                                         создать токен для скриптов; он показывается один раз
  likes-sync server token list           список токенов
  likes-sync server token revoke <id>    отозвать токен
  likes-sync server check                проверить настройки и выйти
  likes-sync server health               проверить, что запущенный сервер отвечает (для Docker)

Переменные окружения:
  LIKES_SYNC_LISTEN            адрес и порт, по умолчанию 127.0.0.1:8790
  LIKES_SYNC_PUBLIC_URL        адрес, который открывают пользователи, например https://likes.example.com
  LIKES_SYNC_TRUSTED_PROXIES   прокси, которым верить в X-Forwarded-For, по умолчанию 127.0.0.0/8,::1
  LIKES_SYNC_CONFIG_DIR        папка настроек (settings.toml)
  LIKES_SYNC_DATA_DIR          папка данных: база, секреты, модели
  LIKES_SYNC_STORAGE_DIR       папка для картинок по умолчанию
  LIKES_SYNC_SECRET_KEY_FILE   файл ключа для шифрования секретов (Linux)
  RUST_LOG                     подробность журнала, например info или debug
";

/// `args`: what follows `server` on the command line. Returns the exit code.
pub fn main(args: &[String]) -> i32 {
    match run(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Ошибка: {e:#}");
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
                _ => bail!("неизвестные параметры: {}", rest.join(" ")),
            };
            token_create(name, read_only)
        }
        ["token", "list"] => token_list(),
        ["token", "revoke", id] => token_revoke(id),
        ["-h" | "--help" | "help"] => {
            print!("{USAGE}");
            Ok(())
        }
        ["-V" | "--version"] => {
            println!("likes-sync {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => bail!("неизвестная команда: server {}\n\n{USAGE}", args.join(" ")),
    }
}

fn secrets() -> Result<SecretStore> {
    SecretStore::default_location()
}

/// Settings and paths, as `serve` would use them.
fn check() -> Result<()> {
    let cfg = ServerConfig::from_env()?;
    let settings = likes_core::config::Settings::load()?;
    println!("Адрес:        {}", cfg.listen);
    println!("Публичный:    {}", cfg.public_url.as_ref().map_or("не задан", |p| p.url.as_str()));
    println!("Прокси:       {}", if cfg.trusted_proxies.is_empty() { "нет".to_string() } else { format!("{} шт.", cfg.trusted_proxies.len()) });
    println!("Настройки:    {}", likes_core::paths::config_file()?.display());
    println!("Данные:       {}", likes_core::paths::data_dir()?.display());
    println!("Картинки:     {}", settings.storage_root.display());
    let auth = secrets()?.web_auth()?;
    println!("Пароль:       {}", if auth.password_hash.is_some() { "задан" } else { "не задан (likes-sync server password)" });
    println!("Токены:       {}", auth.tokens.len());
    Ok(())
}

/// GET /healthz on the configured address; exit code 0 when it answers.
fn health() -> Result<()> {
    use std::io::Read;
    let cfg = ServerConfig::from_env()?;
    let mut addr = cfg.listen;
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() { [127, 0, 0, 1].into() } else { std::net::Ipv6Addr::LOCALHOST.into() });
    }
    let timeout = std::time::Duration::from_secs(5);
    let mut s = std::net::TcpStream::connect_timeout(&addr, timeout).with_context(|| format!("нет ответа на {addr}"))?;
    s.set_read_timeout(Some(timeout))?;
    write!(s, "GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?;
    let mut answer = String::new();
    s.read_to_string(&mut answer)?;
    if !answer.starts_with("HTTP/1.1 200") {
        bail!("сервер ответил: {}", answer.lines().next().unwrap_or(""));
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
        tracing::warn!("listening on {} without LIKES_SYNC_PUBLIC_URL: put it behind a proxy with HTTPS", cfg.listen);
    }
    let Some(_instance) = likes_core::instance::SingleInstance::acquire("likes-sync-daemon") else {
        bail!("с этой папкой данных ({}) уже работает другая копия", likes_core::paths::data_dir()?.display());
    };
    if secrets()?.web_password_hash()?.is_none() {
        bail!("пароль не задан. Задайте его командой: likes-sync server password");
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
            bail!("веб-сервер не запустился: {}", app.status().web.error.unwrap_or_default());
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
        let p = rpassword::prompt_password("Новый пароль: ")?;
        let again = rpassword::prompt_password("Ещё раз: ")?;
        if p != again {
            bail!("пароли не совпадают");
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
    println!("Пароль задан. Если сервер запущен, всем нужно войти заново.");
    Ok(())
}

fn token_create(name: &str, read_only: bool) -> Result<()> {
    let (token, t) = web::new_token(name, read_only)?;
    secrets()?.add_api_token(t.clone())?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "Токен «{}» (id {}){}:", t.name, t.id, if read_only { ", только чтение" } else { "" })?;
    writeln!(out, "{token}")?;
    writeln!(out, "Сохраните его: показать ещё раз не получится. Заголовок запроса: Authorization: Bearer <токен>")?;
    Ok(())
}

fn token_list() -> Result<()> {
    let tokens = secrets()?.api_tokens()?;
    if tokens.is_empty() {
        println!("Токенов нет.");
    }
    for t in tokens {
        println!("{}  {}  {}  {}", t.id, t.created.format("%Y-%m-%d"), if t.read_only { "чтение" } else { "полный " }, t.name);
    }
    Ok(())
}

fn token_revoke(id: &str) -> Result<()> {
    if !secrets()?.remove_api_token(id)? {
        bail!("нет токена {id}");
    }
    println!("Токен {id} отозван.");
    Ok(())
}
