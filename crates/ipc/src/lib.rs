//! Daemon <-> UI protocol: newline-delimited JSON over a Windows named pipe.
//!
//! Every connection is request/response, except after `Request::Subscribe`,
//! when the daemon streams `Response::Event` lines until the client disconnects.

mod client;
mod protocol;
#[cfg(windows)]
mod server;

pub use client::Client;
pub use protocol::*;
#[cfg(windows)]
pub use server::{Handler, serve};
