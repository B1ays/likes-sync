//! Per-user autostart, only touched when the user flips the setting:
//! * Windows: HKCU\Software\Microsoft\Windows\CurrentVersion\Run;
//! * Linux: an XDG autostart entry in ~/.config/autostart.

use anyhow::Result;

#[cfg(windows)]
pub fn set(enabled: bool) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "LikesSync";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
        anyhow::bail!("reg add failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}

#[cfg(unix)]
pub fn set(enabled: bool) -> Result<()> {
    let dir = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(d) => std::path::PathBuf::from(d),
        None => std::path::PathBuf::from(std::env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("HOME is not set"))?).join(".config"),
    }
    .join("autostart");
    let file = dir.join("likes-sync.desktop");
    if !enabled {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => return Ok(()),
        }
    }
    // an AppImage runs from a temporary mount; start the image itself
    let exe = match std::env::var_os("APPIMAGE") {
        Some(p) => std::path::PathBuf::from(p),
        None => std::env::current_exe()?,
    };
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&file, desktop_entry(&exe.to_string_lossy(), std::env::var_os("APPIMAGE").is_some()))?;
    Ok(())
}

/// The daemon starts with the session; an AppImage is started with --daemon.
#[cfg(unix)]
fn desktop_entry(exe: &str, appimage: bool) -> String {
    // Exec quoting (Desktop Entry spec): double quotes, with \ " ` $ escaped
    let mut quoted = String::from("\"");
    for c in exe.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    let args = if appimage { " --daemon" } else { "" };
    format!(
        "[Desktop Entry]\nType=Application\nName=Likes Sync\nComment=Background sync of liked posts\nExec={quoted}{args}\nIcon=likes-sync\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
    )
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn exec_is_quoted() {
        let e = super::desktop_entry("/home/a b/$x/likes-syncd", false);
        assert!(e.contains("Exec=\"/home/a b/\\$x/likes-syncd\"\n"), "{e}");
    }
}
