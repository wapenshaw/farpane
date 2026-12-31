//! Draws the picture as GPUI images. It takes several times the processor time
//! of a [`crate::layer::Layer`], but works wherever GPUI does.

use std::sync::Arc;

use farpane_protocol::frame::Rect;
use gpui::{Bounds, Corners, Pixels, Point, RenderImage, Window, point, px};

use crate::video::drawn_size;
use crate::view::View;

/// Tiles of more than 512 pixels get a texture each, so that GPUI does not blend
/// neighbors into their edges.
const TILE: usize = 1024;

/// A picture cut into images. A clone shares them.
#[derive(Clone, Default)]
pub struct Tiles {
    picture: (u16, u16),
    /// A pixel of an image stands for two by two of the picture.
    halved: bool,
    /// Row by row.
    tiles: Vec<Tile>,
}

/// In pixels of its image.
#[derive(Clone)]
struct Tile {
    corner: (usize, usize),
    size: (usize, usize),
    image: Arc<RenderImage>,
}

/// An image of these BGRA pixels, for GPUI to draw at any size.
pub fn image(size: (u16, u16), bgra: Vec<u8>) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(size.0.into(), size.1.into(), bgra);
    let buffer = buffer.expect("there are four bytes for each pixel");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

impl Tiles {
    pub fn picture(&self) -> (u32, u32) {
        (self.picture.0.into(), self.picture.1.into())
    }

    /// Makes new images where a picture changed, given as BGRA pixels without
    /// gaps between rows. A picture of a new size is all new. If they are `halved`, they
    /// and the `rects` are what [`crate::video::Video::draw`] makes of it at half its size.
    pub fn update(&mut self, picture: (u16, u16), halved: bool, bgra: &[u8], rects: &[Rect]) {
        let (width, height) = drawn_size(picture, halved);
        let (width, height) = (usize::from(width), usize::from(height));
        assert_eq!(bgra.len(), width * height * 4);
        let cut = |corner: (usize, usize)| {
            let size = (TILE.min(width - corner.0), TILE.min(height - corner.1));
            let mut pixels = Vec::with_capacity(size.0 * size.1 * 4);
            for row in corner.1..corner.1 + size.1 {
                let from = (row * width + corner.0) * 4;
                pixels.extend_from_slice(&bgra[from..from + size.0 * 4]);
            }
            Tile {
                corner,
                size,
                // A tile is much smaller than that.
                image: image((size.0 as u16, size.1 as u16), pixels),
            }
        };
        if (self.picture, self.halved) != (picture, halved) {
            (self.picture, self.halved) = (picture, halved);
            self.tiles = (0..height)
                .step_by(TILE)
                .flat_map(|top| (0..width).step_by(TILE).map(move |left| (left, top)))
                .map(cut)
                .collect();
            return;
        }
        for tile in &mut self.tiles {
            let touches = |start: u16, length: u16, corner: usize, size: usize| {
                usize::from(start) < corner + size
                    && corner < usize::from(start) + usize::from(length)
            };
            let changed = rects.iter().any(|rect| {
                touches(rect.x, rect.width, tile.corner.0, tile.size.0)
                    && touches(rect.y, rect.height, tile.corner.1, tile.size.1)
            });
            if changed {
                *tile = cut(tile.corner);
            }
        }
    }

    /// Shows `new` from now on, and frees the images it no longer uses.
    pub fn replace(&mut self, new: Self, window: &mut Window) {
        let old = std::mem::replace(self, new);
        for (i, tile) in old.tiles.into_iter().enumerate() {
            let kept = self.tiles.get(i);
            if kept.is_none_or(|kept| !Arc::ptr_eq(&kept.image, &tile.image)) {
                // GPUI has nothing to free for one it never drew.
                let _ = window.drop_image(tile.image);
            }
        }
    }

    /// Only while GPUI paints.
    pub fn paint(&self, view: &View, window: &mut Window) -> gpui::Result<()> {
        let scale_factor = window.scale_factor();
        let step = if self.halved { 2 } else { 1 };
        let place = |(x, y): (usize, usize)| -> Point<Pixels> {
            // The last of an odd number of pixels stands for one row or column only.
            let along = |at: usize, length: u16, origin: f32| {
                let at = (at * step).min(length.into());
                px((origin + at as f32 * view.scale) / scale_factor)
            };
            point(
                along(x, self.picture.0, view.origin.0),
                along(y, self.picture.1, view.origin.1),
            )
        };
        for Tile {
            corner,
            size,
            image,
        } in &self.tiles
        {
            let end = (corner.0 + size.0, corner.1 + size.1);
            let bounds = Bounds::from_corners(place(*corner), place(end));
            window.paint_image(
                bounds,
                bounds,
                Corners::default(),
                Arc::clone(image),
                0,
                false,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_touched_tiles_are_made_again() {
        let picture = (2500, 1100);
        let bgra = vec![7; 2500 * 1100 * 4];
        let mut tiles = Tiles::default();
        tiles.update(picture, false, &bgra, &[]);
        assert_eq!(tiles.tiles.len(), 6);
        assert_eq!(tiles.tiles[5].size, (452, 76));

        let before = tiles.clone();
        // Ends exactly at the second column and the second row.
        let rect = Rect {
            x: 1000,
            y: 1000,
            width: 24,
            height: 24,
        };
        let across = Rect {
            x: 2047,
            y: 1024,
            width: 2,
            height: 1,
        };
        tiles.update(picture, false, &bgra, &[rect, across]);
        let made: Vec<usize> = (0..6)
            .filter(|&i| !Arc::ptr_eq(&tiles.tiles[i].image, &before.tiles[i].image))
            .collect();
        assert_eq!(made, [0, 4, 5]);
    }

    #[test]
    fn a_picture_at_half_its_size_keeps_its_own_and_has_a_quarter_of_the_pixels() {
        let picture = (3841, 2160);
        let bgra = vec![7; 1921 * 1080 * 4];
        let mut tiles = Tiles::default();
        tiles.update(picture, true, &bgra, &[]);
        assert_eq!(tiles.picture(), (3841, 2160));
        let sizes = tiles.tiles.iter().map(|tile| tile.size);
        let sizes: Vec<_> = sizes.collect();
        assert_eq!(sizes, [(1024, 1024), (897, 1024), (1024, 56), (897, 56)]);
        // The other size makes all of them anew.
        tiles.update(picture, false, &vec![7; 3841 * 2160 * 4], &[]);
        assert_eq!(tiles.tiles.len(), 12);
    }
}
