Likes Sync {VERSION}, portable version
======================================

Downloads the pictures from posts you liked or saved on Reddit, X, Tumblr,
Bluesky and Pixiv, and sorts them into folders with tags: characters, fandoms
and what is in the picture.

Start
-----
Unpack the folder anywhere and run likes-sync.exe. Nothing has to be installed.
The program starts its background part itself. That part keeps syncing after you
close the window; its icon is in the notification area next to the clock.

Modes (for the command line):
  likes-sync.exe                 the program's window
  likes-sync.exe --background    background work only, with an icon by the clock
  likes-sync.exe server          server mode: no window, only the web interface
                                 (more: likes-sync.exe server --help)

What the computer needs
-----------------------
* Windows 10 or 11, 64-bit.
* Microsoft Edge WebView2 Runtime, for signing in to Reddit, X and Pixiv.
  Windows 11 already has it; for Windows 10:
  https://developer.microsoft.com/microsoft-edge/webview2/
* Visual C++ Redistributable 2015-2022 (x64). It is usually installed already;
  if the program does not start and reports VCRUNTIME140.dll:
  https://aka.ms/vs/17/release/vc_redist.x64.exe

First start
-----------
The program offers to sign in to one of the services and to choose the AI
features: none, basic (folders, about 170 MB) or full (also characters, tags and
search by the text on pictures, about 690 MB). Using the graphics card takes
about 520 MB more. The models are downloaded from huggingface.co, github.com and
nuget.org. You can change the choice in the settings.

Where the data is
-----------------
The program keeps no data in its own folder, so you can move it or replace it
with a new version without losing anything:
* settings:              %APPDATA%\likes-sync
* database, models, log: %LOCALAPPDATA%\likes-sync
* downloaded pictures:   the folder from the settings (by default LikesSync in
                         your Pictures folder)
Account tokens and cookies are encrypted by Windows and can only be opened under
your user account on this computer.

<web>
Web server
----------
The whole program in a browser, with a password. Turn it on under "Settings",
"Web server": set a password, turn the server on and save. It needs the web
folder next to the program. Access from the home network is a separate switch;
the connection is not encrypted.

</web>
Updating
--------
The program tells about a new version and installs it with the "Update" button; how often
it looks is set in Settings, "Updates". By hand:
close the program (icon by the clock, "Quit") and replace likes-sync.exe and the
components and web folders with the new ones. Without the components folder
pictures are not sorted. The files likes-syncd.exe and likes-login.exe from
old versions are no longer needed and can be deleted. Settings and data stay.

Removing the program
--------------------
1. If it starts with Windows, turn that off in the settings.
2. Close the program (icon by the clock, "Quit") and delete its folder.
3. To delete the data too: the folders %APPDATA%\likes-sync and
   %LOCALAPPDATA%\likes-sync. The downloaded pictures are deleted separately,
   from their own folder.

Third-party components
----------------------
Likes Sync is released under the MIT license. Its text and the licenses of the
Inter and DejaVu fonts and the Lucide icons are in the licenses folder.
