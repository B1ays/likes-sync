//! Turns locales/*.toml into code: a constant for each text, a struct with the
//! parameters for each text that has them. So a wrong key, a missing parameter or a
//! text without a translation stops the build. See src/i18n.rs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// In the order of `Lang`; the first one names the keys. With the plural forms each needs.
const LANGS: [(&str, &[&str]); 2] = [("ru", &["one", "few", "many"]), ("en", &["one", "other"])];

/// The forms of one text; a single one unless it depends on a number.
type Forms = Vec<String>;

fn read(dir: &Path, code: &str, plural: &[&str]) -> BTreeMap<(String, String), Forms> {
    let path = dir.join(format!("{code}.toml"));
    println!("cargo:rerun-if-changed={}", path.display());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let table: toml::Table = text.parse().unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut out = BTreeMap::new();
    for (section, texts) in table {
        let texts = texts
            .as_table()
            .unwrap_or_else(|| panic!("{code}.toml: {section} is not a section"))
            .clone();
        for (key, value) in texts {
            let forms = match value {
                toml::Value::String(s) => vec![s],
                toml::Value::Table(t) => {
                    assert_eq!(
                        t.len(),
                        plural.len(),
                        "{code}.toml: {section}.{key} needs the forms {plural:?}"
                    );
                    let form = |f: &&str| {
                        t.get(*f)
                            .and_then(|v| v.as_str())
                            .unwrap_or_else(|| {
                                panic!("{code}.toml: {section}.{key} has no form {f:?}")
                            })
                            .to_string()
                    };
                    plural.iter().map(form).collect()
                }
                _ => panic!("{code}.toml: {section}.{key} is not a text"),
            };
            assert!(forms.iter().all(|f| !f.is_empty()), "{code}.toml: {section}.{key} is empty");
            out.insert((section.clone(), key), forms);
        }
    }
    out
}

/// The names in braces.
fn params(forms: &Forms) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for form in forms {
        let mut rest = form.as_str();
        while let Some((_, tail)) = rest.split_once('{') {
            let (name, tail) =
                tail.split_once('}').unwrap_or_else(|| panic!("no closing brace: {form}"));
            assert!(
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "bad parameter {name:?}: {form}"
            );
            out.insert(name.to_string());
            rest = tail;
        }
    }
    out
}

fn main() {
    let dir = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../locales");
    let all: Vec<_> = LANGS.iter().map(|(code, plural)| read(&dir, code, plural)).collect();
    for (i, (code, _)) in LANGS.iter().enumerate().skip(1) {
        let missing: Vec<_> = all[0].keys().filter(|k| !all[i].contains_key(*k)).collect();
        let extra: Vec<_> = all[i].keys().filter(|k| !all[0].contains_key(*k)).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "{code}.toml: no translation for {missing:?}, unknown {extra:?}"
        );
    }

    let mut table = String::new();
    let mut names = String::new();
    let mut modules = String::new();
    let mut section = "";
    for (n, (key, forms)) in all[0].iter().enumerate() {
        let wanted = params(forms);
        let counted = all.iter().any(|l| l[key].len() > 1);
        table.push_str("    [");
        for ((code, _), lang) in LANGS.iter().zip(&all) {
            let forms = &lang[key];
            assert_eq!(
                params(forms),
                wanted,
                "{code}.toml: {}.{} has other parameters",
                key.0,
                key.1
            );
            assert!(
                !counted || wanted.contains("n"),
                "{}.{} depends on a number: it needs {{n}}",
                key.0,
                key.1
            );
            write!(table, "&{forms:?}, ").unwrap();
        }
        table.push_str("],\n");
        writeln!(names, "    \"{}.{}\",", key.0, key.1).unwrap();

        if key.0 != section {
            if !section.is_empty() {
                modules.push_str("}\n");
            }
            section = &key.0;
            writeln!(modules, "pub mod {section} {{\n    use super::super::*;").unwrap();
        }
        let name = &key.1;
        if wanted.is_empty() {
            writeln!(modules, "    pub const {name}: Msg = Msg::Own({n});").unwrap();
            continue;
        }
        let fields: String = wanted
            .iter()
            .map(|p| {
                if counted && p == "n" {
                    "pub n: &'a u64, ".to_string()
                } else {
                    format!("pub {p}: &'a dyn Display, ")
                }
            })
            .collect();
        let values: String = wanted
            .iter()
            .map(|p| {
                if counted && p == "n" {
                    "(\"n\", &num(*self.n)), ".to_string()
                } else {
                    format!("(\"{p}\", self.{p}), ")
                }
            })
            .collect();
        let template = if counted {
            format!("Msg::Own({n}).form(*self.n)")
        } else {
            format!("Msg::Own({n}).get()")
        };
        writeln!(
            modules,
            "    pub struct {name}<'a> {{ {fields}}}\n    impl {name}<'_> {{ pub fn text(self) -> String {{ fill({template}, &[{values}]) }} }}"
        )
        .unwrap();
    }
    modules.push_str("}\n");
    let count = all[0].len();
    let langs = LANGS.len();
    let code = format!(
        "static TEXTS: [[&[&str]; {langs}]; {count}] = [\n{table}];\nstatic NAMES: [&str; {count}] = [\n{names}];\n\
         #[allow(non_camel_case_types, non_upper_case_globals, unused_imports)]\npub mod keys {{\n{modules}}}\n"
    );
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("texts.rs"), code).unwrap();
}
