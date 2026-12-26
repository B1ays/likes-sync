# Changelog

[Русская версия](CHANGELOG.ru.md)

## 0.2.0 (2026-12-26)

### New

- **Similar pictures.** The "Similar" button finds pictures in your library with similar content, drawings and photos alike. It needs the full set of AI features; everything is compared on your computer.
- **Plugins.** Other services can be added from a `.zip` file under Accounts → Plugins. Before installing, the program shows which sites the plugin will contact. Install plugins only from trusted sources. [How to write one](https://github.com/B1ays/likes-sync/blob/v0.2.0/docs/PLUGINS.md).
- **Cancelling.** A sync and a sorting pass can be stopped. What is downloaded stays, the rest waits for the next sync.
- **Progress.** The main bar of the overview also shows sorting and text recognition, with the time left.
- **Keyboard.** Tab reaches every part of the interface, and the focused element has a frame.
- **Window.** It has its own frame in the colors of the theme.
- **Library.** Cards show which service a picture came from, the filter offers every folder, and long recognized text folds and scrolls.

### Better

- When a service asks to slow down, downloads pause and go on by themselves; the files no longer count as failed.
- Finding copies in very large libraries is much faster.
- The window stays responsive while files are being saved, and no longer loses touch with the background part when it is busy.

### Fixed

- A sync that broke off halfway no longer makes the next one miss older posts.
- In a phone's browser the page and the address bar scroll together.
- Escape and the arrows keep working in the viewer and after a search.

### Updating from 0.1.0

- Quit the program from the tray before replacing its files. The library, settings and sign-ins stay.
- The database is updated at the first start, and 0.1.0 is not meant to work with it afterwards. To be able to go back, copy the [data folder](https://github.com/B1ays/likes-sync/blob/v0.2.0/README.md#where-data-lives) first.
- If you unpack the Windows version into a new folder, turn "Start with Windows" off and on again in the settings.
- With the full set of AI features, stored pictures are prepared for the similar search once, in the background. A large library can take a while.

Some of the improvements to downloading and responsiveness are based on ideas by Ruslik31 ([#1](https://github.com/B1ays/likes-sync/pull/1)).
