//! Small building blocks styled after the mockups (shared with the browser client),
//! plus the ones that need this computer.

pub use likes_gui::ui::*;

/// Folder name shown to the user for a stored category key.
pub fn folder_label(settings: &likes_core::config::Settings, key: Option<&str>) -> String {
    likes_gui::ui::folder_label(&settings.classifier.folders, key)
}

/// Opens a file, its folder (selected in Explorer) or a web page.
pub fn open_file(path: &str) {
    let _ = open::that_detached(path);
}

#[cfg(windows)]
pub fn show_in_folder(path: &str) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
}

/// Asks the file manager to show the file selected (FileManager1 over D-Bus:
/// Nautilus, Dolphin, Nemo, Caja…); without one, opens the folder.
#[cfg(not(windows))]
pub fn show_in_folder(path: &str) {
    let path = path.to_string();
    std::thread::spawn(move || {
        let shown = std::process::Command::new("dbus-send")
            .args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "--type=method_call"])
            .args(["/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"])
            .arg(format!("array:string:{}", file_uri(&path)))
            .arg("string:")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !shown && let Some(dir) = std::path::Path::new(&path).parent() {
            let _ = open::that_detached(dir);
        }
    });
}

/// file:// URI with everything but unreserved characters and '/' percent-encoded.
#[cfg(not(windows))]
fn file_uri(path: &str) -> String {
    let mut out = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
