//! Where the picture is in the window. Painting and pointer input both use this,
//! so they cannot disagree.

/// All positions are in physical pixels, from the window's top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub picture: (u32, u32),
    /// Where the picture's top left corner is. Negative when panned.
    pub origin: (f32, f32),
    /// Window pixels per picture pixel.
    pub scale: f32,
}

/// A place in physical pixels, as Windows gives it for a point in its own units.
/// Windows' mouse positions are whole pixels that GPUI divides by the scale, so
/// rounding back gives the same pixel.
pub fn to_physical(length: f32, scale_factor: f32) -> i32 {
    (length * scale_factor).round() as i32
}

impl View {
    /// The whole picture, centered, with its shape kept.
    pub fn fit(window: (u32, u32), picture: (u32, u32)) -> Self {
        let ratio = |window: u32, picture: u32| window as f32 / picture as f32;
        let mut scale = ratio(window.0, picture.0).min(ratio(window.1, picture.1));
        // The Mac shrinks its picture to the window, give or take a pixel.
        // Stretching it over that would blur it.
        let spare = |window: u32, picture: u32| i64::from(window) - i64::from(picture);
        if (0..=2).contains(&spare(window.0, picture.0).min(spare(window.1, picture.1))) {
            scale = 1.0;
        }
        let origin = |window: u32, picture: u32| {
            ((window as f32 - picture as f32 * scale) / 2.0)
                .round()
                .max(0.0)
        };
        Self {
            picture,
            origin: (origin(window.0, picture.0), origin(window.1, picture.1)),
            scale,
        }
    }

    /// The picture at `scale` window pixels to each of its pixels. Where the
    /// picture is smaller than the window it is centered. Where it is larger,
    /// `pan` is how far into it the window's top left corner is, in window pixels,
    /// and it stops at the picture's edges.
    pub fn zoomed(window: (u32, u32), picture: (u32, u32), scale: f32, pan: (f32, f32)) -> Self {
        let origin = |window: u32, picture: u32, pan: f32| {
            let room = window as f32 - picture as f32 * scale;
            if room >= 0.0 {
                (room / 2.0).floor()
            } else {
                -pan.clamp(0.0, -room)
            }
        };
        Self {
            picture,
            origin: (
                origin(window.0, picture.0, pan.0),
                origin(window.1, picture.1, pan.1),
            ),
            scale,
        }
    }

    /// One window pixel for each picture pixel, starting at `pan` in the picture
    /// where the window is too small for all of it.
    pub fn actual(window: (u32, u32), picture: (u32, u32), pan: (u32, u32)) -> Self {
        Self::zoomed(window, picture, 1.0, (pan.0 as f32, pan.1 as f32))
    }

    /// The picture's pixel nearest to a place that may be beside the picture, or
    /// even outside the window.
    pub fn nearest_pixel(&self, (x, y): (i32, i32)) -> (u32, u32) {
        let along = |at: i32, origin: f32, length: u32| {
            let position = ((at as f32 + 0.5 - origin) / self.scale).floor();
            position.clamp(0.0, length.saturating_sub(1) as f32) as u32
        };
        (
            along(x, self.origin.0, self.picture.0),
            along(y, self.origin.1, self.picture.1),
        )
    }

