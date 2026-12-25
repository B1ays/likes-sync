# Contributing

Bug reports, ideas and pull requests are welcome, in English or Russian. Report
vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.

## Reporting a problem

Tell us:

- the version, the system, and the mode: window, web interface or server;
- what you did, what you expected and what happened;
- the lines around the error from the log in the `logs` folder
  ([where data lives](README.md#where-data-lives)).

Remove account names, links to posts and file names you do not want to show. Never attach
cookies, tokens or `secrets.bin`.

## Before you start

For anything bigger than a small fix, open an issue first, so that no work is wasted.
This matters most for new services, new pages and changes to how the program looks.

## Setting up

[Building from source](README.md#building-from-source) lists what to install and what each
crate does; [packaging/linux/BUILD.md](packaging/linux/BUILD.md) has the Linux packages.

A build from source uses the same settings and library as an installed copy. To keep them
apart, point it at other folders:

```bash
export LIKES_SYNC_CONFIG_DIR=/tmp/likes/config
export LIKES_SYNC_DATA_DIR=/tmp/likes/data
export LIKES_SYNC_STORAGE_DIR=/tmp/likes/pictures
cargo run -p likes-ui
```

In PowerShell, set them as `$env:LIKES_SYNC_CONFIG_DIR = "C:\likes-test\config"` and so on.

## Checks

GitHub Actions run these for every pull request, on Windows and Linux:

```bash
cargo fmt --all
cargo clippy --workspace --exclude likes-web --all-targets -- -D warnings
cargo test --workspace --exclude likes-web
```

The tests of plugins build two of them and are skipped without the target:
`rustup target add wasm32-wasip2`.

The window and the browser share the pages in `crates/gui`. After changing them, check the
web client too:

```bash
cargo clippy -p likes-web --target wasm32-unknown-unknown -- -D warnings
node --test scripts/wasm/navigation.test.mjs
```

To skip the commit that reformatted the whole code in `git blame`:
`git config blame.ignoreRevsFile .git-blame-ignore-revs`.

## Rules for changes

- **Texts** live in [`locales`](locales/README.md), not in the code. A new one is needed
  in both languages, or the build stops. If you do not speak one of them, say so in the
  pull request.
- **Secrets** (cookies, tokens, passwords, one-time links) are kept only in the encrypted
  store. They must not get into logs, settings, error messages, API replies or command
  lines.
- **Test data** is invented: no real accounts, posts or pictures. Tests that need the
  network are marked `#[ignore]`.
- **Settings and the database** of earlier versions must keep opening. Keys of services and
  feeds never change.
- **The HTTP API:** describe changes in [docs/openapi.yaml](docs/openapi.yaml).
- **Pages:** check them in the light and dark themes and at phone width. Add screenshots to
  the pull request, with neutral pictures.

## Adding a service

A service is two modules of the same name. Nothing else names it: the pages, the sign-in
forms, the settings and the API are built from these two.

1. What it is: `crates/core/src/service/<name>.rs`. Name, feeds, ways to sign in, links,
   logo (in `crates/core/assets/brands`) and texts. Name its feeds with `Source::literal` and add it
   to `BUILT_IN` in `service/mod.rs`.
2. What it does: `crates/providers/src/<name>.rs`. The provider that reads the feeds and
   its `Connector`, with tests on saved replies of the service. Clean those replies of real
   names and links. Add the connector to the list in `connector.rs`.

The tests point at what is still missing.

A service can also be a plugin, outside the program: see [docs/PLUGINS.md](docs/PLUGINS.md).

## Pull requests

- One topic per pull request, with commits that each make sense on their own.
- The first line of a commit message says what the commit does: "Remember where the window
  was". Explain the reason below when it is not obvious.
- Say how you checked the change, and what you could not check.

Your contribution is released under the [MIT license](LICENSE), like the rest of the
project.
