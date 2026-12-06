# Cascade tile scanner

<img src="assets/icon.png" width="96" align="right" alt="icon">

Reads Warframe's `EE.log` and shows the three cascade tiles, in log order, with the total exo
value on top (green 13+, yellow 11-12, red 10 or less). Borderless, always on top, click-through,
centred at the top of the screen. Warframe must run in **Windowed** or **Borderless** mode;
exclusive Fullscreen hides any overlay.

Unofficial community tool. Not affiliated with or endorsed by Digital Extremes. It only reads the
log file the game writes (no memory reading, no injection, no network), but Digital Extremes says
that using external software with Warframe is at your own risk.

## Download (Windows)

Go to the **Releases** page of this repo and download `cascade-tile-scanner.exe`.
Windows may show "Windows protected your PC" because the file is not code-signed:
click **More info**, then **Run anyway**.

## Use

- Start it before or after the game; it waits for the log and follows it across game restarts.
- Close it with **Ctrl+C** in its console window.
- `--console` prints reads as text instead of drawing the overlay (use this to check that reading
  works, independent of the overlay): `cascade-tile-scanner.exe --console`
- `--log <path>` reads a different log file.

## Build it yourself

1. Install Rust from https://rustup.rs and the "Desktop development with C++" Build Tools.
2. Run `cargo build --release` in this folder.
3. The program is `target\release\cascade-tile-scanner.exe`.

Pushing a tag such as `v0.1.0` makes GitHub build the exe and attach it to a Release
(`.github/workflows/build.yml`).

## Tiles

Edit the table at the top of `src/tiles.rs` (one line per tile: id, name, exo value) and rebuild.
`tiles.json` is only a reference copy; the program does not read it.

A cascade whose ids are not all in the table is never shown. It is printed in the console and the
raw log lines are appended to `unknown_clusters.log` next to the program. If a new tile ever
appears in the game, that file contains its id.

## Tests

`cargo test` (parser, split writes, log restarts, error handling).
