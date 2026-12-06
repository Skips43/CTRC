use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{env, panic};

use cascade_tile_scanner::cluster::Cluster;
use cascade_tile_scanner::tiles::{rate, total, Rating, Tile};
use cascade_tile_scanner::watcher::{watch, Event};

#[cfg(any(windows, feature = "typecheck-win"))]
mod win;

/// The tiles currently shown by the overlay (None = nothing read yet).
pub type SharedTiles = Arc<Mutex<Option<[Tile; 3]>>>;

const USAGE: &str = "\
Cascade tile scanner

Usage: cascade-tile-scanner [--console] [--log <path to EE.log>]

  --console   print reads in this window instead of drawing the overlay
  --log PATH  read a different log file (default: %LOCALAPPDATA%\\Warframe\\EE.log)

Stop it with Ctrl+C in this window.";

fn main() {
    let mut console = false;
    let mut log: Option<PathBuf> = None;
    let mut args = env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--console" => console = true,
            "--log" => match args.next() {
                Some(p) => log = Some(PathBuf::from(p)),
                None => die("--log needs a path"),
            },
            "-h" | "--help" => {
                say(USAGE);
                return;
            }
            other => die(&format!("unknown option {other}\n\n{USAGE}")),
        }
    }

    let path = log.or_else(default_log_path).unwrap_or_else(|| {
        die("Could not work out where EE.log is. Pass it with --log <path>.")
    });

    #[cfg(windows)]
    win::disable_quick_edit();

    say(format!("Reading {}", path.display()));
    if console || !cfg!(windows) {
        run_console(path);
    } else {
        run_overlay(path);
    }
}

fn die(msg: &str) -> ! {
    say(msg);
    process::exit(2);
}

fn default_log_path() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Warframe").join("EE.log"))
}

/// Like println! but never panics if the console is gone or closed.
fn say(msg: impl std::fmt::Display) {
    let _ = writeln!(std::io::stdout(), "{msg}");
}

fn describe(tiles: &[Tile; 3]) -> String {
    let sum = total(tiles);
    let rating = match rate(sum) {
        Rating::Good => "good",
        Rating::Medium => "medium",
        Rating::Bad => "bad",
    };
    format!(
        "{} ({}) | {} ({}) | {} ({})  =>  exo {sum} [{rating}]",
        tiles[0].name, tiles[0].value, tiles[1].name, tiles[1].value, tiles[2].name, tiles[2].value
    )
}

fn log_rejected(c: &Cluster) {
    const FILE: &str = "unknown_clusters.log";
    if fs::metadata(FILE).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        return;
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(FILE) {
        let _ = writeln!(f, "--- unix time {secs} | ids {:?}", c.ids);
        for l in &c.raw {
            let _ = writeln!(f, "{l}");
        }
    }
}

fn report(ev: &Event) {
    match ev {
        Event::Tiles(t) => say(describe(t)),
        Event::Rejected(c) => {
            log_rejected(c);
            say(format!(
                "Ignored a read with unrecognised tile ids {:?} (raw lines saved to unknown_clusters.log)",
                c.tile_ids()
            ));
        }
        Event::Reset => say("New game session detected - waiting for the next cascade."),
        Event::Error(e) => say(format!("Could not read the log ({e}); retrying.")),
    }
}

/// Runs the watcher, restarting it if it ever panics, so the scanner cannot silently die.
fn watch_forever(path: &Path, stop: &AtomicBool, emit: &mut dyn FnMut(Event)) {
    while !stop.load(Ordering::Relaxed) {
        let r = panic::catch_unwind(panic::AssertUnwindSafe(|| watch(path, stop, &mut *emit)));
        if r.is_ok() {
            break;
        }
        say("The log watcher hit an unexpected error; restarting it.");
        thread::sleep(Duration::from_secs(1));
    }
}

fn run_console(path: PathBuf) {
    say("Console mode. Tile reads are printed below. Ctrl+C to quit.");
    let stop = AtomicBool::new(false);
    watch_forever(&path, &stop, &mut |ev| report(&ev));
}

#[cfg(any(windows, feature = "typecheck-win"))]
fn run_overlay(path: PathBuf) {
    let display: SharedTiles = Arc::new(Mutex::new(None));
    let shared = display.clone();
    let watcher_path = path.clone();

    let result = win::run(display, move |hwnd| {
        thread::spawn(move || {
            let stop = AtomicBool::new(false);
            watch_forever(&watcher_path, &stop, &mut |ev| {
                report(&ev);
                match ev {
                    Event::Tiles(t) => {
                        set_tiles(&shared, Some(t));
                        win::notify(hwnd);
                    }
                    Event::Reset => {
                        set_tiles(&shared, None);
                        win::notify(hwnd);
                    }
                    _ => {}
                }
            });
        });
    });

    if let Err(e) = result {
        say(format!("Could not create the overlay window: {e}"));
        say("Falling back to console mode.");
        run_console(path);
    }
}

#[cfg(not(any(windows, feature = "typecheck-win")))]
fn run_overlay(_path: PathBuf) {
    unreachable!("the overlay only exists on Windows");
}

#[cfg(any(windows, feature = "typecheck-win"))]
fn set_tiles(shared: &SharedTiles, value: Option<[Tile; 3]>) {
    *shared.lock().unwrap_or_else(|e| e.into_inner()) = value;
}
