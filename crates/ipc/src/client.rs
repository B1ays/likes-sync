use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use likes_core::protocol::{Event, Request, Response};

/// Blocking client. Usable from any thread, without an async runtime
/// (the GPUI app and the login helper use it from background threads).
#[cfg(windows)]
type Conn = std::fs::File;
#[cfg(unix)]
type Conn = std::os::unix::net::UnixStream;

#[cfg(windows)]
fn open(pipe: &str) -> std::io::Result<Conn> {
    std::fs::OpenOptions::new().read(true).write(true).open(pipe)
}

#[cfg(unix)]
fn open(socket: &str) -> std::io::Result<Conn> {
    std::os::unix::net::UnixStream::connect(socket)
}

/// The daemon is starting or busy: worth trying again.
fn retryable(e: &std::io::Error) -> bool {
    // Windows: 231 = ERROR_PIPE_BUSY, 2 = not found; Unix: no socket yet, or nobody listening
    if cfg!(windows) {
        matches!(e.raw_os_error(), Some(231) | Some(2))
    } else {
        matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused)
    }
}

/// Somebody owns the pipe, but every instance of it is taken at the moment.
fn busy(e: &std::io::Error) -> bool {
    cfg!(windows) && e.raw_os_error() == Some(231)
}

/// Whether the daemon runs, even when it is too busy to answer now.
pub fn is_running(pipe: &str, timeout: Duration) -> bool {
    match Client::connect_timeout(pipe, timeout) {
        Ok(_) => true,
        Err(e) => e.downcast_ref().is_some_and(busy),
    }
}

pub struct Client {
    reader: BufReader<Conn>,
    writer: Conn,
}

impl Client {
    pub fn connect(pipe: &str) -> Result<Self> {
        Self::connect_timeout(pipe, Duration::from_secs(5))
    }

    pub fn connect_timeout(pipe: &str, timeout: Duration) -> Result<Self> {
        let deadline = Instant::now() + timeout;
        loop {
            match open(pipe) {
                Ok(f) => {
                    let writer = f.try_clone()?;
                    return Ok(Self { reader: BufReader::new(f), writer });
                }
                Err(e) if Instant::now() < deadline && retryable(&e) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e).with_context(|| format!("connect to daemon at {pipe}")),
            }
        }
    }

    pub fn call(&mut self, req: &Request) -> Result<Response> {
        let mut line = serde_json::to_string(req)?;
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        self.writer.flush()?;
        self.read_response()
    }

    fn read_response(&mut self) -> Result<Response> {
        let mut buf = String::new();
        if self.reader.read_line(&mut buf)? == 0 {
            bail!("daemon closed the connection");
        }
        Ok(serde_json::from_str(buf.trim_end())?)
    }

    /// Turns this connection into an event stream.
    pub fn subscribe(mut self) -> Result<EventStream> {
        match self.call(&Request::Subscribe)? {
            Response::Ok => Ok(EventStream { client: self }),
            other => bail!("unexpected subscribe response: {other:?}"),
        }
    }
}

pub struct EventStream {
    client: Client,
}

impl Iterator for EventStream {
    type Item = Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.client.read_response() {
            Ok(Response::Event(e)) => Some(Ok(e)),
            Ok(other) => Some(Err(anyhow::anyhow!("unexpected message: {other:?}"))),
            Err(_) => None,
        }
    }
}
