//! Follows EE.log and yields cascade reads.
//!
//! Compared with the Python script this:
//!  * tracks the position in BYTES (Python used character counts, which drift on non-ASCII text),
//!  * only parses complete lines and keeps a half-written last line until its newline arrives,
//!  * keeps cluster state between reads, so a cluster written in several flushes is not lost,
//!  * survives the game (re)creating or truncating the log, and a log that does not exist yet.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

use crate::cluster::{Cluster, ClusterTracker};

const CHUNK: usize = 1 << 20;
/// First bytes of the file, remembered to notice that the log was replaced by a new session.
const HEADER_LEN: usize = 256;

pub struct Poll {
    /// True if the file was missing, truncated or replaced since the last poll.
    pub reset: bool,
    pub clusters: Vec<Cluster>,
}

pub struct LogTailer {
    path: PathBuf,
    pos: u64,
    header: Option<Vec<u8>>,
    partial: Vec<u8>,
    tracker: ClusterTracker,
}

impl LogTailer {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            pos: 0,
            header: None,
            partial: Vec::new(),
            tracker: ClusterTracker::new(),
        }
    }

    /// Returns true if there was anything to forget.
    fn reset_state(&mut self) -> bool {
        let dirty = self.pos != 0 || self.header.is_some() || !self.partial.is_empty();
        self.pos = 0;
        self.header = None;
        self.partial.clear();
        self.tracker = ClusterTracker::new();
        dirty
    }

    pub fn poll(&mut self) -> io::Result<Poll> {
        let mut out = Poll { reset: false, clusters: Vec::new() };

        let len = match fs::metadata(&self.path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                out.reset = self.reset_state();
                return Ok(out);
            }
            Err(e) => return Err(e),
        };

        if len < self.pos {
            out.reset |= self.reset_state();
        }
        if len == self.pos {
            return Ok(out);
        }

        let mut file = File::open(&self.path)?;

        if self.pos > 0 {
            if let Some(header) = self.header.clone() {
                if !header_matches(&mut file, &header)? {
                    out.reset |= self.reset_state();
                }
            }
        }

        file.seek(SeekFrom::Start(self.pos))?;
        let mut remaining = len - self.pos;
        let mut buf = vec![0u8; CHUNK.min(remaining as usize)];
        while remaining > 0 {
            let want = (remaining as usize).min(buf.len());
            let n = file.read(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            self.pos += n as u64;
            remaining -= n as u64;
            feed(&mut self.partial, &mut self.tracker, &buf[..n], &mut out.clusters);
        }

        if self.header.is_none() && self.pos >= HEADER_LEN as u64 {
            file.seek(SeekFrom::Start(0))?;
            let mut h = vec![0u8; HEADER_LEN];
            file.read_exact(&mut h)?;
            self.header = Some(h);
        }

        Ok(out)
    }
}

