//! The polling loop that turns `LogTailer` output into events for the UI.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::cluster::Cluster;
use crate::tailer::LogTailer;
use crate::tiles::Tile;

/// How often the log is checked. One metadata call per tick, so this is cheap.
pub const POLL_INTERVAL: Duration = Duration::from_millis(15);
const ERROR_BACKOFF: Duration = Duration::from_millis(500);

#[derive(Debug)]
pub enum Event {
    /// A cascade was read and all three tiles are known. Tiles are in log order.
    Tiles([Tile; 3]),
    /// A cascade-shaped read whose ids are not all in the table. Never shown as tiles.
    Rejected(Cluster),
    /// The game started a new log (restart) - whatever is displayed is from an old session.
    Reset,
    /// Reading the log failed. The watcher keeps retrying; this is sent once per distinct error.
    Error(String),
}

/// Runs until `stop` is set. Never gives up because of a read error.
pub fn watch(path: &Path, stop: &AtomicBool, emit: &mut dyn FnMut(Event)) {
    let mut tailer = LogTailer::new(path);
    let mut first = true;
    let mut last_error: Option<String> = None;

    while !stop.load(Ordering::Relaxed) {
        match tailer.poll() {
            Ok(poll) => {
                last_error = None;
                if poll.reset {
                    emit(Event::Reset);
                }
                // The very first read may contain the whole history of an old session; only the
                // most recent cascade of it is worth showing, and old noise is not worth logging.
                let mut last_valid = None;
                for cluster in poll.clusters {
                    match cluster.resolve() {
                        Some(tiles) if first => last_valid = Some(tiles),
                        Some(tiles) => emit(Event::Tiles(tiles)),
                        None if first => {}
                        None => emit(Event::Rejected(cluster)),
                    }
                }
                if let Some(tiles) = last_valid {
                    emit(Event::Tiles(tiles));
                }
                first = false;
                thread::sleep(POLL_INTERVAL);
            }
            Err(e) => {
                let msg = e.to_string();
                if last_error.as_deref() != Some(msg.as_str()) {
                    emit(Event::Error(msg.clone()));
                    last_error = Some(msg);
                }
                thread::sleep(ERROR_BACKOFF);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{append, cluster_for, session_header, TempDir};
    use std::fs;
    use std::sync::mpsc::{self, Receiver};
    use std::sync::Arc;
    use std::thread::JoinHandle;

    struct Running {
        stop: Arc<AtomicBool>,
        rx: Receiver<Event>,
        handle: JoinHandle<()>,
    }

    fn start(path: &Path) -> Running {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (p, s) = (path.to_path_buf(), stop.clone());
        let handle = thread::spawn(move || {
            watch(&p, &s, &mut |ev| {
                let _ = tx.send(ev);
            })
        });
        Running { stop, rx, handle }
    }

    impl Running {
        fn next(&self) -> Event {
            self.rx.recv_timeout(Duration::from_secs(3)).expect("expected an event")
        }
        fn quiet(&self, ms: u64) {
            if let Ok(ev) = self.rx.recv_timeout(Duration::from_millis(ms)) {
                panic!("unexpected event {ev:?}");
            }
        }
        fn finish(self) {
            self.stop.store(true, Ordering::Relaxed);
            self.handle.join().unwrap();
        }
    }

    fn names(ev: Event) -> [&'static str; 3] {
        match ev {
            Event::Tiles(t) => t.map(|t| t.name),
            other => panic!("expected tiles, got {other:?}"),
        }
    }

    #[test]
    fn scanner_started_before_the_game_picks_up_the_new_log() {
        let dir = TempDir::new("w-live");
        let log = dir.file("EE.log");
        let w = start(&log); // game not running yet: no file at all
        w.quiet(100);
        append(&log, &session_header("first launch"));
        append(&log, &cluster_for(402, 120, 78));
        assert_eq!(names(w.next()), ["Hangar", "Serenity", "Laboratory"]);
        w.finish();
    }

    #[test]
    fn history_is_collapsed_to_the_latest_cascade() {
        let dir = TempDir::new("w-history");
        let log = dir.file("EE.log");
        append(&log, &cluster_for(78, 78, 78));
        append(&log, "1.0 Sys [Info]: gap\n");
        append(&log, &cluster_for(33, 1, 1)); // old noise, must not be reported
        append(&log, "1.0 Sys [Info]: gap\n");
        append(&log, &cluster_for(87, 105, 119));
        let w = start(&log);
        assert_eq!(names(w.next()), ["Hall of legends", "Brig", "Agri-zone"]);
        w.quiet(150);
        w.finish();
    }

    #[test]
    fn unrecognised_reads_are_rejected_not_shown() {
        let dir = TempDir::new("w-reject");
        let log = dir.file("EE.log");
        append(&log, &session_header("a"));
        let w = start(&log);
        w.quiet(100);
        append(&log, &cluster_for(402, 120, 78));
        assert_eq!(names(w.next())[0], "Hangar");
        // what alt-tab used to produce: ids that are not tiles
        append(&log, "5.0 Sys [Info]: focus lost\n");
        append(&log, &cluster_for(33, 1, 1));
        match w.next() {
            Event::Rejected(c) => assert_eq!(c.tile_ids(), [Some(33), Some(1), Some(1)]),
            other => panic!("expected Rejected, got {other:?}"),
        }
        // and the scanner is still alive afterwards
        append(&log, "5.0 Sys [Info]: focus back\n");
        append(&log, &cluster_for(493, 164, 226));
        assert_eq!(names(w.next()), ["Schoolyard", "Amphitheatre", "Albrecht park"]);
        w.finish();
    }

    #[test]
    fn game_restart_resets_then_reads_the_new_session() {
        let dir = TempDir::new("w-restart");
        let log = dir.file("EE.log");
        append(&log, &session_header("old old old old old old old old"));
        append(&log, &cluster_for(402, 402, 402));
        let w = start(&log);
        assert_eq!(names(w.next()), ["Hangar", "Hangar", "Hangar"]);

        fs::write(&log, session_header("n")).unwrap();
        assert!(matches!(w.next(), Event::Reset));
        append(&log, &cluster_for(78, 142, 144));
        assert_eq!(names(w.next()), ["Laboratory", "Habitat", "Lunaro"]);
        w.finish();
    }

    #[test]
    fn read_errors_do_not_stop_the_watcher() {
        let dir = TempDir::new("w-error");
        // a directory where the log should be: reading it fails every time
        let w = start(&dir.0);
        match w.next() {
            Event::Error(_) => {}
            other => panic!("expected Error, got {other:?}"),
        }
        // same error is not repeated
        w.quiet(700);
        w.finish(); // and the loop was still alive to notice `stop`
    }
}
