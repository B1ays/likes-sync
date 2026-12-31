# Likes Sync: web API

**English** · [Русский](API.ru.md)

Everything the program does is available over HTTP: state, sync, sources, library, files,
settings, tokens and a stream of events. The API runs in two places:

- **server mode** (`likes-sync server`, see [SERVER.md](SERVER.md)): always on;
- **the program on a computer**: when **Web server** is turned on in the settings. It
  listens on 127.0.0.1, and with **Access from the home network** also to other devices.

The program's window and the API use the same handler, so both can do the same things.
Addresses start with `/api/v1`. Answers are JSON, times are UTC (RFC 3339).

A machine-readable description of all addresses and schemas: [openapi.yaml](openapi.yaml)
(OpenAPI 3.1).

## Authentication

There are two ways:

| Way | For | How |
|---|---|---|
| Session | browsers | `POST /api/v1/auth/login` with the password; the answer sets the cookie `ls_session` (HttpOnly, SameSite=Strict, Secure over HTTPS) for 30 days, and the session survives a restart of the program |
| Token | scripts and programs | the header `Authorization: Bearer lsk_…` |

- You create a token after signing in with the password (`POST /api/v1/tokens`) or on the
  server with `likes-sync server token create`. It is shown **once**: the program keeps only
  its hash.
- A read-only token can read everything and search (`POST /api/v1/search`), but cannot
  change anything.
- Tokens cannot change the password, manage tokens, change plugins or point the library at
  another folder: that needs a session.
- A new password ends every session. Tokens keep working until they are revoked.
- After 5 wrong passwords from one address, signing in from it is blocked for a minute: the
  answer is 429 with the header `Retry-After` (how many seconds to wait). Behind a proxy
  the address comes from `X-Forwarded-For`, but only from trusted proxies.

**CSRF protection.** If a request that changes something comes with the session cookie and
has an `Origin` header, that address must be the program's own. Otherwise the answer is
403. Requests with a token are not checked: a browser never adds a token by itself.

**Host name.** Only requests to `127.0.0.1`/`localhost`, to IP addresses (when the program
listens on the network) and to the name from `LIKES_SYNC_PUBLIC_URL` are accepted. Other
names get 421: this protects against DNS rebinding.

## Errors

| Code | Meaning |
|---|---|
| 200, 201 | the data is in the body |
| 204 | done, no body |
| 400 | a wrong request, or the operation failed: `{"error": "text"}` |
| 401 | sign-in needed (no session or a wrong token) |
| 403 | not allowed: a read-only token, a session is needed, a foreign Origin, a wrong current password |
| 404 | no such file or API address |
| 421 | unknown host name |
| 429 | too many wrong passwords |

Error texts are meant to be shown to people. They are in the language chosen in the
settings (`language`: `ru` or `en`). With `system`, the `Accept-Language` header of the request
decides, and without it the language of the computer.

## Addresses

### Sign-in and tokens

| Method and address | Body | Answer |
|---|---|---|
| `POST /api/v1/auth/login` | `{"password": "…"}` | 204 and a cookie |
| `POST /api/v1/auth/logout` | — | 204 |
| `GET /api/v1/auth/session` | — | `{"kind": "session"}` or `{"kind": "token", "token_id": "…", "read_only": true}` |
| `POST /api/v1/auth/password` (session) | `{"current": "…", "new": "…"}` | 204; you have to sign in again afterwards |
| `GET /api/v1/tokens` (session) | — | `[ApiTokenInfo]` |
| `POST /api/v1/tokens` (session) | `{"name": "backup", "read_only": true}` | 201 `{"token": "lsk_…", "info": ApiTokenInfo}` |
| `DELETE /api/v1/tokens/{id}` (session) | — | 204 |

`ApiTokenInfo`: `id`, `name`, `read_only`, `created`, `last_used`. `last_used` is only known
since the program started.

### State and events

| Method and address | Answer |
|---|---|
| `GET /healthz` (no sign-in) | `ok` |
| `GET /api/v1/info` | `{"version", "mode": "server"\|"desktop", "os": "windows"\|"linux"\|…, "folders"}` |
| `GET /api/v1/plugins` | the [plugins](PLUGINS.md): `{"plugins": [{"name", "id", "title", "version", "hosts", "state": {"is": "on", "off", "other_version" or "broken", "reason"}, "described"}], "removed": [{"id", "title", "hidden"}]}` |
| `GET /api/v1/status` | `DaemonStatus`: sync phase, progress, last and next sync, classifier, web |
| `GET /api/v1/events` | a stream of Server-Sent Events, see below |
| `GET /api/v1/stats` | storage statistics |
| `GET /api/v1/runs?limit=20` | the latest syncs |

