//! The Mac's pointer shape, shown as this PC's pointer over the picture.
//!
//! GPUI sets the pointer from a small list of styles, so the shape is put in
//! place from a subclass of the window. It sits in front of GPUI's own window
//! procedure: when GPUI has set a pointer and the mouse is over the picture,
//! the Mac's shape replaces it. Where GPUI hides the pointer, nothing changes.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use farpane_session::Cursor;
use gpui::Window;
use windows::Win32::Foundation::{FALSE, LPARAM, LRESULT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, RGBQUAD,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetCursor, HCURSOR, HICON, HTCLIENT, ICONINFO, IDC_ARROW,
    LoadCursorW, SetCursor, WM_SETCURSOR, WM_USER,
};

use crate::subclass::{Subclass, Watch};

/// GPUI's own message for a new pointer style. It is `WM_USER + 1` in the
/// GPUI platform crate, which keeps it private.
const WM_GPUI_CURSOR_STYLE_CHANGED: u32 = WM_USER + 1;
/// Windows shows a pointer of up to this size.
const MOST_SIDE: u32 = 256;

/// What the subclass needs. It is read on the UI thread only.
struct Shared {
    /// Whether the mouse is over the picture.
    over: AtomicBool,
    /// The pointer to show, or 0 for GPUI's.
    shape: AtomicIsize,
}

/// A pointer made for one size and hotspot, which is freed when replaced.
struct Made {
    handle: HCURSOR,
    size: (u32, u32),
    hotspot: (u32, u32),
}

#[derive(Default)]
pub(super) struct State {
    watch: Option<Subclass<Shared>>,
    shape: Option<Cursor>,
    made: Option<Made>,
}

impl State {
    /// Watch the window's messages. Without a window nothing is shown.
    pub(super) fn install(&mut self, window: &Window) {
        let Some(hwnd) = super::keys::window_hwnd(window) else {
            return;
        };
        let shared = Shared {
            over: AtomicBool::new(false),
            shape: AtomicIsize::new(0),
        };
        self.watch = Subclass::new(hwnd, shared);
    }

    /// The Mac's shape from now on, or `None` for the arrow, at the scale that
    /// [`Self::refresh`] has.
    pub(super) fn set(&mut self, shape: Option<Cursor>, scale: f32) {
        if self.shape == shape {
            return;
        }
        self.shape = shape;
        let old = self.made.take();
        self.refresh(scale);
        if self.made.is_none() {
            self.show(0);
        }
        drop(old);
    }

    /// Whether the mouse is over the picture, which is where the shape shows.
    pub(super) fn over(&self, over: bool) {
        if let Some(watch) = &self.watch {
            watch.watch().over.store(over, Ordering::Relaxed);
        }
    }

    /// Make the pointer for the shape at `scale`, the number of window pixels
    /// that one pixel of the Mac's desktop takes. Nothing is made again when
    /// the size and hotspot stay the same.
    pub(super) fn refresh(&mut self, scale: f32) {
        let Some(shape) = &self.shape else {
            return;
        };
        if self.watch.is_none() {
            return;
        }
        let (size, hotspot) = fit(shape, scale);
        if let Some(made) = &self.made
            && made.size == size
            && made.hotspot == hotspot
        {
            return;
        }
        let made = make(shape, size, hotspot).map(|handle| Made {
            handle,
            size,
            hotspot,
        });
        self.show(made.as_ref().map_or(0, |made| made.handle.0 as isize));
        // The old one is freed only now that it is out of use.
        self.made = made;
    }

    /// Show the pointer with this handle from now on, or the arrow for 0. It
    /// changes at once if the mouse rests on the picture, as the Mac names a
    /// shape only after the mouse got there.
    fn show(&self, handle: isize) {
        let Some(watch) = &self.watch else {
            return;
        };
        let old = watch.watch().shape.swap(handle, Ordering::Relaxed);
        // SAFETY: These only read and set this thread's pointer. The one shown
        // is alive, as it is freed after another one took its place here.
        unsafe {
            // Only in place of its own, so that nothing of GPUI's is touched.
            let shown = GetCursor();
            let is_ours = old != 0 && shown.0 as isize == old;
            let rests = watch.watch().over.load(Ordering::Relaxed) && !shown.0.is_null();
            if is_ours || rests {
                let arrow = || LoadCursorW(None, IDC_ARROW).unwrap_or_default();
                let new = match handle {
                    0 => arrow(),
                    handle => HCURSOR(handle as *mut c_void),
                };
                SetCursor(Some(new));
            }
        }
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        // SAFETY: This owns the pointer, and `State` shows another one by now.
        unsafe {
            let _ = DestroyIcon(HICON(self.handle.0));
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.show(0);
    }
}

impl Watch for Shared {
    const ID: usize = 0xFA12_9A1E;

