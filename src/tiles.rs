//! The cascade tile table and the exo-value rating.
//!
//! To add a tile, add one line to `TILES`: (id as it appears in EE.log, name, exo value).

pub const TILES: &[(u32, &str, u32)] = &[
    (78, "Laboratory", 3),
    (87, "Hall of legends", 3),
    (105, "Brig", 3),
    (119, "Agri-zone", 3),
    (120, "Serenity", 4),
    (142, "Habitat", 3),
    (144, "Lunaro", 3),
    (162, "Angel roost", 4),
    (164, "Amphitheatre", 3),
    (226, "Albrecht park", 4),
    (274, "Cargo bay", 3),
    (402, "Hangar", 5),
    (493, "Schoolyard", 4),
];

/// Total exo value at or above this is "good" (green).
pub const GOOD_MIN: u32 = 13;
/// Total exo value at or above this (and below `GOOD_MIN`) is "medium" (yellow).
pub const MEDIUM_MIN: u32 = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub id: u32,
    pub name: &'static str,
    pub value: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rating {
    Good,
    Medium,
    Bad,
}

pub fn tile(id: u32) -> Option<Tile> {
    TILES
        .iter()
        .find(|(tid, _, _)| *tid == id)
        .map(|&(id, name, value)| Tile { id, name, value })
}

pub fn total(tiles: &[Tile; 3]) -> u32 {
    tiles.iter().map(|t| t.value).sum()
}

pub fn rate(total: u32) -> Rating {
    if total >= GOOD_MIN {
        Rating::Good
    } else if total >= MEDIUM_MIN {
        Rating::Medium
    } else {
        Rating::Bad
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_names_are_unique() {
        for (i, a) in TILES.iter().enumerate() {
            for b in &TILES[i + 1..] {
                assert_ne!(a.0, b.0, "duplicate id {}", a.0);
                assert_ne!(a.1, b.1, "duplicate name {}", a.1);
            }
        }
    }

    #[test]
    fn lookup_known_and_unknown() {
        assert_eq!(tile(78), Some(Tile { id: 78, name: "Laboratory", value: 3 }));
        assert_eq!(tile(120).unwrap().value, 4, "Serenity is worth 4");
        assert_eq!(tile(33), None);
    }

    #[test]
    fn rating_thresholds() {
        assert_eq!(rate(15), Rating::Good);
        assert_eq!(rate(13), Rating::Good);
        assert_eq!(rate(12), Rating::Medium);
        assert_eq!(rate(11), Rating::Medium);
        assert_eq!(rate(10), Rating::Bad);
        assert_eq!(rate(0), Rating::Bad);
    }

    #[test]
    fn totals_add_up() {
        let t = [tile(402).unwrap(), tile(120).unwrap(), tile(78).unwrap()];
        assert_eq!(total(&t), 5 + 4 + 3);
    }
}
