# Chrysalis

A native, controller-first game frontend for Windows 11 handhelds, modelled on Cocoon Shell 3.x in Single-Screen Mode.
It is an independent project. It contains no Cocoon code, artwork or configuration files.

**Status: first build. It has not run on real Windows or on a handheld yet.** See "Not verified yet" below.

## Install

1. Copy `chrysalis.exe` to the handheld, for example to `C:\Games\Chrysalis\`.
2. Run it. The file is not signed, so SmartScreen shows a warning the first time.
3. Follow the setup wizard. It ends with a library scan.

There is no installer. Your library, settings, artwork and log are in `%LOCALAPPDATA%\Chrysalis`.
To remove the app, turn off **Settings > System & Advanced > Start with Windows**, use **Restore Stock Windows** if you applied
desktop changes, then delete the exe and that folder.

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

## Artwork and metadata

Games appear without any key. Artwork needs at least one, in **Settings > Integrations**:

- **SteamGridDB**: one key is enough for artwork.
- **IGDB**: client ID and secret. Gives descriptions and time to beat.
- **ScreenScraper**: user, password and developer credentials. For ROMs.

Keys are encrypted for your Windows account and are never written to the settings file or the log.
HowLongToBeat does not allow automated access, so time to beat comes from IGDB.

## Desktop changes ("ricing")

Nothing changes unless you ask. In **Settings > Desktop**, turn on the parts you want, choose **Rice Windows for Handheld**, read the
list, and confirm. Your current values are saved first, and **Restore Stock Windows** puts them back.

## Handheld hardware

Power, fan and lighting controls work only on models the app recognises. The ROG Ally (RC71) and Ally X (RC72) have full support.
Legion Go and MSI Claw get CPU boost and display controls. Other models, including the Xbox Ally, get no hardware writes at all.

Turn off Handheld Companion or similar tools first: two programs that set power limits work against each other.
Changing the VRAM size needs a restart and asks first.

## Not verified yet

These need a real device:

- Game launching and focus return for Steam, Epic, GOG, Xbox and emulators, and playtime across sleep.
- Every hardware control, and Armoury Crate detection.
- Desktop changes and their restore.
- 120 FPS on the handheld GPU, and start-up under 100 ms. The log records the first-frame time of every start.
- Live answers from SteamGridDB, IGDB and ScreenScraper.

If something fails, `%LOCALAPPDATA%\Chrysalis\chrysalis.log` says what happened.

## Known limits

- Do Not Disturb opens the Windows notification settings. Windows has no supported way for an app to switch it.
- A game exe that restarts itself through Steam can end its play session early. Games found by the Steam scan are not affected.
- OpenGOAL starts Jak 1. For Jak 2, set the launch arguments to `-v --proj-path <data folder> --game jak2 -- -boot -fakeiso`.
- One folder gives one port, so OpenRA appears as Red Alert only.

## Build

On Windows: `cargo build --release`. On Linux, with `cargo-zigbuild` and `zig`:
`cargo zigbuild --release --target x86_64-pc-windows-gnu`.

- `cargo test` runs the tests.
- `cargo run --example screens -- <folder>` renders every screen to PNG with sample data.
- `CHRYSALIS_DIR` moves the data folder and `CHRYSALIS_WINDOWED=1` opens a window, both for development.

The design is described in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Poppins is used under the SIL Open Font License, in `assets/fonts`.
