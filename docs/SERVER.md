# Likes Sync on a server

**English** · [Русский](SERVER.ru.md)

Server mode is the same `likes-sync` program started as `likes-sync server`: it has no
window and no tray icon, so it needs no graphical environment. It syncs your likes on a
schedule, sorts the pictures and serves a [web API](API.md) and a web interface with the
same pages as the program's window (overview, library, sources, storage, settings) and a
phone layout. The settings page in the browser also changes the password and creates
tokens for scripts.

The program speaks plain HTTP only. Put it behind nginx, Caddy or another proxy with
HTTPS. The program has its own password and tokens, so the proxy needs no authentication
of its own.

## What you need

- Linux x86_64 with glibc 2.39 or newer: Debian 13, Ubuntu 24.04 or later. Or Docker.
- The archive `LikesSync-<version>-linux-x64.tar.gz`, the same one as for a desktop.
- The packages `ca-certificates`, `libdbus-1-3`, `libxcb1`, `libxkbcommon0` and
  `libxkbcommon-x11-0`. The last three are small libraries for the program's window.
  Without them it does not start even in server mode. An X server, GTK and WebKit are not
  needed.
- Up to 1 GB of disk space for the models. The download depends on the AI features you
  choose: nothing, about 75 MB (basic) or about 600 MB (full), from HuggingFace and GitHub.

## Environment variables

| Variable | Default | What it sets |
|---|---|---|
| `LIKES_SYNC_LISTEN` | `127.0.0.1:8790` | address and port |
| `LIKES_SYNC_PUBLIC_URL` | — | the address people open, for example `https://likes.example.com`. Required behind a proxy: without it the program refuses requests to that name (421). With `https` the session cookie gets the Secure flag |
| `LIKES_SYNC_TRUSTED_PROXIES` | `127.0.0.0/8,::1` | proxies whose `X-Forwarded-For` and `X-Forwarded-Proto` the program believes. With this, wrong passwords lock out one client and not everyone |
| `LIKES_SYNC_CONFIG_DIR` | `~/.config/likes-sync` | folder with `settings.toml` |
| `LIKES_SYNC_DATA_DIR` | `~/.local/share/likes-sync` | database, secrets, models |
| `LIKES_SYNC_STORAGE_DIR` | `~/Pictures/LikesSync` | folder for the pictures until one is chosen in the settings |
| `LIKES_SYNC_COMPONENTS_DIR` | `components` next to the program | components that come with the program: the classifier of folders and, if you put them there, the models. Only read |
| `LIKES_SYNC_SECRET_KEY_FILE` | — | file with the key that encrypts the service tokens, cookies and the password (`secrets.bin`). If the file does not exist, the program creates it with mode 0600 |
| `RUST_LOG` | `info` | how detailed the log is |

The log goes to stderr, which means journald or `docker logs`. Passwords, tokens and
cookies are never logged.

A server usually has no password store (GNOME Keyring). Without
`LIKES_SYNC_SECRET_KEY_FILE` the file `secrets.bin` is kept unencrypted, readable only by
its owner, and the program warns about it in the log. It is safer to keep the key apart
from the data: with `LoadCredential` in systemd, with secrets in Docker.

`likes-sync server check` shows which addresses and folders the program will use.

## Password and tokens

```bash
likes-sync server password                    # asks for the password in the terminal
printf '%s\n' "$PASS" | likes-sync server password   # or reads a line from stdin
likes-sync server token create backup --read-only     # the token is shown once
likes-sync server token list
likes-sync server token revoke 1a2b3c4d
```

`likes-sync server` does not start without a password. The commands change `secrets.bin`,
and a running server sees the change at once. A new password ends every browser session.

Run the commands with the same environment variables as the server (the data folder and
the key file).

## First start

