use std::sync::Arc;

use anyhow::Result;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::broadcast;

use likes_core::protocol::{Event, Request, Response};

#[async_trait::async_trait]
pub trait Handler: Send + Sync + 'static {
    async fn handle(&self, req: Request) -> Response;
}

/// Accepts connections forever. Returns only if the pipe cannot be created
/// (e.g. another daemon instance owns it).
#[cfg(windows)]
pub async fn serve(
    pipe: String,
    handler: Arc<dyn Handler>,
    events: broadcast::Sender<Event>,
) -> Result<()> {
    use tokio::net::windows::named_pipe::ServerOptions;
    let mut listeners = tokio::task::JoinSet::new();
    for n in 0..LISTENERS {
        let mut server = ServerOptions::new().first_pipe_instance(n == 0).create(&pipe)?;
        let (pipe, handler, events) = (pipe.clone(), handler.clone(), events.clone());
        listeners.spawn(async move {
            loop {
                let connected = server.connect().await;
                let conn = server;
                server = ServerOptions::new().create(&pipe)?;
                if let Err(e) = connected {
                    // a client that left at once; the others must not suffer
                    tracing::debug!("ipc connection failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
                let (handler, events) = (handler.clone(), events.clone());
                tokio::spawn(async move {
                    if let Err(e) = connection(conn, handler, events).await {
                        tracing::debug!("ipc connection ended: {e:#}");
                    }
                });
            }
        });
    }
    match listeners.join_next().await {
        Some(ended) => ended?,
        None => Ok(()),
    }
}

/// Pipe instances waiting for a client. With one, clients that come together find the
/// pipe busy until the next instance is made.
#[cfg(windows)]
const LISTENERS: usize = 8;

/// Accepts connections forever on a Unix socket. The caller must hold the
/// single-instance lock: a socket file left by a crashed daemon is replaced.
#[cfg(unix)]
pub async fn serve(
    socket: String,
    handler: Arc<dyn Handler>,
    events: broadcast::Sender<Event>,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket)?;
    // the directory is private already; the socket too, in case it is not
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    loop {
        let (conn, _) = listener.accept().await?;
        let handler = handler.clone();
        let events = events.clone();
        tokio::spawn(async move {
            if let Err(e) = connection(conn, handler, events).await {
                tracing::debug!("ipc connection ended: {e:#}");
            }
        });
    }
}

async fn write_msg(w: &mut (impl AsyncWriteExt + Unpin), resp: &Response) -> Result<()> {
    let mut line = serde_json::to_string(resp)?;
    line.push('\n');
    w.write_all(line.as_bytes()).await?;
    w.flush().await?;
    Ok(())
}

async fn connection(
    conn: impl AsyncRead + AsyncWrite + Send + 'static,
    handler: Arc<dyn Handler>,
    events: broadcast::Sender<Event>,
) -> Result<()> {
    let (r, mut w) = tokio::io::split(conn);
    let mut lines = BufReader::new(r).lines();
    while let Some(line) = lines.next_line().await? {
        let resp = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Subscribe) => {
                let mut rx = events.subscribe();
                write_msg(&mut w, &Response::Ok).await?;
                loop {
                    let event = tokio::select! {
                        event = rx.recv() => event,
                        // nothing more is asked here: this notices a client that has gone
                        line = lines.next_line() => match line? {
                            Some(_) => continue,
                            None => return Ok(()),
                        },
                    };
                    match event {
                        Ok(ev) => write_msg(&mut w, &Response::Event(ev)).await?,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return Ok(()),
                    }
                }
            }
            Ok(req) => handler.handle(req).await,
            Err(e) => Response::error(format!("bad request: {e}")),
        };
        write_msg(&mut w, &resp).await?;
    }
    Ok(())
}
