//! Shared domain model, configuration, storage and secret handling for likes-sync.

pub mod config;
pub mod db;
pub mod links;
pub mod model;
pub mod paths;
pub mod secrets;

pub use config::Settings;
pub use model::*;
pub mod xmp;
