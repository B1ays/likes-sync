//! Shared domain model, configuration, storage and secret handling for likes-sync.
//! Without the `native` feature only the data types are built (for the browser client).

pub mod config;
#[cfg(feature = "native")]
pub mod db;
#[cfg(feature = "native")]
pub mod fingerprint;
#[cfg(feature = "native")]
pub mod instance;
pub mod i18n;
pub mod links;
pub mod model;
#[cfg(feature = "native")]
pub mod paths;
#[cfg(feature = "native")]
pub mod preview;
pub mod protocol;
pub mod service;
pub mod text;
#[cfg(feature = "native")]
pub mod secrets;
#[cfg(feature = "native")]
pub mod xmp;

pub use config::Settings;
pub use model::*;
