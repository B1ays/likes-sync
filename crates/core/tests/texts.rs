//! The texts in locales/*.toml against the code. That both languages have the same
//! texts with the same parameters, and that the code asks only for existing ones, is
//! checked when the program is built.

use std::path::Path;

fn sources(dir: &Path, out: &mut String) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs" || e == "html") {
            out.push_str(&std::fs::read_to_string(&path).unwrap());
        }
    }
}

#[test]
fn every_text_is_used() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut code = String::new();
    for krate in std::fs::read_dir(root.join("crates")).unwrap() {
        for dir in ["src", "static"] {
            let dir = krate.as_ref().unwrap().path().join(dir);
            if dir.is_dir() {
                sources(&dir, &mut code);
            }
        }
    }
    // t!( and the name may be on different lines
    let code: String = code.split_whitespace().collect();
    let texts: toml::Table =
        std::fs::read_to_string(root.join("locales/ru.toml")).unwrap().parse().unwrap();
    let mut unused = Vec::new();
    for (section, keys) in &texts {
        for key in keys.as_table().unwrap().keys() {
            let name = format!("{section}.{key}");
            if !["!(NAME)", "!(NAME,", "{{NAME}}"]
                .iter()
                .any(|form| code.contains(&form.replace("NAME", &name)))
            {
                unused.push(name);
            }
        }
    }
    assert!(unused.is_empty(), "no longer used: {unused:?}");
}
