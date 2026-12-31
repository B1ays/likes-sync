Likes Sync {VERSION} for Linux
==============================

Downloads the pictures from posts you liked or saved on Reddit, X, Tumblr,
Bluesky and Pixiv, and sorts them into folders with tags: characters, fandoms
and what is in the picture.

Packages
--------
* likes-sync_{VERSION}_amd64.deb: a package for Ubuntu 24.04+, Debian 13+ and
  systems based on them (Linux Mint 22, Pop!_OS 24.04, Zorin OS 18...):
      sudo apt install ./likes-sync_{VERSION}_amd64.deb
  The program appears in the applications menu.
* LikesSync-{VERSION}-x86_64.AppImage: one file, no installation:
      chmod +x LikesSync-{VERSION}-x86_64.AppImage && ./LikesSync-{VERSION}-x86_64.AppImage
  It needs libfuse2 (on Ubuntu 24.04: sudo apt install libfuse2t64).
* LikesSync-{VERSION}-linux-x64.tar.gz: a folder with the program. Unpack it and
  run ./likes-sync. The same archive is for a server without a screen
  (likes-sync server), see server/SERVER.md.

Modes
-----
  likes-sync                 the program's window
  likes-sync --background    background work only, with a tray icon
  likes-sync server          server mode: no window, only the web interface

What the system needs (AppImage and archive; the .deb installs this itself)
---------------------------------------------------------------------------
glibc 2.39 or newer (Ubuntu 24.04 and later) and these libraries:
    sudo apt install libdbus-1-3 libxcb1 libxkbcommon0 libxkbcommon-x11-0 libfontconfig1 libvulkan1
The sign-in window for Reddit, X and Pixiv (likes-login) also needs:
    sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0t64
Without them you can sign in by pasting cookies on the page of the service.

Tray icon
---------
The sync service works in the background with an icon in the notification area.
In GNOME the icon needs the AppIndicator extension. Ubuntu has it turned on; in
plain GNOME install "AppIndicator and KStatusNotifierItem Support". KDE,
Cinnamon, XFCE and MATE need nothing extra. The service also works without the
icon; you can close it from the program.

Passwords and tokens
--------------------
Account tokens and cookies are kept in an encrypted file. Its key is in the
password store of the desktop (GNOME Keyring, KWallet). Without such a store the
file is not encrypted, but only your user can read it.

Graphics card
-------------
On Linux the pictures are analysed on the processor.

Where the data is
-----------------
* settings:              ~/.config/likes-sync
* database, models, log: ~/.local/share/likes-sync
* downloaded pictures:   the folder from the settings (by default LikesSync in
                         your pictures folder, or ~/Pictures/LikesSync)
On the first start the program asks you to choose the AI features: none, basic
(folders, about 170 MB) or full (also characters, tags and search by the text on
pictures, about 690 MB). The models are downloaded from huggingface.co and
github.com. You can change the choice in the settings.
<web>
Web server
----------
The whole program in a browser, with a password. Turn it on under "Settings",
"Web server": set a password, turn the server on and save. Access from the home
network is a separate switch; the connection is not encrypted. If a firewall is
on, open port 8790 in it.
</web>
New versions
------------
The program tells you when a new version is out ("Settings", "Updates"). The
AppImage updates itself with the "Update" button and keeps its file name; for the
package and the archive the button opens the download page.

Removing the program
--------------------
1. If it starts when you sign in to the system, turn that off in the settings.
2. Close the program (tray icon, "Quit").
3. Package: sudo apt remove likes-sync. AppImage and archive: delete the file or
   the folder.
4. To delete the data too: ~/.config/likes-sync and ~/.local/share/likes-sync.
