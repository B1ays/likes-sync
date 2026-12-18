//! Connection to the background daemon: blocking IPC calls run on the
//! background executor; one thread keeps an event subscription open and
//! reconnects (starting the daemon if needed) when it drops.

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use futures::channel::mpsc::UnboundedSender;
use likes_core::paths::PIPE_NAME;
use likes_ipc::Client;
use likes_ipc::{Event, Request, Response};

pub enum Msg {
    Connected,
    Disconnected,
    Event(Event),
}

pub fn call(req: Request) -> Result<Response> {
    let mut client = Client::connect(PIPE_NAME)?;
    match client.call(&req)? {
        Response::Error { message } => bail!(message),
        r => Ok(r),
    }
}

/// Runs `req` and expects `Response::Ok`.
pub fn call_ok(req: Request) -> Result<()> {
    match call(req)? {
        Response::Ok => Ok(()),
        other => bail!("unexpected response: {other:?}"),
    }
}

fn daemon_running() -> bool {
    Client::connect_timeout(PIPE_NAME, Duration::from_millis(200)).is_ok()
}

/// Starts likes-syncd.exe from the UI's folder, detached so it outlives the UI.
fn start_daemon() -> Result<()> {
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let exe = std::env::current_exe()?.with_file_name("likes-syncd.exe");
    if !exe.exists() {
        bail!("{} not found", exe.display());
    }
    Command::new(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()?;
    Ok(())
}

pub fn spawn_event_thread(tx: UnboundedSender<Msg>) {
    std::thread::Builder::new()
        .name("daemon-events".into())
        .spawn(move || {
            let mut last_start: Option<Instant> = None;
            loop {
                if !daemon_running() && last_start.is_none_or(|t| t.elapsed() > Duration::from_secs(15)) {
                    last_start = Some(Instant::now());
                    if let Err(e) = start_daemon() {
                        eprintln!("cannot start daemon: {e:#}");
                    }
                }
                let stream = Client::connect_timeout(PIPE_NAME, Duration::from_secs(5)).and_then(|c| c.subscribe());
                if let Ok(stream) = stream {
                    if tx.unbounded_send(Msg::Connected).is_err() {
                        return;
                    }
                    for ev in stream {
                        let Ok(ev) = ev else { break };
                        if tx.unbounded_send(Msg::Event(ev)).is_err() {
                            return;
                        }
                    }
                }
                if tx.unbounded_send(Msg::Disconnected).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        })
        .expect("spawn event thread");
}
