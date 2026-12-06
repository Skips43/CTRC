//! Helpers shared by the unit tests. Compiled only for `cargo test`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "cts-{}-{}-{}",
            std::process::id(),
            tag,
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One `HighLevelGraph setup <id>` log line, newline included.
pub fn line(ts: f64, id: u32) -> String {
    format!("{ts:.3} Script [Info]: HighLevelGraph setup {id} extra words\n")
}

/// Ten consecutive setup lines; tile ids sit on lines 1, 5 and 7.
pub fn cluster_for(a: u32, b: u32, c: u32) -> String {
    let ids = [33, a, 42, 16, 33, b, 42, c, 16, 33];
    ids.iter()
        .enumerate()
        .map(|(i, id)| line(100.0 + i as f64 * 0.001, *id))
        .collect()
}

/// A few ordinary log lines (over 256 bytes) that differ per `tag`, like a real session start.
pub fn session_header(tag: &str) -> String {
    (0..6)
        .map(|i| format!("0.{i:03} Sys [Info]: session {tag} starting up, step {i}, padding padding padding padding\n"))
        .collect()
}

pub fn append(path: &Path, text: &str) {
    let mut f = OpenOptions::new().create(true).append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}
