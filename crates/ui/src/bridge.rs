//! Connection to the background daemon: blocking IPC calls run on the
//! background executor; one thread keeps an event subscription open and
//! reconnects (starting the daemon if needed) when it drops.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use futures::channel::mpsc::UnboundedSender;
use likes_gui::backend::Msg;
use likes_ipc::Client;
use likes_ipc::{Request, Response};

pub fn call(req: Request) -> Result<Response> {
    let mut client = Client::connect(&likes_core::paths::ipc_endpoint())?;
    match client.call(&req)? {
        Response::Error { message } => bail!(message),
        r => Ok(r),
    }
}

fn daemon_running() -> bool {
    likes_ipc::is_running(&likes_core::paths::ipc_endpoint(), Duration::from_millis(200))
}

/// Starts the background service (this program with --background), detached so it
/// outlives the window. From an AppImage it gets its own copy of the image, which
/// unmounts when the window exits.
fn start_daemon() -> Result<()> {
    let mut cmd = Command::new(likes_daemon::self_exe()?);
    cmd.arg("--background");
    spawn_detached(cmd)
}

/// Stops a service left running from an earlier version, after a package was installed over
/// it, say: it does not understand this window. A newer one is left alone.
fn stop_older() {
    let Ok(Response::Pong { version: theirs }) = call(Request::Ping) else { return };
    let number = likes_core::updates::version;
    if number(&theirs) >= number(env!("CARGO_PKG_VERSION")) {
        return;
    }
    eprintln!("replacing the service of version {theirs}");
    let _ = call(Request::Shutdown);
    let start = Instant::now();
    while daemon_running() && start.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(unix)]
fn spawn_detached(mut cmd: Command) -> Result<()> {
    use std::os::unix::process::CommandExt;
    // own process group: closing the UI or its terminal does not stop the daemon
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    // collect its exit status when it ends, or it stays behind as a zombie while the UI runs
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
fn spawn_detached(mut cmd: Command) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut spawn = |flags: u32| cmd.creation_flags(flags).spawn();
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
            stop_older();
            loop {
                if !daemon_running()
                    && last_start.is_none_or(|t| t.elapsed() > Duration::from_secs(15))
                {
                    last_start = Some(Instant::now());
                    if let Err(e) = start_daemon() {
                        eprintln!("cannot start daemon: {e:#}");
                    }
                }
                let stream = Client::connect_timeout(
                    &likes_core::paths::ipc_endpoint(),
                    Duration::from_secs(5),
                )
                .and_then(|c| c.subscribe());
                if let Ok(stream) = stream {
                    if tx.unbounded_send(Msg::Connected).is_err() {
                        return;
                    }
                    for ev in stream {
                        let Ok(ev) = ev else { break };
                        let quitting = ev == likes_ipc::Event::Quitting;
                        if tx.unbounded_send(Msg::Event(Box::new(ev))).is_err() || quitting {
                            // the program was quit: the window closes, do not start it again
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
