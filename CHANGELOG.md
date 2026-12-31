# Changelog

[Русская версия](CHANGELOG.ru.md)

## 0.3.0 (2026-12-31)

### New

- **Local folders.** Pictures from your own folders join the library, with tags, search and copies: Sources → Local folders. The files are only read, never moved or changed.
- **Search by description.** Type "a cat asleep on a window sill" and choose the first suggestion. It needs one more model, about 480 MB, which is downloaded only when you ask for it.
- **A folder for each service.** The page of a service lets you choose where its files are kept. The program moves what is there already. The same is offered when you change the folder for all services.
- **Updates.** The program looks for new versions once a day and shows what is new in them. On Windows and in the AppImage it installs them with one button; if the new version does not start, the old one comes back. This works from this version on. How often to check, or not at all, is in the settings.
- **Moved libraries.** If the library folder was moved or its drive has another letter, show the program the new place, and everything is found again.
- **Browser for signing in.** With the official API you can choose the browser, or copy the link and open it yourself.
- **Arrow keys** move over the search suggestions, and Escape closes them.

### Better

- **Sorting into folders** is done by a trained classifier instead of hand-written rules. It is right more often and tells comics apart with the basic AI features too. News, quotes and instructions go to "Other".
- **Tags.** On graphics cards with 6 GB of memory or more the PixAI model finds about twice as many characters. On GeForce RTX 30 and newer it can run with NVIDIA TensorRT RTX.
- **Speed.** Sorting is up to ten times faster, and text in pictures is read about twice as fast and with fewer mistakes.
- Downloads no longer wait for sorting.
- The settings list what each level of the AI features does and how much space the components take.
- "Accounts" is now called "Sources", and the title and buttons of a page stay in place while it scrolls.

### Changed

- Characters are no longer looked for in the text of posts, only in the picture. The list of your own characters is gone.
- With the check of pictures for 18+ turned on, new files wait until the AI models are installed instead of being stored unchecked.
- API: `/api/v1/accounts` is now `/api/v1/sources`, the event `accounts_changed` is `sources_changed`, and the component `clip` is `siglip`.

### Updating from 0.2.0

- Quit the program from the tray before replacing its files. The library, settings and sign-ins stay.
- 0.2.0 cannot update itself: download this version by hand once more.
- The program will ask to download new AI models. They replace the old ones; until then new files are not sorted.
- After that the library is gone over in the background: some files get new tags, and the text in pictures is read again. A large library can take hours, and the program can be used and closed meanwhile.
- Files already sorted stay in their folders. To sort them with the new classifier, press "Sort all files again" in the settings.
- The database is updated at the first start, and 0.2.0 cannot work with it afterwards. A copy of the old one is kept as `backup/likes-v10.sqlite3` in the [data folder](https://github.com/B1ays/likes-sync/blob/v0.3.0/README.md#where-data-lives): to go back, quit the program and put it in place of `likes.sqlite3`.

Choosing the browser for a sign-in was contributed by Ruslik31 ([#3](https://github.com/B1ays/likes-sync/pull/3)).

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