fn header_matches(file: &mut File, header: &[u8]) -> io::Result<bool> {
    file.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; header.len()];
    match file.read_exact(&mut buf) {
        Ok(()) => Ok(buf == header),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

fn feed(partial: &mut Vec<u8>, tracker: &mut ClusterTracker, bytes: &[u8], out: &mut Vec<Cluster>) {
    partial.extend_from_slice(bytes);
    let mut start = 0;
    while let Some(off) = partial[start..].iter().position(|&b| b == b'\n') {
        let end = start + off;
        let text = String::from_utf8_lossy(&partial[start..end]);
        if let Some(c) = tracker.feed_line(text.trim_end_matches('\r')) {
            out.push(c);
        }
        start = end + 1;
    }
    partial.drain(..start);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{append, cluster_for, session_header, TempDir};
    use std::fs;

    fn ids(c: &Cluster) -> [Option<u32>; 3] {
        c.tile_ids()
    }

    #[test]
    fn whole_cluster_in_one_write() {
        let dir = TempDir::new("whole");
        let log = dir.file("EE.log");
        append(&log, &session_header("a"));
        append(&log, &cluster_for(402, 120, 78));
        let mut t = LogTailer::new(&log);
        let p = t.poll().unwrap();
        assert_eq!(p.clusters.len(), 1);
        assert_eq!(ids(&p.clusters[0]), [Some(402), Some(120), Some(78)]);
        assert!(t.poll().unwrap().clusters.is_empty(), "nothing new, nothing returned");
    }

    #[test]
    fn cluster_split_across_flushes_and_mid_line() {
        let dir = TempDir::new("split");
        let log = dir.file("EE.log");
        append(&log, &session_header("a"));
        let mut t = LogTailer::new(&log);
        assert!(t.poll().unwrap().clusters.is_empty());

        let text = cluster_for(87, 105, 119);
        let lines: Vec<String> = text.lines().map(|l| format!("{l}\n")).collect();

        append(&log, &lines[..4].concat());
        assert!(t.poll().unwrap().clusters.is_empty());

        // 3 more lines plus the first half of the 8th line, no newline yet
        let eighth = &lines[7];
        let (first_half, second_half) = eighth.split_at(20);
        append(&log, &format!("{}{}", lines[4..7].concat(), first_half));
        assert!(t.poll().unwrap().clusters.is_empty());

        append(&log, &format!("{}{}", second_half, lines[8..].concat()));
        let p = t.poll().unwrap();
        assert_eq!(p.clusters.len(), 1, "cluster must survive being split across reads");
        assert_eq!(ids(&p.clusters[0]), [Some(87), Some(105), Some(119)]);
    }

    #[test]
    fn crlf_line_endings() {
        let dir = TempDir::new("crlf");
        let log = dir.file("EE.log");
        append(&log, &cluster_for(142, 144, 162).replace('\n', "\r\n"));
        let p = LogTailer::new(&log).poll().unwrap();
        assert_eq!(ids(&p.clusters[0]), [Some(142), Some(144), Some(162)]);
    }

    #[test]
    fn byte_offsets_survive_non_ascii_text() {
        let dir = TempDir::new("utf8");
        let log = dir.file("EE.log");
        append(&log, "0.1 Sys [Info]: caf\u{e9} \u{2014} \u{65e5}\u{672c}\u{8a9e} \u{1f600}\n");
        append(&log, &session_header("a"));
        let mut t = LogTailer::new(&log);
        assert!(t.poll().unwrap().clusters.is_empty());
        append(&log, &cluster_for(226, 274, 402));
        let p = t.poll().unwrap();
        assert_eq!(ids(&p.clusters[0]), [Some(226), Some(274), Some(402)]);
    }

    #[test]
    fn invalid_utf8_does_not_break_reading() {
        let dir = TempDir::new("badutf8");
        let log = dir.file("EE.log");
        let mut bytes = b"0.1 Sys [Info]: garbage \xff\xfe\xfd\n".to_vec();
        bytes.extend_from_slice(cluster_for(78, 87, 105).as_bytes());
        fs::write(&log, bytes).unwrap();
        let p = LogTailer::new(&log).poll().unwrap();
        assert_eq!(ids(&p.clusters[0]), [Some(78), Some(87), Some(105)]);
    }

    #[test]
    fn two_clusters_back_to_back() {
        let dir = TempDir::new("two");
        let log = dir.file("EE.log");
        append(&log, &cluster_for(78, 87, 105));
        append(&log, "9.0 Sys [Info]: between\n");
        append(&log, &cluster_for(119, 120, 142));
        let p = LogTailer::new(&log).poll().unwrap();
        assert_eq!(p.clusters.len(), 2);
        assert_eq!(ids(&p.clusters[1]), [Some(119), Some(120), Some(142)]);
    }

    #[test]
    fn missing_file_is_fine_and_picked_up_when_it_appears() {
        let dir = TempDir::new("missing");
        let log = dir.file("EE.log");
        let mut t = LogTailer::new(&log);
        let p = t.poll().unwrap();
        assert!(!p.reset && p.clusters.is_empty(), "nothing to forget yet");
        append(&log, &session_header("new"));
        append(&log, &cluster_for(402, 402, 402));
        let p = t.poll().unwrap();
        assert_eq!(p.clusters.len(), 1);
    }

    #[test]
    fn truncated_log_is_followed_from_the_start() {
        let dir = TempDir::new("trunc");
        let log = dir.file("EE.log");
        append(&log, &session_header("old session with a lot of text in it"));
        append(&log, &cluster_for(78, 87, 105));
        append(&log, "1.0 Sys [Info]: gap\n");
        append(&log, &cluster_for(78, 87, 105));
        let mut t = LogTailer::new(&log);
        assert_eq!(t.poll().unwrap().clusters.len(), 2);

        // the game relaunches and rewrites a much shorter log
        fs::write(&log, session_header("n")).unwrap();
        let p = t.poll().unwrap();
        assert!(p.reset && p.clusters.is_empty());
        append(&log, &cluster_for(493, 164, 119));
        let p = t.poll().unwrap();
        assert_eq!(p.clusters.len(), 1);
        assert_eq!(ids(&p.clusters[0]), [Some(493), Some(164), Some(119)]);
    }

    #[test]
    fn replaced_by_a_longer_log_is_detected_by_its_header() {
        let dir = TempDir::new("replace");
        let log = dir.file("EE.log");
        append(&log, &session_header("OLD"));
        append(&log, &cluster_for(78, 78, 78));
        let mut t = LogTailer::new(&log);
        assert_eq!(t.poll().unwrap().clusters.len(), 1);

        // new session already longer than the old position when we look again
        let mut fresh = session_header("NEW");
        for _ in 0..5 {
            fresh.push_str(&cluster_for(402, 120, 226));
            fresh.push_str("1.0 Sys [Info]: gap\n");
        }
        fs::write(&log, fresh).unwrap();
        let p = t.poll().unwrap();
        assert!(p.reset);
        assert_eq!(p.clusters.len(), 5, "all clusters of the new file, none from the old one");
        assert_eq!(ids(&p.clusters[0]), [Some(402), Some(120), Some(226)]);
    }

    #[test]
    fn existing_history_is_returned_on_first_poll() {
        let dir = TempDir::new("history");
        let log = dir.file("EE.log");
        for _ in 0..3 {
            append(&log, &cluster_for(87, 105, 119));
            append(&log, "1.0 Sys [Info]: gap\n");
        }
        let p = LogTailer::new(&log).poll().unwrap();
        assert_eq!(p.clusters.len(), 3);
    }
}
