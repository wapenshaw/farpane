//! Where each tile sits on the stage. Pure maths, no GPUI types, so it is easy to test.
//! All values are fractions of the stage width. Tiles share one baseline (bottom edge).

use crate::macs::LARGEST;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    /// Pixel size of the screen this tile stands for.
    pub width: u32,
    pub height: u32,
    pub is_virtual: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub x: f32,
    pub w: f32,
    pub h: f32,
    /// How wide the part of the stage is that no other tile has. A monitor stands in the
    /// middle of it, and the virtual screen at its left end.
    pub space: f32,
}

/// Between two tiles.
pub const GAP: f32 = 0.04;
const MAX_SIDE: f32 = 0.20;
/// What the widest virtual screen takes, if it is the large one.
const VIRTUAL_LEAD: f32 = 0.54;
/// Tallest a tile may be, so a portrait monitor cannot leave the stage.
pub const MAX_HEIGHT: f32 = 0.34;

/// How wide the largest virtual screen is, on a stage where a tile may be this tall.
pub fn largest_virtual(most: f32) -> f32 {
    VIRTUAL_LEAD * (most / MAX_HEIGHT).min(1.0)
}

/// `tiles` runs left to right; `lead` is the tile shown large, and `most` how tall one may
/// be, which is `MAX_HEIGHT` or less.
pub fn stage_layout(tiles: &[Tile], lead: usize, most: f32) -> Vec<Slot> {
    if tiles.is_empty() {
        return Vec::new();
    }
    let lead = lead.min(tiles.len() - 1);
    let others = (tiles.len() - 1) as f32;
    let lead_space = if tiles[lead].is_virtual {
        VIRTUAL_LEAD
    } else if tiles.len() > 3 {
        0.46
    } else {
        0.52
    };
    let side = if others > 0.0 {
        ((1.0 - lead_space - GAP * others) / others).clamp(0.0, MAX_SIDE)
    } else {
        0.0
    };
    let mut x = (1.0 - lead_space - (side + GAP) * others) / 2.0;

    tiles
        .iter()
        .enumerate()
        .map(|(i, tile)| {
            let space = if i == lead { lead_space } else { side };
            // The chosen virtual screen is drawn to scale, so it grows as it is dragged.
            let mut w = if i == lead && tile.is_virtual {
                largest_virtual(most) * (tile.width as f32 / f32::from(LARGEST.0)).min(1.0)
            } else {
                space
            };
            let ratio = tile.height.max(1) as f32 / tile.width.max(1) as f32;
            let mut h = w * ratio;
            let mut inset = 0.0;
            if h > most {
                h = most;
                let fitted = h / ratio;
                if !tile.is_virtual {
                    inset = (w - fitted) / 2.0;
                }
                w = fitted;
            }
            let slot = Slot {
                x: x + inset,
                w,
                h,
                space,
            };
            x += space + GAP;
            slot
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(width: u32, height: u32, is_virtual: bool) -> Tile {
        Tile {
            width,
            height,
            is_virtual,
        }
    }

    fn check(slots: &[Slot]) {
        for s in slots {
            assert!(
                s.x >= -0.001 && s.x + s.w <= 1.001 && s.h <= MAX_HEIGHT + 0.001,
                "{s:?}"
            );
        }
        for pair in slots.windows(2) {
            assert!(pair[0].x + pair[0].w < pair[1].x, "tiles overlap: {pair:?}");
        }
    }

    #[test]
    fn fits_for_any_number_of_screens() {
        for n in 1..=6 {
            let mut tiles = vec![tile(3840, 2160, false); n];
            tiles.push(tile(2560, 1440, true));
            for lead in 0..tiles.len() {
                for most in [MAX_HEIGHT, 0.17] {
                    let slots = stage_layout(&tiles, lead, most);
                    check(&slots);
                    assert!(slots.iter().all(|slot| slot.h <= most + 0.001));
                }
            }
        }
    }

    #[test]
    fn matches_the_design_for_two_screens() {
        let tiles = [
            tile(1728, 1117, false),
            tile(3840, 2160, false),
            tile(2560, 1440, true),
        ];
        let s = stage_layout(&tiles, 1, MAX_HEIGHT);
        assert!((s[1].x - 0.24).abs() < 0.001 && (s[1].w - 0.52).abs() < 0.001);
        assert!((s[0].w - 0.20).abs() < 0.001 && (s[2].x - 0.80).abs() < 0.001);
    }

    #[test]
    fn portrait_and_largest_virtual_stay_inside() {
        check(&stage_layout(
            &[tile(1080, 1920, false), tile(3840, 2160, true)],
            0,
            MAX_HEIGHT,
        ));
        check(&stage_layout(
            &[tile(1080, 1920, false), tile(3840, 2160, true)],
            1,
            MAX_HEIGHT,
        ));
        check(&stage_layout(
            &[tile(3840, 2160, false), tile(1280, 2160, true)],
            1,
            MAX_HEIGHT,
        ));
    }

    #[test]
    fn nothing_known_yet() {
        assert!(stage_layout(&[], 0, MAX_HEIGHT).is_empty());
        check(&stage_layout(
            &[tile(16, 9, false), tile(2560, 1440, true)],
            0,
            MAX_HEIGHT,
        ));
    }
}
