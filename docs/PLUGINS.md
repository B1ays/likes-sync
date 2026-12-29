# Plugins

[Русская версия](PLUGINS.ru.md) · [Signing in through a browser](BROWSER_LOGIN.md)

A plugin adds a service to Likes Sync. It is a `.zip` with three files:

| File | What it is |
|---|---|
| `plugin.toml` | the description: name, feeds, hosts, ways to sign in, texts |
| `plugin.wasm` | the code: a WebAssembly component |
| `logo.svg` | the logo: a square SVG up to 64 KB, white on transparent |

The contract is version 0.1. Until 1.0 it may change, and then plugins have to be rebuilt.

## Installing

Open Accounts → Plugins → "Install from a file…" and choose the `.zip`. The program shows
which domains the plugin will connect to, and only then installs it. The service appears next
to the others at once. A new version is installed the same way: the sign-in and the settings
stay. All of this works in a browser too, but not with an API token.

- **Switched off**: the service is not updated; its sign-in and settings wait.
- **Removed**: the sign-in and the settings of the service are erased; the downloaded files
  stay in the library.

Plugins are kept in `plugins` in the [data folder](../README.md#where-data-lives), a folder
each. You can also put a folder there by hand and restart the program.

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
installing anything. Any language that builds WebAssembly components will do. Then pack
`plugin.toml`, `plugin.wasm` (up to 32 MB) and `logo.svg` at the top of a `.zip` or in one
folder in it; the whole file is up to 32 MB, and nothing else in it is read.

What the program does itself: the sign-in window, cookies and OAuth (all from
`plugin.toml`), keeping secrets, the schedule, downloads and all pages. The code answers
five questions: whose account it is, what is on a page of a feed, where a file is, and for
app passwords, how to sign in and renew the session.

- Every call starts with empty memory. Keep what you need later in `data` of the session.
- Files that are not public: `file-requests` gets the session and may add headers, such as
  cookies. A cookie of a second host is named `"host/NAME"` in `plugin.toml`.
- From the sign-in window a plugin gets only the cookies that `plugin.toml` lists in
  `cookies`, `optional_cookies` and `account_cookie`, and no others.
- The logo is drawn on a badge of `look.color`; `look.scale` is its share of the badge. On
  the cards of the library only its shape is seen, in one quiet color, so it has to read
  without colors or a background of its own. Any size and way to write the white will do.
  Links, `href` and `<!DOCTYPE>` are refused.
- `host.log` writes to the program's log. Never log sessions.
- Not possible yet: servers that differ from user to user (Mastodon), sign-in links from
  email, videos.
