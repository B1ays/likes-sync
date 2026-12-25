# Plugins

[Русская версия](PLUGINS.ru.md)

A plugin adds a service to Likes Sync. It is a folder with three files:

| File | What it is |
|---|---|
| `plugin.toml` | the description: name, feeds, hosts, ways to sign in, texts |
| `plugin.wasm` | the code: a WebAssembly component |
| `logo.svg` | the logo, white on transparent |

The contract is version 0.1. Until 1.0 it may change, and then plugins have to be rebuilt.

## Installing

Put the folder into `plugins` in the [data folder](../README.md#where-data-lives) and
restart the program (in the tray menu: quit, then start it again). The service appears next
to the others. If it does not, the log says why (`plugin left out`).

Removing the folder removes the service. Its files stay in the library.

## What a plugin can do

- It goes only to the `hosts` of its `plugin.toml`, over https, and not into a local
  network. Files are downloaded from the same hosts only.
- It sees the sign-in of its own service: it needs it for the requests. It does not see
  other services, the keys of your OAuth app, your files or the library.
- It has no access to the disk, to environment variables or to other programs.
- A call is limited in memory, work and time; one that hangs is stopped.

So look at `hosts` before installing: your sign-in to that service can go there and nowhere
else. The program does not check who made a plugin.

## Writing one

Start from [plugins/example](../plugins/example). [plugin.toml](../plugins/example/plugin.toml)
explains every field, and [plugin.wit](../plugins/wit/plugin.wit) is the contract with the
code. The service in the example is made up. Copy `plugins/wit` too and set its path in
`wit_bindgen::generate!`.

```bash
rustup target add wasm32-wasip2
cd plugins/example
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/example_plugin.wasm plugin.wasm
likes-sync plugin check .
```

`plugin check` reads the description, compiles the code and calls it once, without
installing anything. Any language that builds WebAssembly components will do.

What the program does itself: the sign-in window, cookies and OAuth (all from
`plugin.toml`), keeping secrets, the schedule, downloads and all pages. The code answers
five questions: whose account it is, what is on a page of a feed, where a file is, and for
app passwords, how to sign in and renew the session.

- Every call starts with empty memory. Keep what you need later in `data` of the session.
- Files that are not public: `file-requests` gets the session and may add headers, such as
  cookies. A cookie of a second host is named `"host/NAME"` in `plugin.toml`.
- `host.log` writes to the program's log. Never log sessions.
- Not possible yet: servers that differ from user to user (Mastodon), sign-in links from
  email, videos.
