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
    // Keep eight listening instances available even while an executor worker
    // is busy. Creating only one instance left concurrent GUI requests waiting
    // for the accept loop to run again, producing ERROR_PIPE_BUSY.
    const LISTENERS: usize = 8;
    let mut listeners = tokio::task::JoinSet::new();
    let mut servers = Vec::with_capacity(LISTENERS);
    for index in 0..LISTENERS {
        servers.push(ServerOptions::new().first_pipe_instance(index == 0).create(&pipe)?);
    }
    for mut server in servers {
        let (pipe, handler, events) = (pipe.clone(), handler.clone(), events.clone());
        listeners.spawn(async move {
            loop {
                server.connect().await?;
                let conn = server;
                server = ServerOptions::new().create(&pipe)?;
                let (handler, events) = (handler.clone(), events.clone());
                tokio::spawn(async move {
                    if let Err(e) = connection(conn, handler, events).await {
                        tracing::debug!("ipc connection ended: {e:#}");
                    }
                });
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        });
    }
    // A listener failure is still fatal, just as when there was one listener.
    match listeners.join_next().await {
        Some(result) => result?,
        None => Ok(()),
    }
}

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
                    tokio::select! {
                        // Free abandoned subscriptions even when no events are emitted.
                        _ = lines.next_line() => return Ok(()),
                        event = rx.recv() => match event {
                            Ok(ev) => write_msg(&mut w, &Response::Event(ev)).await?,
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => return Ok(()),
                        }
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
