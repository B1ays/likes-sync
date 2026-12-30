//! The window's pages, shown in the browser too.

pub mod accounts;
pub mod brand;
pub mod folders;
pub mod home;
pub mod library;
pub(crate) mod onboarding;
pub mod overview;
pub mod plugins;
pub mod service;
pub mod settings;
pub mod storage;

pub use crate::page::{columns, header, screen};
