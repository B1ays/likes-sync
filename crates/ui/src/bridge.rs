//! Connection to the background daemon: blocking IPC calls run on the
//! background executor; one thread keeps an event subscription open and
//! reconnects (starting the daemon if needed) when it drops.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use futures::channel::mpsc::UnboundedSender;
use likes_ipc::Client;
use likes_ipc::{Event, Request, Response};

pub enum Msg {
    Connected,
    Disconnected,
    Event(Box<Event>),
}

pub fn call(req: Request) -> Result<Response> {
    let mut client = Client::connect(&likes_core::paths::ipc_endpoint())?;
    match client.call(&req)? {
        Response::Error { message } => bail!(message),
        r => Ok(r),
    }
}

fn daemon_running() -> bool {
    Client::connect_timeout(&likes_core::paths::ipc_endpoint(), Duration::from_millis(200)).is_ok()
}

/// Starts the daemon from the UI's folder, detached so it outlives the UI.
fn start_daemon() -> Result<()> {
    // An AppImage unmounts when the UI exits: the daemon gets its own copy of the image
    #[cfg(unix)]
    if let Some(image) = std::env::var_os("APPIMAGE") {
        let mut cmd = Command::new(image);
        cmd.arg("--daemon");
        return spawn_detached(cmd);
    }
    let exe = std::env::current_exe()?.with_file_name(format!("likes-syncd{}", std::env::consts::EXE_SUFFIX));
    if !exe.exists() {
        bail!("{} not found", exe.display());
    }
    #[cfg(unix)]
    return spawn_detached(Command::new(exe));
    #[cfg(windows)]
    spawn_detached(&exe)
}

#[cfg(unix)]
fn spawn_detached(mut cmd: Command) -> Result<()> {
    use std::os::unix::process::CommandExt;
    // own process group: closing the UI or its terminal does not stop the daemon
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn()?;
    // collect its exit status when it ends, or it stays behind as a zombie while the UI runs
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
fn spawn_detached(exe: &std::path::Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let spawn = |flags: u32| {
        Command::new(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    // Leave the UI's job object if there is one, so closing the UI keeps the daemon alive;
    // a job that forbids breakaway makes that call fail, then start it normally.
    spawn(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| spawn(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP))?;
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
                let stream = Client::connect_timeout(&likes_core::paths::ipc_endpoint(), Duration::from_secs(5)).and_then(|c| c.subscribe());
                if let Ok(stream) = stream {
                    if tx.unbounded_send(Msg::Connected).is_err() {
                        return;
                    }
                    for ev in stream {
                        let Ok(ev) = ev else { break };
                        if tx.unbounded_send(Msg::Event(Box::new(ev))).is_err() {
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
