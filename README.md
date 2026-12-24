# Chrysalis

**[chrysalis.coded.horse](https://chrysalis.coded.horse)**

A native, controller-first game frontend for Windows 11, SteamOS and Linux handhelds, modelled on Cocoon Shell 3.x in Single-Screen Mode.
It is an independent project. It contains no Cocoon code, artwork or configuration files.

**Status: early version.** It runs on a ROG Xbox Ally, but many parts have only been tested off the device. See "Not verified yet" below.

## Install and update

Download `ChrysalisSetup.exe` from the latest release and run it. It installs for your user only and needs no administrator rights.
It is the app itself under another name, and **Installed apps** in Windows removes it again.
It is not code-signed, so Windows SmartScreen may show a warning first: choose **More info**, then **Run anyway**.

Chrysalis looks for new releases in the background, checks the download against the SHA-256 published with the release, and installs it when you close Chrysalis.
**Settings > System & Advanced** has the switch, a manual check and **Install now**.

### SteamOS and Linux

1. In Desktop Mode, download `ChrysalisSetup-linux-x86_64.tar.gz` from the latest release and extract it.
2. Start `ChrysalisSetup`. It installs to `~/.local/bin` for your user, without a password, and adds a menu entry.
3. On SteamOS and Bazzite it then offers to add Chrysalis to Steam. Say yes to start it in Game Mode.
   On other systems, use **Add a Non-Steam Game** in Steam.

It needs a 64-bit PC with Vulkan and glibc 2.35 or newer. The menu entry has **Uninstall Chrysalis** in its right-click menu.
See [Differences on Linux](#differences-on-linux) for what is missing there.

To release a version: change `version` in `Cargo.toml`, commit, push, and run `./release.sh`. It tests, builds and uploads the installers.

Your library, settings, artwork and log are in `%LOCALAPPDATA%\Chrysalis`, or `~/.local/share/chrysalis` on Linux. Removing the app keeps them, so delete that folder
yourself if you want them gone. If you applied desktop changes, use **Restore Stock Windows** before you remove the app.

## Controls

| Button | Home | Elsewhere |
|---|---|---|
| A | Play or open | Select |
| B | Back | Back |
| X | Game info (options on folders) | |
| Y | Search | Screenshots, in game info |
| LB / RB | Previous / next page | Previous / next tab |
| LT / RT | Zoom level | Search: RT opens the result |
| View | Quick Settings | |
| Menu | Menu, with Exit to Desktop first | |

Touch and keyboard also work. Tapping rows in long lists is only partly supported.

## In-game menu and media

Hold **View (Select)** for about a second during a game. The menu has Resume, Controller settings, Quick Settings, Exit game and
Force exit, and shows what any app on the PC is playing, with play, pause, next and previous. The Menu button on the home screen
shows the same player. **Settings > System & Advanced > In-game menu** changes or turns off the button.
While a game runs, Exit game and Force exit are also in the Start menu and in the options of that game on Home.

The menu opens Chrysalis in front of the game; it is not drawn over it. The game also receives the button you hold, and most games keep
running behind the menu unless they pause themselves. Force exit loses unsaved progress.

## Artwork and metadata

Games appear without any key. Artwork needs at least one, in **Settings > Integrations**:

- **SteamGridDB**: one key is enough for artwork.
- **IGDB**: client ID and secret. Gives descriptions and time to beat.
- **ScreenScraper**: user, password and developer credentials. For ROMs.

On Windows, keys are encrypted for your account. They are never written to the settings file or the log.
HowLongToBeat does not allow automated access, so time to beat comes from IGDB.

## RetroAchievements

Game info has an **Achievements** tab for ROMs of systems that [RetroAchievements](https://retroachievements.org) supports. It shows what you
unlocked, when, and what is left. The in-game menu opens it too. Add your user name and web API key in **Settings > Integrations**. The key is in your
settings on the site. Chrysalis never needs your password.

Your emulator does the unlocking, so sign in to RetroAchievements there as well. Cartridge games are recognised by their file, the way the site does it.
Disc games are matched by name, so Chrysalis can't tell whether your copy is a supported version.

## Importing ROMs

**Menu > Import ROMs** takes one file or a whole folder. Chrysalis reads each file to find its system, shows the list, and moves the
games into `<ROM folder>/<system>` once you press Import. Turn on **Keep the originals** to copy instead. It never replaces a file.
Files it can't identify, such as arcade zips, wait for you to choose a system.

Every system you have games for, and your PC ports, get a folder on Home. Turn this off with **Settings > Library & Data > Automatic folders**.
A folder you delete does not come back.

## Sort Downloads

**Settings > Library & Data > Sort Downloads** looks through your Downloads folder for emulators, PC ports and ROMs, shows where each would go,
and moves what you leave switched on. Turn on **Choose the folders myself** to set the folders. Installers and other files stay where they are.
**Remove leftover ROM archives** sends a zip, rar or 7z to the Recycle Bin only if every game file in it exists byte for byte in your ROM folder.
A folder whose games or programs were moved out goes to the Recycle Bin too, if only text files and links are left in it. Any other file keeps it.

## Missing emulators

**Settings > Library & Data > Get missing emulators** lists what your games still need. After you confirm, it downloads PCSX2, RPCS3, DuckStation,
PPSSPP, Cemu, xemu, Xenia Canary, melonDS, Azahar, Vita3K and RetroArch with the right cores from their official releases into
`Emulators` in your user folder. Starting a game without an emulator opens the same list. Dolphin opens its download page instead, because its
site does not allow automatic downloads. Switch emulators are not offered; choose yours under **Emulators**.
Chrysalis does not provide BIOS files, firmware or decryption keys. Those have to come from your own console.

## Crossed-out Mii faces

Tomodachi Life and other 3DS games draw Mii faces with a system file that Azahar can't include. Choose **Missing Mii faces** in the options of a 3DS game.
If the folder of an older Citra or Lime3DS has the file, Chrysalis offers to copy it. Otherwise it comes from your own 3DS: start the
[Azahar Artic Setup Tool](https://github.com/azahar-emu/ArticSetupTool) on it, type in the address it shows, and Chrysalis starts the transfer in Azahar.

## Unpacked Wii U games

A folder with `code`, `content` and `meta` counts as one game, wherever it lies in a watched folder. The name comes from `meta.xml`.
Virtual Console games come in the same package. They are listed under their own system (NES, SNES, N64, DS, GBA, TurboGrafx-16 or Wii).
Cemu runs them, except Wii games, which need Dolphin.
Turn on **Settings > Library & Data > Original games instead of Virtual Console** to take the ROM out of NES, SNES, N64, DS, GBA and TurboGrafx-16
packages and play it in the emulator you use for that system. The ROMs go to `originals` in the data folder, and the packages are not changed.
Some DS packages hold a scrambled ROM. Chrysalis looks for the key in the package itself and in a `bios7.bin` beside melonDS. Without it, these
games start in RetroArch's DeSmuME core, which can read them. Famicom Disk, TurboGrafx CD and S-DD1 games stay in Cemu. Saves do not carry over. A game you renamed keeps the way it starts.
Updates and DLC are left out, because Cemu has to install them: **File > Install game title, update or DLC**.

## Recomps

**Search for a recomp** in a game's options looks for native ports. The matches come from Chrysalis' own list and the catalogue of
[recomplauncher.com](https://recomplauncher.com), or from GitHub's search if neither has the game. Ports of the game's own system come first, then the rest by system.

**Download and set up** takes the Windows version from the developer's GitHub release and puts it in your ports folder. Ports with a
[`recomplauncher.json`](https://github.com/elripalda/RecompLauncher/blob/main/docs/DEVELOPERS.md) are set up with the ROM you searched from, if it is the version they need.
Others ask for your copy of the game when they start. Chrysalis does not check these programs, and never downloads games.
The search downloads the whole catalogue once a day. Your game's title is only sent if GitHub's search is needed.

## Optimize Handheld

**Menu > Optimize Handheld** lists preinstalled apps and taskbar buttons with a suggestion for each. You choose what stays, read the
summary, and confirm. It can only remove apps on its own list, never the Store, Xbox, Game Bar, Armoury Crate, drivers or security.
**Restore the taskbar** undoes the taskbar changes. Removed apps lose their local data and have to be installed again from the Microsoft Store.
Windows does not let programs add taskbar buttons, so pin Chrysalis yourself: right-click it on the taskbar while it runs.

## Desktop changes ("ricing")

Nothing changes unless you ask. In **Settings > Desktop**, turn on the parts you want, choose **Rice Windows for Handheld**, read the
list, and confirm. Your current values are saved first, and **Restore Stock Windows** puts them back.

## Handheld hardware

Power, fan and lighting controls work only on models the app recognises. The ROG Ally (RC71), Ally X (RC72), Xbox Ally (RC73YA)
and Xbox Ally X (RC73XA) have full support. No official limits are published for the Xbox Ally's firmware, so its power stays within
AMD's 6 to 20 W rating for the chip.
Legion Go and MSI Claw get CPU boost and display controls. Other models get no hardware writes at all.

Turn off Handheld Companion or similar tools first: two programs that set power limits work against each other.
Changing the VRAM size needs a restart and asks first.

## Differences on Linux

- **Emulators** come from Flathub, for your user only. Packages, AppImages in `~/Applications`, and `~/Emulators` are found too. A Flatpak emulator may read the folder of the game it starts, for that run only.
- **Stores**: only Steam is scanned. Epic, GOG and Xbox games have no official Linux launcher.
- **Windows games** in watched folders start with `umu-run` or `wine` if one is installed. Native games count if they are an AppImage, a `.x86_64` file or have a `start.sh`.
- **Recomps**: the search works, but opens the GitHub page instead of installing.
- **No in-game menu button**, because Linux does not let a program come to the front by itself. Switch to Chrysalis with the Steam menu or your desktop; the running game is then in its Menu, with Exit game and Force exit.
- **Not there**: Optimize Handheld, desktop changes, handheld hardware controls, refresh rate and Do Not Disturb.
- **API keys** are not encrypted. They are in files that only your user can read.

## Not verified yet

These need a real device:

- Game launching and focus return for Steam, Epic, GOG, Xbox and emulators, and playtime across sleep.
- Every hardware control, and Armoury Crate detection.
- Desktop changes and their restore.
- Optimize Handheld: reading and unpinning taskbar buttons, and removing apps.
- The in-game menu button, exiting games, and media controls.
- Sort Downloads on a real Downloads folder, and updating from one release to the next.
- 120 FPS on the handheld GPU, and start-up under 100 ms. The log records the first-frame time of every start.
- Everything on a Steam Deck or in SteamOS Game Mode. The Linux version was only run on a desktop PC.
- Live answers from SteamGridDB, IGDB, ScreenScraper and RetroAchievements.

If something fails, `chrysalis.log` in the data folder says what happened.

## Known limits

- Do Not Disturb opens the Windows notification settings. Windows has no supported way for an app to switch it.
- A game exe that restarts itself through Steam can end its play session early. Games found by the Steam scan are not affected.
- OpenGOAL starts Jak 1. For Jak 2, set the launch arguments to `-v --proj-path <data folder> --game jak2 -- -boot -fakeiso`.
- One folder gives one port, so OpenRA appears as Red Alert only.

## Build

On Windows: `cargo build --release`. On Linux, with `cargo-zigbuild` and `zig`:
`cargo zigbuild --release --target x86_64-pc-windows-gnu`. For Linux itself: `cargo build --release`, which needs the ALSA headers.

- `cargo test` runs the tests.
- `cargo run --example screens -- <folder>` renders every screen to PNG with sample data.
- `CHRYSALIS_DIR` moves the data folder and `CHRYSALIS_WINDOWED=1` opens a window, both for development.

The design is described in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Poppins is used under the SIL Open Font License, in `assets/fonts`.
