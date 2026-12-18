//! Per-user autostart through HKCU\Software\Microsoft\Windows\CurrentVersion\Run.
//! Only touched when the user flips the "Start with Windows" setting.

use std::os::windows::process::CommandExt;
use std::process::Command;

use anyhow::{Result, bail};

const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "LikesSync";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn set(enabled: bool) -> Result<()> {
    let mut cmd = Command::new("reg");
    if enabled {
        let exe = std::env::current_exe()?;
        cmd.args(["add", KEY, "/v", VALUE, "/t", "REG_SZ", "/f", "/d"]).arg(format!("\"{}\"", exe.display()));
    } else {
        cmd.args(["delete", KEY, "/v", VALUE, "/f"]);
    }
    let out = cmd.creation_flags(CREATE_NO_WINDOW).output()?;
    // deleting a missing value is fine
    if !out.status.success() && enabled {
        bail!("reg add failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}
