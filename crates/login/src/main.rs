//! likes-login: the sign-in window as its own program, for Linux. See lib.rs.

#![windows_subsystem = "windows"]

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    likes_login::run(&args)
}
