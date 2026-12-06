//! Turns log lines into cascade reads.
//!
//! A cascade shows up in EE.log as a run of at least `MIN_CLUSTER_LEN` consecutive lines
//! containing `HighLevelGraph setup `. The three tile ids are on lines 1, 5 and 7 of that run
//! (same positions the original Python script used).
//!
//! The tracker is fed one complete line at a time and remembers the run across reads, so a
//! cluster that the game writes in several flushes is still seen as one cluster.

use crate::tiles::{self, Tile};

pub const TARGET: &str = "HighLevelGraph setup ";
pub const MIN_CLUSTER_LEN: usize = 10;
pub const TILE_LINE_INDEXES: [usize; 3] = [1, 5, 7];

/// Reads the id out of a setup line: the number right after `HighLevelGraph setup `.
/// Falls back to the whitespace-separated word at index 5 (what the Python script used).
pub fn extract_id(line: &str) -> Option<u32> {
    let after = line.find(TARGET).map(|p| &line[p + TARGET.len()..]);
    after
        .and_then(|a| a.split_whitespace().next())
        .and_then(leading_number)
        .or_else(|| line.split_whitespace().nth(5).and_then(leading_number))
}

fn leading_number(token: &str) -> Option<u32> {
    let digits = token.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    token[..digits].parse().ok()
}

#[derive(Clone, Debug)]
pub struct Cluster {
    /// Ids of the first `MIN_CLUSTER_LEN` lines of the run (None where a line had no number).
    pub ids: Vec<Option<u32>>,
    /// The raw text of those lines, kept so an unrecognised read can be inspected.
    pub raw: Vec<String>,
}

impl Cluster {
    pub fn tile_ids(&self) -> [Option<u32>; 3] {
        TILE_LINE_INDEXES.map(|i| self.ids.get(i).copied().flatten())
    }

    /// The three tiles, or None if any id is missing or not in the table.
    pub fn resolve(&self) -> Option<[Tile; 3]> {
        let [a, b, c] = self.tile_ids();
        Some([tiles::tile(a?)?, tiles::tile(b?)?, tiles::tile(c?)?])
    }
}

#[derive(Default)]
pub struct ClusterTracker {
    run_len: usize,
    ids: Vec<Option<u32>>,
    raw: Vec<String>,
}

impl ClusterTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one complete line (no trailing newline). Returns a cluster the moment the run of
    /// setup lines reaches `MIN_CLUSTER_LEN`; further lines of the same run return None.
    pub fn feed_line(&mut self, line: &str) -> Option<Cluster> {
        if !line.contains(TARGET) {
            self.run_len = 0;
            self.ids.clear();
            self.raw.clear();
            return None;
        }
        if self.run_len < MIN_CLUSTER_LEN {
            self.ids.push(extract_id(line));
            self.raw.push(line.to_owned());
        }
        self.run_len += 1;
        (self.run_len == MIN_CLUSTER_LEN).then(|| Cluster {
            ids: self.ids.clone(),
            raw: self.raw.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{cluster_for, line};

    #[test]
    fn extracts_id_after_setup() {
        assert_eq!(extract_id(&line(12.5, 87)), Some(87));
        assert_eq!(extract_id("1.0 Script [Info]: HighLevelGraph setup 493, more"), Some(493));
        assert_eq!(extract_id("1.0 Script [Info]: something else"), None);
        assert_eq!(extract_id("1.0 Script [Info]: HighLevelGraph setup abc"), None);
    }

    #[test]
    fn emits_once_when_run_reaches_ten() {
        let mut t = ClusterTracker::new();
        let text = cluster_for(402, 120, 78);
        let mut out = Vec::new();
        for l in text.lines() {
            out.extend(t.feed_line(l));
        }
        assert_eq!(out.len(), 1);
        let tiles = out[0].resolve().unwrap();
        assert_eq!(tiles.map(|t| t.name), ["Hangar", "Serenity", "Laboratory"]);
        // order is the order in the log, not sorted by value
        assert_eq!(tiles.map(|t| t.value), [5, 4, 3]);
    }

    #[test]
    fn longer_run_still_emits_once() {
        let mut t = ClusterTracker::new();
        let mut text = cluster_for(87, 105, 119);
        text.push_str(&line(99.0, 33));
        text.push_str(&line(99.1, 42));
        let n = text.lines().filter_map(|l| t.feed_line(l)).count();
        assert_eq!(n, 1);
    }

    #[test]
    fn nine_lines_is_not_a_cluster_and_a_break_resets_the_run() {
        let mut t = ClusterTracker::new();
        let text = cluster_for(87, 105, 119);
        let lines: Vec<&str> = text.lines().collect();
        for l in &lines[..9] {
            assert!(t.feed_line(l).is_none());
        }
        assert!(t.feed_line("5.0 Sys [Info]: unrelated line").is_none());
        // the run restarted, so the 10th original line alone is not a cluster
        assert!(t.feed_line(lines[9]).is_none());
        let n = lines.iter().filter_map(|l| t.feed_line(l)).count();
        assert_eq!(n, 1);
    }

    #[test]
    fn unknown_ids_do_not_resolve() {
        let mut t = ClusterTracker::new();
        let text = cluster_for(33, 1, 1); // what the alt-tab bug used to display
        let c = text.lines().filter_map(|l| t.feed_line(l)).next().unwrap();
        assert!(c.resolve().is_none());
        assert_eq!(c.tile_ids(), [Some(33), Some(1), Some(1)]);
    }
}