### Plugins

All of these need a session. `{name}` is the `name` from `GET /api/v1/plugins`.

| Method and address | Body | Answer |
|---|---|---|
| `POST /api/v1/plugins/check` | the `.zip`, up to 32 MB | `{"good": {"described": {"manifest", "logo"}, "installed": [version, hosts] or null}}` or `{"bad": "what is wrong"}`; nothing is installed |
| `POST /api/v1/plugins` | the `.zip` | 204, installed or put in place of the plugin with the same id |
| `PATCH /api/v1/plugins/{name}` | `{"enabled": false}` | 204, switched off or on |
| `DELETE /api/v1/plugins/{name}` | — | 204, removed with the sign-in and the settings of its service; the files stay |
| `POST /api/v1/plugins/removed/{platform}/hide` | — | 204, do not list a service that is left without its plugin |

A sync in progress is stopped for a change and started again after it.

### Sync and library

| Method and address | Body | Answer |
|---|---|---|
| `POST /api/v1/sync` | empty or `{"platform": "reddit"\|"x"\|"tumblr"\|"bluesky"\|"pixiv"}` | 204, the sync has started |
| `POST /api/v1/sync/cancel` | — | 204, stop the sync; what has not been downloaded stays in the queue. Also 204 when nothing is running |
| `POST /api/v1/media/retry-failed` | — | 204, retry the failed downloads |
| `POST /api/v1/components/download` | `{"component":"siglip"}` or `{}` | 204, download one component (`siglip`, `siglip_text`, `tagger`, `ocr`, `runtime`, `direct_ml`, `tensor_rt`, `pixai`) or everything the current settings still need. `folders`, the classifier of folders, comes with the program: if it is in `required` but not in `installed`, its file is lost and pictures are not sorted. The state is in `components` of `/api/v1/status` and of the `status` events |
| `POST /api/v1/library/reclassify` | — | 204, analyse and sort all files again |
| `GET /api/v1/updates/notes` | — | what is new in the versions after this one: `[{"version", "published", "text"}]`, the text is Markdown. Which version is out is in `updates` of `/api/v1/status` |
| `POST /api/v1/updates/check` | — | 204, look for a new version now |
| `POST /api/v1/updates/install` (session) | — | 204, download the new version and restart with it once nothing else is being done; works when `updates.way` in the status is `install` |
| `POST /api/v1/updates/cancel` (session) | — | 204, stop the update, until the program starts to restart |
| `POST /api/v1/updates/hide` | — | 204, put away the message about the new version |
| `POST /api/v1/library/folders/move` (session) | `{"old": "C:\\Old", "new": "D:\\New"}` | 204, the files of the storage folder `old` (see `folders` in `/api/v1/stats`) are in `new` now. Moves no files; 400 when they are not there |
| `POST /api/v1/library/folders/plan` (session) | `{"platform": "pixiv", "path": "D:\\Pixiv"}` | `{"path", "files", "bytes", "copies", "free"}`: what this folder would move. Without `platform` for the folder of all services, without `path` for going back to it |
| `POST /api/v1/library/folders/set` (session) | the same and `"move_files": true` | 204, new files go there; the stored ones are moved when asked. The state is in `moving` of `/api/v1/status` |
| `POST /api/v1/library/files/move` (session) | `{"platform": "pixiv"}` or `{}` | 204, move files that are not in the folder of their service (`misplaced` in `/api/v1/stats`) |
| `POST /api/v1/library/files/move/cancel` | — | 204, stop after the file in progress |
| `GET /api/v1/local/folders` | — | `[{"id", "path", "files", "bytes", "skipped", "present", "checked_at"}]`: the user's own folders. Their files are only read |
| `POST /api/v1/local/folders/plan` (session) | `{"path": "D:\\Pictures"}` | `{"path", "parts": [{"key", "files", "bytes"}]}`: the subfolders with pictures; `.` stands for the files in the folder itself. Changes nothing |
| `POST /api/v1/local/folders` (session) | `{"path": "D:\\Pictures", "skipped": ["Drafts"]}` | 204, add the pictures of a folder without the named subfolders. The progress is in `adding` of `/api/v1/status` |
| `PUT /api/v1/local/folders/{id}/skipped` (session) | `{"skipped": []}` | 204, leave out other subfolders |
| `PUT /api/v1/local/folders/{id}/path` (session) | `{"path": "E:\\Pictures"}` | 204, the folder is at another place now; 400 when its files are not there |
| `DELETE /api/v1/local/folders/{id}` (session) | — | 204, take the folder out of the library. Its files stay on the disk |
| `POST /api/v1/library/reclassify/cancel` | — | 204, stop analysing after the file in progress. Moving files after a change of settings is not stopped |
| `POST /api/v1/search` | `MediaQuery` | `{"total", "items": [MediaRecord]}` |
| `GET /api/v1/tags?kind=character&limit=100` | — | `[{"kind", "name", "files"}]`; `kind`: `character`, `fandom`, `general` or none |
| `GET /api/v1/media/recent?limit=50` | — | `[MediaRecord]` |
| `GET /api/v1/media/{id}` | — | `MediaRecord` |
| `GET /api/v1/media/{id}/preview/{size}` | — | a preview picture |
| `GET /api/v1/media/{id}/file` | — | the original file |
| `POST /api/v1/media/{id}/show` | — | `MediaRecord`; show this copy of the picture in the library |
| `POST /api/v1/media/{id}/separate` | — | 204, show the copies of the picture as separate cards; they are not joined again |

