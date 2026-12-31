//! likes-sync: one program for every mode.
//!   likes-sync                 the window (starts the background service if needed)
//!   likes-sync --background    the background service with a tray icon
//!   likes-sync server …        a server without a screen: the web interface only
//!   likes-sync plugin check …  looks at a plugin without installing it
//!   likes-sync library …       the folders of the library; says where a moved one is
//!   likes-sync --login …       the sign-in window (Windows; started by the service)

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod background;
mod bridge;
#[cfg(windows)]
mod caption;
mod clipboard;
mod console;
mod desktop;
mod library;
mod placement;
mod plugin;
mod server;
mod thumbs;
mod ui;
mod window;

use likes_core::t;

pub use window::FONT;

fn main() {
    likes_core::i18n::apply(likes_core::Settings::load().unwrap_or_default().language);
    // `--after <pid>` comes from a restart: not a mode, read by the mode itself
    let mut args: Vec<String> = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == "--after" {
            it.next();
        } else {
            args.push(a);
        }
    }
    likes_core::plugins::load();
    let code = match args.first().map(String::as_str) {
        None => window::main(),
        Some("--background" | "--daemon") => background::main(),
        Some("server") => {
            console::attach();
            server::main(&args[1..])
        }
        Some("plugin") => {
            console::attach();
            plugin::main(&args[1..])
        }
        Some("library") => {
            console::attach();
            library::main(&args[1..])
        }
        // the helper that puts a new version in place, started by the old one
        Some("--finish-update") => {
            likes_daemon::updates::finish(args.iter().any(|a| a == "--window"))
        }
        #[cfg(windows)]
        Some("--login") => match likes_login::run(&args[1..]) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e:#}");
                1
            }
        },
        Some("-h" | "--help" | "help") => {
            console::attach();
            print!("{}", t!(cli.usage));
            0
        }
        Some("-V" | "--version") => {
            console::attach();
            println!("likes-sync {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some(other) => {
            console::attach();
            eprintln!("{}\n\n{}", t!(cli.unknown_option, option = other), t!(cli.usage));
            2
        }
    };
    std::process::exit(code);
}
