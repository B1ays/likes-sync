use std::sync::Arc;

use anyhow::Result;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::broadcast;

use crate::protocol::{Event, Request, Response};

#[async_trait::async_trait]
pub trait Handler: Send + Sync + 'static {
    async fn handle(&self, req: Request) -> Response;
}

/// Accepts connections forever. Returns only if the pipe cannot be created
/// (e.g. another daemon instance owns it).
pub async fn serve(pipe: String, handler: Arc<dyn Handler>, events: broadcast::Sender<Event>) -> Result<()> {
    let mut server = ServerOptions::new().first_pipe_instance(true).create(&pipe)?;
    loop {
        server.connect().await?;
        let conn = server;
        server = ServerOptions::new().create(&pipe)?;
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

async fn connection(conn: NamedPipeServer, handler: Arc<dyn Handler>, events: broadcast::Sender<Event>) -> Result<()> {
    let (r, mut w) = tokio::io::split(conn);
    let mut lines = BufReader::new(r).lines();
    while let Some(line) = lines.next_line().await? {
        let resp = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Subscribe) => {
                let mut rx = events.subscribe();
                write_msg(&mut w, &Response::Ok).await?;
                loop {
                    match rx.recv().await {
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
