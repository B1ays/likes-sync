//! The browsers of this computer, to open a sign-in in one the user picks. Only
//! programs the system itself lists as browsers are ever started, by their id: a
//! path or a command never comes from outside.

use std::path::PathBuf;

use anyhow::{Context, Result};
use likes_core::protocol::Browser;
use likes_core::t;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    /// The name the system keeps the browser under.
    pub id: String,
    pub name: String,
    pub default: bool,
    program: PathBuf,
    /// Arguments before and after the address.
    before: Vec<String>,
    after: Vec<String>,
}

/// The default browser first, the others by name.
pub(crate) fn list() -> Vec<Browser> {
    let seen = |b: Found| Browser { id: b.id, name: b.name, default: b.default };
    sorted(system::find()).into_iter().map(seen).collect()
}

pub(crate) fn by_id(id: &str) -> Result<Found> {
    system::find().into_iter().find(|b| b.id == id).context(t!(error.no_such_browser))
}

fn sorted(mut found: Vec<Found>) -> Vec<Found> {
    found.sort_by_key(|b| (!b.default, b.name.to_lowercase()));
    found
}

impl Found {
    pub fn open(&self, url: &str) -> Result<()> {
        use std::process::Stdio;
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.before).arg(url).args(&self.after);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = command.spawn().with_context(|| format!("open {}", self.name))?;
        // a finished process stays listed on Linux until someone asks how it ended
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

#[cfg(windows)]
mod system {
    use std::path::{Path, PathBuf};

    use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
    use windows::core::{PWSTR, w};
    use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

    use super::Found;

    const BROWSERS: &str = r"Software\Clients\StartMenuInternet";

    pub fn find() -> Vec<Found> {
        let default = default_program();
        let mut out: Vec<Found> = Vec::new();
        for root in [CURRENT_USER, LOCAL_MACHINE] {
            let Ok(all) = root.open(BROWSERS) else { continue };
            let Ok(names) = all.keys() else { continue };
            for id in names {
                let Some(found) = read(&all, id, default.as_deref()) else { continue };
                // the user's own entry stands before the system's of the same name
                let known = |b: &Found| {
                    b.id.eq_ignore_ascii_case(&found.id) || same(&b.program, &found.program)
                };
                if !out.iter().any(known) {
                    out.push(found);
                }
            }
        }
        out
    }

    fn read(all: &Key, id: String, default: Option<&Path>) -> Option<Found> {
        // Internet Explorer is still listed, but only starts Edge
        if id.eq_ignore_ascii_case("IEXPLORE.EXE") {
            return None;
        }
        let key = all.open(&id).ok()?;
        let command = key.open(r"shell\open\command").ok()?.get_string("").ok()?;
        let program = program(&command).filter(|p| p.is_file())?;
        // "@file,-number" is a reference to a text in a library
        let name = key.get_string("").ok().filter(|n| !n.trim().is_empty() && !n.starts_with('@'));
        Some(Found {
            name: name.unwrap_or_else(|| id.clone()),
            id,
            default: default.is_some_and(|d| same(d, &program)),
            program,
            before: vec![],
            after: vec![],
        })
    }

    fn same(a: &Path, b: &Path) -> bool {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    }

    /// The program of a command line, quoted or not.
    pub(super) fn program(command: &str) -> Option<PathBuf> {
        let command = command.trim();
        let path = match command.strip_prefix('"') {
            Some(rest) => rest.split('"').next()?,
            None => {
                let end = command.to_ascii_lowercase().find(".exe")? + 4;
                &command[..end]
            }
        };
        (!path.is_empty()).then(|| path.into())
    }

    fn default_program() -> Option<PathBuf> {
        let mut text = [0u16; 1024];
        let mut len = text.len() as u32;
        // SAFETY: the buffer lives through the call and `len` is its size.
        let done = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_EXECUTABLE,
                w!("https"),
                w!("open"),
                Some(PWSTR(text.as_mut_ptr())),
                &mut len,
            )
        };
        done.ok().ok()?;
        let end = text.iter().position(|c| *c == 0)?;
        Some(String::from_utf16_lossy(&text[..end]).into())
    }
}

#[cfg(not(windows))]
mod system {
    use std::collections::HashSet;
    use std::path::PathBuf;

    use super::Found;

    pub fn find() -> Vec<Found> {
        let default = default_id();
        let (mut seen, mut out) = (HashSet::new(), Vec::new());
        for dir in folders() {
            let Ok(files) = std::fs::read_dir(dir) else { continue };
            for file in files.flatten() {
                let id = file.file_name().to_string_lossy().into_owned();
                // the user's own entry stands before the system's of the same name
                if !id.ends_with(".desktop") || !seen.insert(id.clone()) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(file.path()) else { continue };
                let default = default.as_deref() == Some(id.as_str());
                out.extend(super::entry(id, &text, default));
            }
        }
        out
    }

