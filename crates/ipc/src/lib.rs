//! Daemon <-> UI protocol: newline-delimited JSON over a Windows named pipe
//! or a Unix socket.
//!
//! Every connection is request/response, except after `Request::Subscribe`,
//! when the daemon streams `Response::Event` lines until the client disconnects.

mod client;
mod protocol;
mod server;

pub use client::Client;
pub use protocol::*;
pub use server::{Handler, serve};