    /// The picture's pixel at this window pixel, or `None` beside the picture.
    pub fn picture_pixel(&self, (x, y): (u32, u32)) -> Option<(u32, u32)> {
        let along = |at: u32, origin: f32, length: u32| {
            let position = ((at as f32 + 0.5 - origin) / self.scale).floor();
            (position >= 0.0 && position < length as f32).then_some(position as u32)
        };
        Some((
            along(x, self.origin.0, self.picture.0)?,
            along(y, self.origin.1, self.picture.1)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_reaches_every_corner_and_ignores_the_bars() {
        let view = View::fit((1600, 1000), (6016, 3384));
        // 900 rows of picture, so 50 rows of bar above and below.
        assert_eq!(view.origin, (0.0, 50.0));
        assert_eq!(view.picture_pixel((0, 49)), None);
        assert_eq!(view.picture_pixel((0, 950)), None);
        let (x, y) = view.picture_pixel((0, 50)).unwrap();
        assert!(x < 4 && y < 4, "{x} {y}");
        let (x, y) = view.picture_pixel((1599, 949)).unwrap();
        assert!(x > 6011 && y > 3379, "{x} {y}");
        assert_eq!(view.nearest_pixel((-20, 0)), (0, 0));
        assert_eq!(view.nearest_pixel((5000, 5000)), (6015, 3383));
        assert_eq!(view.nearest_pixel((0, 50)), (1, 1));
    }

    #[test]
    fn a_picture_a_pixel_short_of_the_window_is_not_stretched() {
        assert_eq!(View::fit((1600, 1000), (1598, 899)).scale, 1.0);
        assert!(View::fit((1600, 1000), (1597, 898)).scale > 1.0);
        assert!(View::fit((1600, 1000), (1601, 900)).scale < 1.0);
    }

    #[test]
    fn actual_size_pans_no_further_than_the_edge() {
        let view = View::actual((1600, 900), (3840, 2160), (100, 5000));
        assert_eq!(view.picture_pixel((0, 0)), Some((100, 1260)));
        assert_eq!(view.picture_pixel((1599, 899)), Some((1699, 2159)));
        let small = View::actual((1601, 900), (800, 600), (100, 100));
        assert_eq!(small.picture_pixel((399, 150)), None);
        assert_eq!(small.picture_pixel((400, 150)), Some((0, 0)));
    }

    /// At each Windows scale, a pixel of the window is a pixel of the picture
    /// where the layer and the tiles draw it and where a click lands. Checked for
    /// the pixels at the corners of the window and the picture's edges.
    #[test]
    fn clicks_land_on_the_picture_at_every_windows_scale() {
        for scale_factor in [1.0_f32, 1.25, 1.5, 2.0] {
            // A window of 1000 x 700 points, with the Mac's desktop larger.
            let window = (
                (1000.0 * scale_factor).round() as u32,
                (700.0 * scale_factor).round() as u32,
            );
            for pan in [(0.0, 0.0), (100.0, 300.0), (9000.0, 9000.0)] {
                let view = View::zoomed(window, (3840, 2160), 1.0, pan);
                // Pan is in whole pixels here, so the origin is too.
                assert_eq!(view.origin.0.fract(), 0.0);
                assert_eq!(view.origin.1.fract(), 0.0);
                for x in [0, 1, window.0 / 2, window.0 - 1] {
                    for y in [0, 1, window.1 / 2, window.1 - 1] {
                        // GPUI reports a pixel as its own point, and it comes back to the pixel.
                        let point = (x as f32 / scale_factor, y as f32 / scale_factor);
                        let back = (
                            to_physical(point.0, scale_factor) as u32,
                            to_physical(point.1, scale_factor) as u32,
                        );
                        assert_eq!(back, (x, y), "scale {scale_factor}");
                        // Painted at window pixel x, a picture pixel starts at x - origin.
                        let expected = (
                            (x as f32 + 0.5 - view.origin.0) as u32,
                            (y as f32 + 0.5 - view.origin.1) as u32,
                        );
                        assert_eq!(
                            view.picture_pixel((x, y)),
                            Some(expected),
                            "scale {scale_factor} pan {pan:?} at {x},{y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn zoomed_pictures_keep_their_scale_and_pan_within_their_edges() {
        // 150% of a 1000 x 800 picture in a 900 x 700 window.
        let view = View::zoomed((900, 700), (1000, 800), 1.5, (10000.0, 10000.0));
        assert_eq!(view.origin, (-600.0, -500.0));
        assert_eq!(view.picture_pixel((899, 699)), Some((999, 799)));
        // Panned 200 window pixels to the right and 50 down.
        let view = View::zoomed((900, 700), (1000, 800), 1.5, (200.0, 50.0));
        assert_eq!(view.origin, (-200.0, -50.0));
        assert_eq!(view.picture_pixel((0, 0)), Some((133, 33)));
    }
}