Open the web interface and sign in. On a new installation it leads you through three
steps: a short introduction, signing in to a service and choosing the AI features (none,
basic or full). Until the steps are done, the server downloads nothing and does not sync
on a schedule. Without a browser, a request to the API does the same, see
[API.md](API.md#settings).

If there already are settings, a connected service or pictures, the steps are skipped.

## Windows

Server mode works on Windows too: `likes-sync.exe server`. It is a windowed program, so
the command line does not wait for it to finish, and its output mixes with the prompt.
Start the commands so that the command line waits:

```bat
start /wait likes-sync.exe server password
```

In PowerShell: `Start-Process likes-sync.exe -ArgumentList "server","password" -Wait -NoNewWindow`.

On Windows the server writes its log to `%LOCALAPPDATA%\likes-sync\logs`.

## systemd

```bash
sudo useradd --system --home-dir /var/lib/likes-sync --shell /usr/sbin/nologin likes-sync
sudo mkdir -p /opt/likes-sync /etc/likes-sync
sudo tar -xzf LikesSync-*-linux-x64.tar.gz -C /opt/likes-sync --strip-components=1
sudo cp /opt/likes-sync/server/likes-sync.service /etc/systemd/system/
sudo cp /opt/likes-sync/server/server.env.example /etc/likes-sync/server.env
sudoedit /etc/likes-sync/server.env              # LIKES_SYNC_PUBLIC_URL
sudo systemctl daemon-reload

# the password: as the user of the service, with its folders
sudo systemd-run --pty --uid=likes-sync -p StateDirectory=likes-sync \
  -E LIKES_SYNC_DATA_DIR=/var/lib/likes-sync/data \
  -E LIKES_SYNC_SECRET_KEY_FILE=/var/lib/likes-sync/secret.key \
  /opt/likes-sync/likes-sync server password

sudo systemctl enable --now likes-sync
journalctl -u likes-sync -f
```

All data is in `/var/lib/likes-sync`: `config`, `data`, `pictures` and the key. To keep
the pictures elsewhere, add the folder to `ReadWritePaths=` in the unit file and choose it
in the settings.

## Docker

```bash
cd likes-sync            # the root of the repository
docker compose -f packaging/server/docker-compose.yml build
docker compose -f packaging/server/docker-compose.yml run --rm likes-sync password
docker compose -f packaging/server/docker-compose.yml up -d
```

Change `LIKES_SYNC_PUBLIC_URL` in `docker-compose.yml` before you start it. The data is in
the volumes `likes-data` (`/data`) and `likes-pictures` (`/pictures`). The port is open
only to this machine (`127.0.0.1:8790`): the proxy connects to it. In the container the
program runs as the user with uid 10001. If you mount your own folder for the pictures,
give this user write access to it. The same goes for a folder of a single service, which is
chosen on the page of the service: mount it first, for example as `/pixiv`. A folder with
your own pictures (**Sources → Local folders**) needs read access only: mount it with `:ro`.

Tokens in Docker: `docker compose … exec likes-sync likes-sync server token create cron`.

## Proxy

There are examples: `nginx.conf` and `Caddyfile` (in the `server` folder of the archive,
in `packaging/server` of the repository). The proxy has to:

- pass the host name (`Host`);
- pass `X-Forwarded-For` and `X-Forwarded-Proto`;
- not buffer `/api/v1/events`: `proxy_buffering off` in nginx, although the program also
  answers with `X-Accel-Buffering: no`.

The proxy needs no basic auth: everything except `/healthz` and the sign-in page requires
a password or a token.

## Signing in to Reddit, X and Pixiv

A server has no window where you could sign in to an account. Instead you give it cookies
from a browser where you are already signed in:

1. Open reddit.com, x.com or pixiv.net in a browser on your computer and sign in.
2. Open the developer tools (F12) → Application → Cookies.
3. Copy the values:
   - Reddit: `reddit_session`;
   - X: `auth_token`, `ct0` and `twid`;
   - Pixiv: `PHPSESSID` (for a signed-in account it starts with a number and `_`).
4. Paste them in the web interface: **Sources** → the service → **Sign in with cookies
   from a browser**. Or send them to the program yourself:

```bash
curl -X PUT https://likes.example.com/api/v1/sources/x/cookies \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"cookies": {"auth_token": "…", "ct0": "…", "twid": "…"}}'
```

The program first asks the service for the user name. If the service rejects the cookies,
they are not saved and you get an error. If the service does not answer for another reason
(the network, changes on its side), the cookies are saved and the name appears later.
These cookies give full access to the account, so send them only over HTTPS. They stop
working when you sign out in the browser. For a server it is easier to sign in in a
separate private window and close it without signing out.

Limits:

- **Reddit's one-time links** do not work on a server. The page behind the link runs
  scripts and a bot check that cannot be passed without a browser. Open the link in your
  own browser and send the cookies as described above.
- For Reddit and X, signing in through OAuth is only available on a computer with a
  browser.

## Signing in to Tumblr

Only your own device needs a browser. The server needs no public return address, and you
do not have to open port 65010 on it.

1. In the [Tumblr app settings](https://www.tumblr.com/oauth/apps), set the OAuth 2
   redirect URL to `http://localhost:65010/callback`.
2. Open the Likes Sync web interface over HTTPS or a local tunnel, sign in with the
   password and go to **Sources → Tumblr**.
3. Enter the OAuth Consumer Key, press **Get the link**, then **Open Tumblr**.
4. Allow access. If an up-to-date Likes Sync is running on this computer, press
   **Copy the return URL**. If the browser could not open localhost, copy the whole
   address from the address bar, including everything after `?`.
5. Go back to the first tab, paste the return URL and the Secret Key and press
   **Connect Tumblr**. The card should now say “Connected”.

The link belongs to your session, works for 10 minutes and is replaced when you get a new
one. If it has expired or the code exchange failed, press **Start again** and get a new
link. Do not send the URL or the Secret Key to other people. After you sign in, the server
renews the tokens itself.

## The program on a computer

The ordinary mode has a web server too: **Settings** → **Web server**. There it is off by
default and listens only to this computer, or also to other devices on the network with
**Access from the home network** turned on. After you sign in with the password, everything
is available as on a server, but over unencrypted HTTP: allow access from the network only
at home.
