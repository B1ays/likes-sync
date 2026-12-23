# Texts of the program

One file per language: `ru.toml` and `en.toml`. The program has them built in, so rebuild it after a change.

- `[section]` and the key make the name: `theme` in `[settings]` is `t!(settings.theme)` in the code and `{{settings.theme}}` in the HTML pages.
- `{name}` is filled in by the code. Both languages need the same parameters; their order may differ.
- A text that depends on a number has forms and the parameter `{n}`: `files = { one = "{n} file", other = "{n} files" }`. Russian needs `one`, `few` and `many`.
- `{e}` is the text of an error; it may come from the system or a library and stay in English.

The build stops when a text is missing in one of the languages, has other parameters or is not used correctly in the code. `cargo test -p likes-core` finds texts that are no longer used.

## Another language

1. Copy `en.toml` and translate it.
2. Add the language to `LANGS` in `crates/core/build.rs`, to `Lang` in `crates/core/src/i18n.rs` (with its rule for the forms), and to `LanguageChoice` in `crates/core/src/config.rs`.
3. Add it to the language list on the settings page and in `docs/openapi.yaml`.
