//! likes-sync: one program for every mode.
//!   likes-sync                 the window (starts the background service if needed)
//!   likes-sync --background    the background service with a tray icon
//!   likes-sync server …        a server without a screen: the web interface only
//!   likes-sync --login …       the sign-in window (Windows; started by the service)

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod background;
mod bridge;
mod clipboard;
mod console;
mod desktop;
mod server;
mod thumbs;
mod ui;
mod window;

pub use window::FONT;

const USAGE: &str = "\
likes-sync — синхронизация понравившихся постов Reddit и X

  likes-sync                 открыть окно программы
  likes-sync --background    работать в фоне, со значком в трее
  likes-sync server …        режим сервера без экрана: только веб-интерфейс
                             (подробнее: likes-sync server --help)
  likes-sync --version       версия
";

fn main() {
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
    let code = match args.first().map(String::as_str) {
        None => window::main(),
        Some("--background" | "--daemon") => background::main(),
        Some("server") => {
            console::attach();
            server::main(&args[1..])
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
            print!("{USAGE}");
            0
        }
        Some("-V" | "--version") => {
            console::attach();
            println!("likes-sync {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some(other) => {
            console::attach();
            eprintln!("неизвестный параметр: {other}\n\n{USAGE}");
            2
        }
    };
    std::process::exit(code);
}
