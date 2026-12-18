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

pub fn show_in_folder(path: &str) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
}