    fn folders() -> Vec<PathBuf> {
        let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let own = set("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(set("HOME")?).join(".local/share")));
        let shared = set("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share".into());
        let shared: Vec<PathBuf> = std::env::split_paths(&shared).collect();
        own.into_iter().chain(shared).map(|d| d.join("applications")).collect()
    }

    fn default_id() -> Option<String> {
        let mut ask = std::process::Command::new("xdg-settings");
        let answer = ask.args(["get", "default-web-browser"]).output().ok()?;
        Some(String::from_utf8_lossy(&answer.stdout).trim().to_owned())
    }
}

/// A browser from the text of its .desktop file.
#[cfg(any(not(windows), test))]
fn entry(id: String, text: &str, default: bool) -> Option<Found> {
    let mut fields = std::collections::HashMap::new();
    let main = text.lines().skip_while(|l| l.trim() != "[Desktop Entry]").skip(1);
    for line in main.take_while(|l| !l.starts_with('[')) {
        if let Some((key, value)) = line.split_once('=') {
            fields.entry(key.trim()).or_insert(value.trim());
        }
    }
    let has = |key: &str, item: &str| {
        fields.get(key).is_some_and(|v| v.split(';').any(|part| part.trim() == item))
    };
    if !has("MimeType", "x-scheme-handler/https")
        || !has("Categories", "WebBrowser")
        || ["Hidden", "NoDisplay", "Terminal"].iter().any(|key| has(key, "true"))
    {
        return None;
    }
    let (program, before, after) = command(fields.get("Exec")?)?;
    let name = fields.get("Name")?.to_string();
    Some(Found { id, name, default, program: program.into(), before, after })
}

/// Splits an Exec line into the program and what stands around the address.
#[cfg(any(not(windows), test))]
fn command(exec: &str) -> Option<(String, Vec<String>, Vec<String>)> {
    let (mut words, mut word, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            '\\' if quoted => word.extend(chars.next()),
            c if c.is_whitespace() && !quoted => {
                if any || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => word.push(c),
        }
    }
    if quoted {
        return None;
    }
    if any || !word.is_empty() {
        words.push(word);
    }
    let mut words = words.into_iter();
    let program = words.next().filter(|p| !p.is_empty())?;
    let (mut before, mut after, mut met) = (Vec::new(), Vec::new(), false);
    for word in words {
        match word.as_str() {
            "%u" | "%U" | "%f" | "%F" => met = true,
            // an icon, a translated name, the file itself
            "%i" | "%c" | "%k" => {}
            _ if met => after.push(word.replace("%%", "%")),
            _ => before.push(word.replace("%%", "%")),
        }
    }
    Some((program, before, after))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIREFOX: &str = r#"# a comment
[Desktop Entry]
Name=Firefox
Name[ru]=Огненная лиса
Exec=/usr/lib/firefox/firefox %u
Categories=Network;WebBrowser;
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;

[Desktop Action new-window]
Name=New Window
Exec=/usr/lib/firefox/firefox --new-window %u
"#;

    #[test]
    fn a_desktop_file_describes_a_browser() {
        let found = entry("firefox.desktop".into(), FIREFOX, true).unwrap();
        assert_eq!((found.name.as_str(), found.default), ("Firefox", true));
        assert_eq!(found.program, PathBuf::from("/usr/lib/firefox/firefox"));
        assert!(found.before.is_empty() && found.after.is_empty());
        for (from, to) in [
            ("x-scheme-handler/https", "x-scheme-handler/mailto"),
            ("WebBrowser", "Email"),
            ("[Desktop Entry]", "[Desktop Entry]\nHidden=true"),
            ("[Desktop Entry]", "[Desktop Entry]\nNoDisplay=true"),
        ] {
            assert_eq!(entry("a.desktop".into(), &FIREFOX.replacen(from, to, 1), false), None);
        }
    }

    #[test]
    fn an_exec_line_keeps_its_arguments_around_the_address() {
        let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let flatpak =
            "/usr/bin/flatpak run --branch=stable --file-forwarding org.example.Web @@u %U @@";
        let (program, before, after) = command(flatpak).unwrap();
        assert_eq!(program, "/usr/bin/flatpak");
        let run = ["run", "--branch=stable", "--file-forwarding", "org.example.Web", "@@u"];
        assert_eq!((before, after), (words(&run), words(&["@@"])));
        let (program, before, after) =
            command(r#""/opt/My Browser/web" --title "50%% \"x\"" %i"#).unwrap();
        assert_eq!(program, "/opt/My Browser/web");
        assert_eq!((before, after), (words(&["--title", "50% \"x\""]), vec![]));
        assert_eq!(command(r#""/opt/broken"#), None);
        assert_eq!(command(""), None);
    }

    #[test]
    fn the_default_browser_comes_first() {
        let found = |name: &str, default| Found {
            id: name.into(),
            name: name.into(),
            default,
            program: PathBuf::new(),
            before: vec![],
            after: vec![],
        };
        let list =
            sorted(vec![found("firefox", false), found("Chrome", false), found("Zen", true)]);
        assert_eq!(
            list.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(),
            ["Zen", "Chrome", "firefox"]
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_registered_command_names_its_program() {
        let program = |c| system::program(c).map(|p| p.to_string_lossy().into_owned());
        let path = r"C:\Program Files\Web\web.exe";
        assert_eq!(program(r#""C:\Program Files\Web\web.exe" --flag"#).as_deref(), Some(path));
        assert_eq!(program(r"C:\Program Files\Web\web.exe --flag").as_deref(), Some(path));
        assert_eq!(program(""), None);
        // whatever this computer has, it can be read
        let _ = list();
    }
}
