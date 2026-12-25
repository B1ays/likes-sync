//! A plugin as one .zip: the three files, at the top or in one folder. Anything else in it
//! is ignored and never written to the disk.

use std::io::{Cursor, Read};

use anyhow::{Context, Result, bail};
use likes_core::plugins::{Stage, Store};
use likes_core::protocol::Package;
use likes_core::service::manifest::Described;
use zip::ZipArchive;

use crate::runtime::MAX_CODE;

/// The files of a plugin and the most bytes in each.
const FILES: [(&str, u64); 3] =
    [("plugin.toml", 64 << 10), ("logo.svg", 64 << 10), ("plugin.wasm", MAX_CODE)];

/// A plugin unpacked and checked, not installed yet.
pub struct Unpacked {
    stage: Stage,
    pub described: Described,
}

impl Unpacked {
    pub async fn checked(package: &[u8]) -> Result<Self> {
        let stage = Store::open()?.stage().context("cannot unpack")?;
        for (name, bytes) in unpack(package)? {
            std::fs::write(stage.path().join(name), bytes).context("cannot unpack")?;
        }
        let described = crate::check(stage.path()).await?;
        Ok(Self { stage, described })
    }

    /// Puts it into its place; [`crate::reload`] makes it work.
    pub fn install(self) -> Result<()> {
        Store::open()?.install(self.stage, &self.described.manifest.id)
    }
}

fn unpack(package: &[u8]) -> Result<Vec<(&'static str, Vec<u8>)>> {
    if package.len() > Package::MAX {
        bail!("the file is larger than {} MB", Package::MAX >> 20);
    }
    let mut zip = ZipArchive::new(Cursor::new(package)).context("not a .zip file")?;
    let names: Vec<String> = zip.file_names().filter_map(|n| Some(n.ok()?.into_owned())).collect();
    // the description tells which folder it is
    let own = |n: &&String| {
        let folder = n.strip_suffix("plugin.toml");
        folder.is_some_and(|f| f.is_empty() || f.ends_with('/') && f.matches('/').count() == 1)
    };
    let mut found = names.iter().filter(own);
    let first = found.next().context("no plugin.toml in the file")?;
    if found.next().is_some() {
        bail!("more than one plugin.toml in the file");
    }
    let folder = first.strip_suffix("plugin.toml").unwrap_or_default();
    let mut files = Vec::new();
    for (name, max) in FILES {
        let entry = zip.by_name(&format!("{folder}{name}"));
        let entry = entry.with_context(|| format!("cannot read {name}"))?;
        // what the archive says about the size is not to be trusted
        let mut bytes = Vec::new();
        entry
            .take(max + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("cannot read {name}"))?;
        if bytes.len() as u64 > max {
            bail!("{name} is larger than {} KB", max >> 10);
        }
        files.push((name, bytes));
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn only_the_three_files() {
        let good = [("plugin.toml", &b"t"[..]), ("logo.svg", b"l"), ("plugin.wasm", b"w")];
        let extra = [("../../evil.exe", &b"x"[..]), ("README.md", b"r")];
        for folder in ["", "my-plugin/"] {
            let named: Vec<(String, &[u8])> =
                good.iter().map(|(n, b)| (format!("{folder}{n}"), *b)).collect();
            let mut all: Vec<(&str, &[u8])> = named.iter().map(|(n, b)| (n.as_str(), *b)).collect();
            all.extend(extra);
            let files = unpack(&pack(&all)).unwrap();
            assert_eq!(files, good.map(|(n, b)| (n, b.to_vec())));
        }
    }

    #[test]
    fn what_is_refused() {
        let big = vec![0; 70 << 10];
        for (files, why) in [
            (vec![("other.txt", &b"x"[..])], "no plugin.toml"),
            (vec![("a/b/plugin.toml", b"x")], "no plugin.toml"),
            (vec![("../plugin.toml", b"x"), ("plugin.toml", b"x")], "more than one"),
            (vec![("plugin.toml", b"x"), ("plugin.wasm", b"x")], "cannot read logo.svg"),
            // packed it is tiny
            (vec![("plugin.toml", &big[..])], "larger than 64 KB"),
        ] {
            let e = format!("{:#}", unpack(&pack(&files)).unwrap_err());
            assert!(e.contains(why), "{e}");
        }
        assert!(unpack(b"not a zip").is_err());
    }
}