A search returns the copies of one picture (from different services too) as one record. All
its posts are listed in `copies`; the record is found by the tags, folder and service of any
copy.

`MediaQuery`:

```json
{
  "tags": [{"kind": "character", "name": "alice"}],
  "text": ["down the rabbit hole"],
  "folder": "art",
  "platforms": ["reddit", "x"],
  "oldest_first": false,
  "limit": 60,
  "offset": 0
}
```

The order is that of the services' feeds: the newest likes first, not the files downloaded
last. `oldest_first` reverses it. Every tag must match, and every phrase from `text` must be
in the text on the picture (one or two wrong letters are forgiven in long phrases). The
recognised text is in `MediaRecord.text`. `folder` and `platforms` are optional: an empty
`platforms` means every service. Older clients can send a single `platform` instead. `limit`
is from 1 to 200.

With `similar_to`, the id of a file, only pictures like it are searched, the closest first
and at most 100; the other filters work among them, and `by_date` or `oldest_first` puts them
in the order of the library. Versions of one picture that are almost the same come as one
record, with the others in `variants`. The answer then also has `similar`: the tags and
services of all these pictures, with the number of files for each. This needs the full set of AI features.

With `description` (`"a cat asleep on a window sill"`) the search goes among the pictures that
look like these words. Weak matches are left out, so there may be none; order, filters and `similar` work the same way. `suggested` in the answer
has up to three tags of the library that mean the same. This also needs the component
`siglip_text`: `POST /api/v1/components/download` with `{"component":"siglip_text"}`. If
`similar_to` is given, `description` is ignored.

`MediaRecord.path` holds only the file name: the API does not tell where
the file is on the disk.

### Sources

| Method and address | Body | Answer |
|---|---|---|
| `GET /api/v1/sources` | — | `[{"platform", "mode", "connected", "username", "last_error", "signed_in"}]` |
| `PUT /api/v1/sources/{platform}/cookies` | `{"cookies": {"name": "value"}}` or `{"cookie_header": "a=1; b=2"}` | 204 after a check with the service |
| `POST /api/v1/sources/{platform}/login` | empty, `{"expected_mode":"cookie"}` or a Reddit link in `link` | 204, opens the sign-in window on the desktop running Likes Sync. Rejects a mismatched `expected_mode` |
| `PUT /api/v1/sources/bluesky/app-password` | `{"identifier": "name.bsky.social", "password": "xxxx-xxxx-xxxx-xxxx"}` | 204 after a check with the service |
| `POST /api/v1/sources/tumblr/oauth/start` | `{"client_id":"…"}` | 200, `{"url":"…"}` to open in a browser |
| `POST /api/v1/sources/tumblr/oauth/finish` | `{"callback_url":"…","client_secret":"…"}` | 204, Tumblr is connected |
| `DELETE /api/v1/sources/{platform}` | — | 204, signed out |

`platform`: `reddit`, `x`, `tumblr`, `bluesky` or `pixiv`. `mode`: `cookie` (sign-in on the
site) or `o_auth` (the official API). `signed_in` lists the ways with a sign-in kept. When
a sign-in by another way fails, the way that still works is chosen again.