    /// Acts after GPUI's own procedure, so that it has set its pointer.
    fn message(&self, msg: u32, lparam: LPARAM, pass_on: impl FnOnce() -> LRESULT) -> LRESULT {
        let result = pass_on();
        if matches!(msg, WM_SETCURSOR | WM_GPUI_CURSOR_STYLE_CHANGED) {
            let client = msg != WM_SETCURSOR || (lparam.0 & 0xFFFF) == HTCLIENT as isize;
            let handle = self.shape.load(Ordering::Relaxed);
            if client && handle != 0 && self.over.load(Ordering::Relaxed) {
                // SAFETY: GetCursor and SetCursor only read and set this thread's pointer.
                unsafe {
                    // GPUI hides the pointer by setting none, which must stay so.
                    if !GetCursor().0.is_null() {
                        SetCursor(Some(HCURSOR(handle as *mut c_void)));
                    }
                }
            }
        }
        result
    }
}

/// The size and hotspot of the pointer at `scale` window pixels to a pixel.
fn fit(shape: &Cursor, scale: f32) -> ((u32, u32), (u32, u32)) {
    let at = |length: u16| ((f32::from(length) * scale).round() as u32).clamp(1, MOST_SIDE);
    let size = (at(shape.size.0), at(shape.size.1));
    let hotspot = (
        ((f32::from(shape.hotspot.0) * scale).round().max(0.0) as u32).min(size.0 - 1),
        ((f32::from(shape.hotspot.1) * scale).round().max(0.0) as u32).min(size.1 - 1),
    );
    (size, hotspot)
}

/// The pixels of the shape at `size`, as blue, green, red and alpha. Each is the
/// mean of the pixels that it covers, as a Mac's pointer mostly gets smaller.
fn resample(shape: &Cursor, size: (u32, u32)) -> Vec<u8> {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let (from_width, from_height) = (shape.size.0 as usize, shape.size.1 as usize);
    // The pixels that one covers, at least one.
    let covered = |at: usize, of: usize, from: usize| {
        let start = at * from / of;
        start..((at + 1) * from / of).max(start + 1)
    };
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (mut sums, mut count) = ([0u32; 4], 0);
            for from_y in covered(y, height, from_height) {
                for from_x in covered(x, width, from_width) {
                    let from = (from_y * from_width + from_x) * 4;
                    let pixel = &shape.bgra[from..from + 4];
                    let alpha = u32::from(pixel[3]);
                    // What cannot be seen does not color what can.
                    for (sum, color) in sums.iter_mut().zip(&pixel[..3]) {
                        *sum += u32::from(*color) * alpha;
                    }
                    sums[3] += alpha;
                    count += 1;
                }
            }
            let alpha = sums[3].max(1);
            pixels.extend(sums[..3].iter().map(|sum| (sum / alpha) as u8));
            pixels.push((sums[3] / count) as u8);
        }
    }
    pixels
}

/// Make a pointer of `size` pixels, with its tip at `hotspot`, from the Mac's
/// shape. None for a shape that nobody could see, which Windows would show as a
/// black box.
fn make(shape: &Cursor, size: (u32, u32), hotspot: (u32, u32)) -> Option<HCURSOR> {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let pixels = resample(shape, size);
    if pixels.iter().skip(3).step_by(4).all(|alpha| *alpha == 0) {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            // Negative: the rows go from the top.
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [RGBQUAD::default()],
    };
    let mut bits: *mut c_void = null_mut();
    // SAFETY: `info` is a 32-bit top-down header, and Windows gives back the
    // address of the pixels in `bits`, which lives as long as `color`.
    let color =
        unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
    if bits.is_null() {
        // SAFETY: `color` was made above and is not used again.
        unsafe {
            let _ = DeleteObject(color.into());
        }
        return None;
    }
    // SAFETY: `bits` holds width × height × 4 bytes, as the header asked for.
    let target = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), width * height * 4) };
    target.copy_from_slice(&pixels);
    // Every bit of the mask is 0: the alpha of the colors decides.
    let mask_row = width.div_ceil(16) * 2;
    let mask_bits = vec![0u8; mask_row * height];
    // SAFETY: `mask_bits` has the rows a monochrome bitmap of this size needs.
    let mask = unsafe {
        CreateBitmap(
            width as i32,
            height as i32,
            1,
            1,
            Some(mask_bits.as_ptr().cast()),
        )
    };
    let info = ICONINFO {
        fIcon: FALSE,
        xHotspot: hotspot.0,
        yHotspot: hotspot.1,
        hbmMask: mask,
        hbmColor: color,
    };
    // SAFETY: `info` holds two bitmaps made above. Windows copies them, so
    // both are freed right after.
    let icon = unsafe { CreateIconIndirect(&info) };
    // SAFETY: the bitmaps are not used after this.
    unsafe {
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
    }
    let icon = icon.ok()?;
    Some(HCURSOR(icon.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape() -> Cursor {
        // Two pixels across, one down: red and green, with their alpha.
        Cursor {
            hotspot: (1, 0),
            size: (2, 1),
            bgra: vec![0, 0, 255, 255, 0, 255, 0, 128],
        }
    }

    #[test]
    fn the_shape_is_fitted_to_the_picture_with_its_hotspot() {
        assert_eq!(fit(&shape(), 1.0), ((2, 1), (1, 0)));
        assert_eq!(fit(&shape(), 2.0), ((4, 2), (2, 0)));
        // A hotspot is never past the last pixel, and a size never zero.
        assert_eq!(fit(&shape(), 0.01), ((1, 1), (0, 0)));
        assert_eq!(fit(&shape(), 1000.0).0, (MOST_SIDE, MOST_SIDE));
    }

    #[test]
    fn each_pixel_is_the_mean_of_what_it_covers() {
        let red = [0, 0, 255, 255];
        let green = [0, 255, 0, 128];
        assert_eq!(resample(&shape(), (2, 1)), [red, green].concat());
        assert_eq!(resample(&shape(), (4, 2)), {
            let row = [red, red, green, green].concat();
            [row.clone(), row].concat()
        });
        // Red with all of its alpha, and green with half.
        assert_eq!(resample(&shape(), (1, 1)), [0, 85, 169, 191]);
    }

    #[test]
    fn a_pointer_is_made_and_freed() {
        let made = make(&shape(), (2, 1), (1, 0)).expect("a pointer");
        // SAFETY: the pointer was made above and is freed once, here.
        unsafe {
            let _ = DestroyIcon(HICON(made.0));
        }
    }
}
