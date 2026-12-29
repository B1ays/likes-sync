# Signing in through a browser

[Русская версия](BROWSER_LOGIN.ru.md) · [Plugins](PLUGINS.md)

## Through the site

Open **Accounts**, choose a service and press **Sign in**. Sign in in the Likes Sync window: the program waits for it and keeps the session by itself. It never reads the profiles of installed browsers.

The window opens only from the program itself. In the web interface, paste cookies from a browser where you are signed in.

## Through the official API

This works for X, Reddit and the services of plugins that support it. You need the Client ID of your own app, and the return address `http://127.0.0.1:65010/callback` in its settings at the service.

- **Sign in** opens the default browser.
- The arrow next to it lists the other browsers of this computer, as the system knows them.
- **Copy the link** is for another profile, a private window or a browser that is not in the list. The link works on this computer only. Do not share it.

Allow access on the site and confirm the sign-in on the page that opens. You have 10 minutes, and you can cancel. Changing the way to sign in or the Client ID meanwhile stops the sign-in.

A browser can be picked in the program's window only, not in the web interface or the API.

## For plugin authors

The program reads the ways to sign in from `plugin.toml`; no buttons are needed. There are examples in [auth-kit](https://github.com/Ruslik31/likes-sync-plugins/tree/master/auth-kit) (in Russian).

- `[sign_in.site]`: the addresses `login_url` and `cookie_url`, the required `cookies` and the `optional_cookies`. A plugin gets only the cookies listed here. A name like `host/NAME` belongs to another site, which must be in `hosts`. While that site is not signed in to, the title of the window names it.
- `account_cookie` tells an account from a guest. This cookie is required even when `cookies` does not list it.
- `[sign_in.oauth]`: the service's addresses, the scopes and PKCE. The program makes the link, checks the answer and asks to confirm the sign-in. Keep no secrets in a plugin.