- **Pixiv** has the feeds `pixiv_bookmarks` and `pixiv_private_bookmarks` (public and private
  bookmarks). You can only sign in through the site, with the `PHPSESSID` cookie of a
  signed-in account.
- **Bluesky** has the feeds `bluesky_likes` and `bluesky_bookmarks`. It needs an app password:
  the program does not accept the main password of the account. The password is not saved,
  only the session tokens are.
- **Tumblr** has the feed `tumblr_likes`. To sign in on a server, send the two `oauth`
  requests from one password session. An attempt expires after 10 minutes or when you get a
  new link. Send the address and the secret only in the request body over a secure
  connection.

Pasting cookies works in the “Sign in on the site” mode (`mode: "cookie"` in the settings
of the service). The cookies needed:

- **Reddit:** `reddit_session`;
- **X:** `auth_token`, `ct0` and `twid`;
- **Pixiv:** `PHPSESSID` of a signed-in account.

Before saving, the program asks the service for the user name. If the service rejects the
cookies, the answer is 400 and nothing is saved. Cookie values are never logged.
[SERVER.md](SERVER.md#signing-in-to-reddit-x-and-pixiv) explains how to copy them.

### Settings

| Method and address | Body | Answer |
|---|---|---|
| `GET /api/v1/settings` | — | `Settings` |
| `PUT /api/v1/settings` | the whole `Settings` | 204 |
| `PATCH /api/v1/settings` | JSON Merge Patch (RFC 7396) | 204 |

The API cannot change `web` (access from a browser) and `autostart`: these fields stay as
they were. On a server they are set by environment variables, on a computer in the
program's window.

```bash
curl -X PATCH https://likes.example.com/api/v1/settings \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"sync_interval_minutes": 120, "x": {"download_nsfw": false}}'
```

`classifier.ai` sets the AI features: `none` (pictures are only downloaded), `basic` (SigLIP
sorts them into folders) or `full` (also characters, fandoms, tags and the text on
pictures). When you switch to a larger choice, the missing components download by
themselves.

`onboarding: true` means a new installation where the first steps are not done yet:
components are not downloaded and the schedule does not run. Without the web interface you
can finish them like this:

```bash
curl -X PATCH https://likes.example.com/api/v1/settings \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"onboarding": false, "classifier": {"ai": "basic"}}'
```

## Event stream

`GET /api/v1/events` returns `text/event-stream`. The first event is the current `status`,
the others come as they happen:

| `event:` | `data:` |
|---|---|
| `status` | `DaemonStatus` |
| `media_saved` | `MediaRecord` |
| `sync_finished` | `SyncRun` |
| `sources_changed` | `null` |
| `plugins_changed` | `null` |
| `settings_changed` | `null` |
| `log` | `{"level": "info"\|"warn"\|"error", "message"}` |
| `quitting` | `null`: the program was closed (from the tray icon or by `Shutdown`), the stream is about to end |

The stream ends when you sign out, change the password or revoke the token. A comment comes
every 15 seconds to keep the connection open. In a browser, use
`new EventSource("/api/v1/events")`. The answer has `X-Accel-Buffering: no` so that nginx
does not buffer the stream.

## Examples

```bash
# sign in with the password and create a token for scripts
curl -c jar -H "Content-Type: application/json" -d '{"password":"…"}' https://likes.example.com/api/v1/auth/login
curl -b jar -H "Content-Type: application/json" -d '{"name":"cron"}' https://likes.example.com/api/v1/tokens

TOKEN=lsk_…
H="Authorization: Bearer $TOKEN"
curl -H "$H" https://likes.example.com/api/v1/status
curl -H "$H" -X POST https://likes.example.com/api/v1/sync
curl -H "$H" -H "Content-Type: application/json" \
  -d '{"tags":[{"kind":"fandom","name":"alice in wonderland"}],"limit":20}' \
  https://likes.example.com/api/v1/search
curl -H "$H" -o picture.jpg https://likes.example.com/api/v1/media/42/file
curl -N -H "$H" https://likes.example.com/api/v1/events

# sign in to X with cookies from a browser
curl -H "$H" -X PUT -H "Content-Type: application/json" \
  -d '{"cookie_header":"auth_token=…; ct0=…; twid=…"}' \
  https://likes.example.com/api/v1/sources/x/cookies
```
