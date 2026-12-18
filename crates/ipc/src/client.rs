use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::protocol::{Event, Request, Response};

/// Blocking client. Usable from any thread, without an async runtime
/// (the GPUI app and the login helper use it from background threads).
pub struct Client {
    reader: BufReader<File>,
    writer: File,
}

impl Client {
    pub fn connect(pipe: &str) -> Result<Self> {
        Self::connect_timeout(pipe, Duration::from_millis(1500))
    }

    pub fn connect_timeout(pipe: &str, timeout: Duration) -> Result<Self> {
        let deadline = Instant::now() + timeout;
        loop {
            match OpenOptions::new().read(true).write(true).open(pipe) {
                Ok(f) => {
                    let writer = f.try_clone()?;
                    return Ok(Self { reader: BufReader::new(f), writer });
                }
                // 231 = ERROR_PIPE_BUSY, 2 = not found (daemon starting)
                Err(e) if Instant::now() < deadline && matches!(e.raw_os_error(), Some(231) | Some(2)) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e).with_context(|| format!("connect to daemon pipe {pipe}")),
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
