# Architecture

Chrysalis is a native handheld frontend for Windows 11 and Linux, modelled on Cocoon Shell 3.x in Single-Screen Mode.
It is an independent project and contains no Cocoon code, artwork or configuration files.

## Upstream facts checked (24 December 2026)

| Fact | Consequence |
|---|---|
| `KansoMirai/CocoonFE` has no licence file | Platform YAML is not copied. Built-in files are original and follow the same schema |
| Upstream players are Android intents (`app`, `action`, `extras`) | Windows players use `exe` and `args`. Upstream files load; their Android players are skipped |
| Theme packages are documented (`theme.json`, `wallpapers/`, `sounds/`, `smart_folders/`, `icon_overlays/`) | Implemented to the documented field names and ranges |
| Not documented: Glass defaults, custom smart-rule syntax, widget sizes, number of zoom levels, whether the wallpaper follows focus | Our own choices, listed below |

Our choices: focus-driven backdrop (on, can be turned off), four zoom levels, widget sizes, `all`/`any` smart rules, folder colour values.

## Stack

Rust, `wgpu` on Direct3D 12 or Vulkan, `winit`, `glyphon` for text, SQLite. No web view.

Slint and Tauri were rejected because glass, Cover Flow and backdrop transitions need custom shader passes over
the live scene, and a web view costs memory and start-up time that a handheld does not have to spare.

## Layers

```
app.rs            window, event loop, workers, AppCmd dispatch, suspend and resume
ui/               screens: state + handle(Action) + draw(DrawList). No I/O, no OS calls
  kit.rs          panel, ring, list, rows, confirm dialog
  home.rs         hero + grid, pages, zoom, Standard / Carousel / Cover Flow, Edit Grid
  info.rs menus.rs chrome.rs widgets.rs pods.rs settings.rs wizard.rs
gfx/              draw.rs is the contract; renderer.rs is the only wgpu user
library/          scanners return Found; no database writes
  steam epic gog xbox watched recomp noise platforms smart
scrape/           SteamGridDB, ScreenScraper, IGDB, HowLongToBeat
sys/              every OS call: pad launch desktop secret status hardware rice
db.rs schema.sql  SQLite, migrations through PRAGMA user_version
model.rs config.rs theme.rs audio.rs
```

`ui` depends on `gfx::draw`, never on `gfx::renderer`. `sys` has a Windows and a Linux version of pad, launch, status and desktop. Hardware control and ricing are Windows only, and `Ctx::windows` hides their pages elsewhere.

## Threads

The main thread runs the window, input and rendering. One worker runs jobs that must not overlap (scan, scrape, hardware and
Windows changes). One thread polls status. One thread lives as long as a game session. Workers have their own SQLite connection.

## Invariants

- **Scans never lose data.** A game that disappears is marked `missing`. Only sources whose scan finished, and roots that were reachable, can mark anything.
- **User edits win.** `user_edited` rows are skipped by scans and scrapes.
- **While a game runs** nothing is drawn, the audio device is released, polling stops, and the session thread sleeps between checks.
- **Hardware writes** come only from an explicit action, are clamped, and are refused on unknown models.
- **Desktop ricing** runs only from its button in Settings. The snapshot reaches disk before the first change. `explorer.exe` stays the Windows shell.
- **API keys** are encrypted with DPAPI on Windows, are files only the user can read on Linux, and are never written to `settings.json` or logs.
