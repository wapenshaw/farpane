//! Session messages after sign-in: setup, updates, input and display layout.

use crate::record::InputCipher;
use crate::wire::Fields;
use crate::{Error, Result};

pub const VERSION: &[u8; 12] = b"RFB 003.889\n";
/// Shared session (`0x01`) with Apple's extended ServerInit (`0x80`). Without
/// [`OFFER_CHOICE`] the Mac offers no choice when someone else is using it.
pub const CLIENT_INIT: u8 = 0x81;
pub const OFFER_CHOICE: u8 = 0x40;

pub const ENCODING_RAW: i32 = 0;
pub const ENCODING_ZLIB: i32 = 6;
/// Decoded by [`crate::adaptive`].
pub const ENCODING_ADAPTIVE: i32 = 0x3f3;
pub const ENCODING_DESKTOP_SIZE: i32 = -223;
pub const ENCODING_LAST_RECT: i32 = -224;
pub const ENCODING_CURSOR_POSITION: i32 = 0x44c;
pub const ENCODING_DISPLAY_INFO: i32 = 0x44d;
pub const ENCODING_REKEY: i32 = 0x44f;
pub const ENCODING_CURSOR_IMAGE: i32 = 0x450;
pub const ENCODING_DISPLAY_LAYOUT: i32 = 0x451;
pub const ENCODING_VENDOR_KEYSYMS: i32 = 0x453;
pub const ENCODING_KEYBOARD_SOURCE: i32 = 0x455;
/// Carries [`crate::media::Reply`]. Listed first, it stops pixels over TCP.
pub const ENCODING_MEDIA: i32 = 1010;

/// Everything listed is decoded or stepped over. The Mac sends its picture in
/// the first codec it knows, which here is zlib.
const ENCODINGS: [i32; 11] = [
    ENCODING_RAW,
    ENCODING_CURSOR_POSITION,
    ENCODING_DISPLAY_INFO,
    ENCODING_REKEY,
    ENCODING_CURSOR_IMAGE,
    ENCODING_DISPLAY_LAYOUT,
    ENCODING_VENDOR_KEYSYMS,
    ENCODING_KEYBOARD_SOURCE,
    ENCODING_DESKTOP_SIZE,
    ENCODING_LAST_RECT,
    ENCODING_ZLIB,
];

pub const SET_ENCRYPTION: u8 = 0x12;
pub const PROTECTED_INPUT: u8 = 0x10;
/// Scrolling and touchpad gestures.
pub const GESTURE: u8 = 0x17;

/// Apple's 22 bytes of session facts in front of the desktop name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Desktop {
    pub name: String,
    flags: u32,
    accepts: [u8; 16],
}

impl Desktop {
    pub fn parse(field: &[u8]) -> Result<Self> {
        let mut fields = Fields::new(field);
        let (Ok(0), Ok(flags), Ok(accepts)) = (fields.u16(), fields.u32(), fields.array()) else {
            return Err(Error::NotScreenSharing(
                "its session details lack Apple's extension".into(),
            ));
        };
        Ok(Self {
            name: String::from_utf8_lossy(fields.rest()).into_owned(),
            flags,
            accepts,
        })
    }

    pub fn accepts(&self, message: u8) -> bool {
        self.accepts
            .get(usize::from(message / 8))
            .is_some_and(|byte| byte >> (7 - message % 8) & 1 == 1)
    }

    pub fn observe_only(&self) -> bool {
        self.flags & 0x01 != 0
    }

    pub fn session_choice_follows(&self) -> bool {
        self.flags & 0x04 != 0
    }

    pub fn capture_blocked(&self) -> bool {
        self.flags & 0x08 != 0
    }
}

const NAME_LEN: usize = 64;

/// What the Mac offers when someone other than the signed-in account is using
/// it. It follows the desktop's details, in clear, after a `u16` length.
///
/// Layout from the Marionette and OpenScreens notes, both observed on macOS 27.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOffer {
    pub console_user: String,
    actions: u32,
}

impl SessionOffer {
    pub fn parse(body: &[u8]) -> Result<Self> {
        let mut fields = Fields::new(body);
        let version = fields.u16()?;
        if version != 1 {
            return Err(Error::malformed(format!("session offer version {version}")));
        }
        let actions = fields.u32()?;
        fields.u32()?;
        let name = fields.take(NAME_LEN)?;
        fields.finish()?;
        let name = name.split(|&byte| byte == 0).next().unwrap_or_default();
        Ok(Self {
            console_user: String::from_utf8_lossy(name).into_owned(),
            actions,
        })
    }

    pub fn can_ask(&self) -> bool {
        self.actions & 1 != 0
    }

    pub fn can_share_unasked(&self) -> bool {
        self.actions & 2 != 0
    }

    pub fn can_log_in_separately(&self) -> bool {
        self.actions & 4 != 0
    }
}

/// Have the Mac ask whoever is using it. They see `viewer` as who is asking.
pub fn ask_to_share(viewer: &str) -> [u8; 74] {
    let mut out = [0; 74];
    out[1] = 72; // bytes that follow
    out[3] = 1; // version
    // Bytes 4 to 7 stay zero, and so does the action at 8: ask.
    // Whole letters only, and at least one zero to end the name.
    let mut end = 10;
    for letter in viewer.chars() {
        let next = end + letter.len_utf8();
        if next >= out.len() {
            break;
        }
        letter.encode_utf8(&mut out[end..next]);
        end = next;
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Accepted,
    /// The Mac waits for another request on the same connection.
    Declined,
}

impl Answer {
    /// Only a clear yes counts as one.
    pub fn parse(body: &[u8]) -> Result<Self> {
        let mut fields = Fields::new(body);
        match (fields.u16()?, fields.u8()?) {
            (1, 0) => Ok(Self::Accepted),
            (1, 1) => Ok(Self::Declined),
            (version, status) => Err(Error::malformed(format!(
                "answer {status}, version {version}, to a request to share"
            ))),
        }
    }
}

/// Everything sent in clear before encryption: who this viewer is, a request
/// for control, then `SetEncryption` for both directions. The Mac matches these
/// bytes, so they follow the observed messages exactly.
pub fn start_encryption() -> Vec<u8> {
    let mut viewer = [0u8; 66];
    viewer[0] = 0x21;
    viewer[3] = 62; // bytes that follow
    viewer[5] = 1; // generic viewer
    viewer[9] = 2; // Screen Sharing
    viewer[13] = 6; // viewer version 6.1.0
    viewer[17] = 1;
    viewer[25] = 26; // macOS 26.6.2, where this message was measured
    viewer[29] = 6;
    viewer[33] = 2;
    // Which Mac messages the viewer understands.
    viewer[34] = 0xb0;
    viewer[36] = 0x0c;
    viewer[37] = 0x03;
    viewer[38] = 0x90;
    viewer[44] = 0x40;

    let mut out = viewer.to_vec();
    out.extend_from_slice(&[0x0a, 0, 0, 1]); // SetMode: control
    out.extend_from_slice(&[SET_ENCRYPTION, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1]);
    out.extend_from_slice(&[SET_ENCRYPTION, 0, 0, 2, 0, 1, 0, 0]);
    out
}

/// 32-bit pixels as blue, green, red and an unused byte.
pub fn set_pixel_format() -> [u8; 20] {
    [
        0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
    ]
}

pub fn set_encodings() -> Vec<u8> {
    encodings(&ENCODINGS)
}

/// For Standard. The Mac then sends coarse tiles first and refines them after.
pub fn set_adaptive_encodings() -> Vec<u8> {
    encodings(&[&[ENCODING_ADAPTIVE][..], &ENCODINGS].concat())
}

/// For High Performance. The Mac answers with the ports its media comes from.
pub fn set_media_encodings() -> Vec<u8> {
    encodings(&[&[ENCODING_MEDIA][..], &ENCODINGS].concat())
}

fn encodings(list: &[i32]) -> Vec<u8> {
    let mut out = vec![2, 0];
    out.extend_from_slice(&(list.len() as u16).to_be_bytes());
    for encoding in list {
        out.extend_from_slice(&encoding.to_be_bytes());
    }
    out
}

/// A virtual display for High Performance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualDisplay {
    /// At most [`Self::MOST`] each way.
    pub pixels: (u16, u16),
    /// The size its windows and text go by. The Mac makes only displays with
    /// one or two pixels to a point.
    pub points: (u16, u16),
}

impl VirtualDisplay {
    /// The display Apple's viewer opens with.
    pub const OPENING: Self = Self {
        pixels: (3840, 2160),
        points: (1920, 1080),
    };
    /// What every request says the display may grow to, each way. The Mac refuses
    /// a larger one. OpenScreens found that the pixels to a point can change if
    /// this does, so it is always the same.
    pub const MOST: u16 = 8192;
}

/// Move the Mac's desktop to one virtual display with this many refreshes a
/// second. Its real screens go blank until the session ends.
///
/// Ask for [`VirtualDisplay::OPENING`] first and for another size once the Mac
/// has agreed to send video, as Apple's viewer does. The Mac then stops, sends a
/// layout and says where the video will come from again. The other sizes are
/// those of Apple's viewer.
pub fn set_virtual_display(display: VirtualDisplay, refresh: u8) -> Vec<u8> {
    const NAME: &[u8] = b"Screen Sharing Virtual Display";
    // Width and height in pixels, then in points. The first is used.
    let (pixels, points) = (display.pixels, display.points);
    let modes: [[u32; 4]; 5] = [
        [pixels.0, pixels.1, points.0, points.1].map(u32::from),
        [2880, 1800, 1440, 900],
        [3840, 2160, 1920, 1080],
        [2880, 1620, 1440, 810],
        [2624, 1696, 1312, 848],
    ];
    const DISPLAY_LEN: usize = 0x9c + 5 * 0x1c;
    let mut out = vec![0x1d, 0];
    out.extend_from_slice(&(DISPLAY_LEN as u16 + 8).to_be_bytes());
    out.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 0]); // version, one display, flags
    let start = out.len();
    out.extend_from_slice(&(DISPLAY_LEN as u16).to_be_bytes());
    out.extend_from_slice(NAME);
    out.resize(start + 0x82, 0); // the name's 120 bytes, flags, type
    // Later sizes count as following the window.
    out[start + 0x7d] = (display != VirtualDisplay::OPENING).into();
    let (width, height) = VirtualDisplay::OPENING.pixels;
    for pixels in [width, height] {
        let millimetres = f64::from(pixels) * 25.4 / 264.0;
        out.extend_from_slice(&(millimetres as f32).to_be_bytes());
    }
    // The most it may grow to, the current and preferred sizes, rotations.
    let most = VirtualDisplay::MOST.into();
    for value in [most, most, 0, 7] {
        out.extend_from_slice(&u32::to_be_bytes(value));
    }
    out.extend_from_slice(&(modes.len() as u16).to_be_bytes());
    for mode in modes {
        for value in mode {
            out.extend_from_slice(&value.to_be_bytes());
        }
        out.extend_from_slice(&f64::from(refresh).to_be_bytes());
        out.extend_from_slice(&[0; 4]);
    }
    debug_assert_eq!(out.len(), start + DISPLAY_LEN);
    out
}

/// Push interval that sends changes as soon as the Mac captures them.
pub const PUSH_AT_ONCE: u32 = 0;
/// Push interval that turns pushes off.
pub const PUSH_OFF: u32 = u32::MAX;

/// Have the Mac push changes, at least `interval` microseconds apart. Every
/// layout cancels this.
pub fn push_updates((width, height): (u16, u16), interval: u32) -> [u8; 16] {
    let ([w0, w1], [h0, h1]) = (width.to_be_bytes(), height.to_be_bytes());
    let [i0, i1, i2, i3] = interval.to_be_bytes();
    [0x09, 0, 0, 1, i0, i1, i2, i3, 0, 0, 0, 0, w0, w1, h0, h1]
}

/// Have the Mac send only this display. A layout that names it confirms it.
pub fn show_display(id: u32) -> [u8; 8] {
    let [a, b, c, d] = id.to_be_bytes();
    [0x0d, 0, 0, 0, a, b, c, d]
}

/// Have the Mac shrink its picture by this factor, above 0 and at most 1. A
/// layout confirms it. Pointer positions stay those of the full size.
pub fn scale_picture(factor: f64) -> [u8; 10] {
    let mut out = [0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    out[2..].copy_from_slice(&factor.to_be_bytes());
    out
}

/// Ask for the next change, or for the whole desktop unless `incremental`.
pub fn request_update((width, height): (u16, u16), incremental: bool) -> [u8; 10] {
    let ([w0, w1], [h0, h1]) = (width.to_be_bytes(), height.to_be_bytes());
    [3, incremental.into(), 0, 0, 0, 0, w0, w1, h0, h1]
}

/// Mouse buttons as bits. Apple's order is not the usual VNC one.
pub const LEFT_BUTTON: u8 = 1;
pub const RIGHT_BUTTON: u8 = 2;
pub const MIDDLE_BUTTON: u8 = 4;

/// Move the pointer while `buttons` are down.
pub fn move_pointer(buttons: u8, x: u16, y: u16) -> [u8; 6] {
    let ([x0, x1], [y0, y1]) = (x.to_be_bytes(), y.to_be_bytes());
    [5, buttons, x0, x1, y0, y1]
}

/// The pointer as Apple's protected input event, without a time, which has the
/// Mac time it itself. A press and its release say which click of a series they
/// are, or the Mac counts for itself by an interval that may be out of date.
pub fn move_pointer_protected(
    cipher: &InputCipher,
    buttons: u8,
    click: Option<u8>,
    x: u16,
    y: u16,
) -> [u8; 18] {
    let mut block = [0u8; 16];
    block[6..11].fill(0xff); // no time, then the pointer marker
    block[11] = buttons;
    block[12..14].copy_from_slice(&x.to_be_bytes());
    block[14..].copy_from_slice(&y.to_be_bytes());
    cipher.encrypt(&mut block);
    let mut out = [0u8; 18];
    out[0] = PROTECTED_INPUT;
    out[1] = click.map_or(0, |click| 1 | click.min(7) << 1);
    out[2..].copy_from_slice(&block);
    out
}

pub fn key(keysym: u32, down: bool) -> [u8; 8] {
    let [a, b, c, d] = keysym.to_be_bytes();
    [4, down.into(), 0, 0, a, b, c, d]
}

/// Where a scroll is in a touchpad gesture, as macOS numbers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum ScrollPhase {
    /// A mouse wheel's scroll, in no gesture.
    None = 0,
    Began = 1,
    Changed = 2,
    /// Carries no distance.
    Ended = 4,
}

/// A trackpad pinch, as the Mac's own version 2 message. `by` is how much larger
/// since the last one, so 0.1 is a tenth larger.
pub fn pinch(by: f64, phase: ScrollPhase, x: u16, y: u16) -> [u8; 36] {
    // The mask the Mac gives a version 1 message, which zDesk also sends here.
    const MASK: u64 = 4;
    let mut out = [0; 36];
    out[0] = GESTURE;
    out[3] = 32; // bytes that follow
    out[5] = 2; // version
    out[7] = 3; // a pinch
    out[8..16].copy_from_slice(&by.to_be_bytes());
    out[16..18].copy_from_slice(&x.to_be_bytes());
    out[18..20].copy_from_slice(&y.to_be_bytes());
    out[20..28].copy_from_slice(&u64::from(phase as u32).to_be_bytes());
    out[28..36].copy_from_slice(&MASK.to_be_bytes());
    out
}

/// Scroll by points, where right and down are negative.
pub fn scroll((across, along): (i32, i32), phase: ScrollPhase, x: u16, y: u16) -> [u8; 58] {
    const CONTINUOUS: u32 = 2;
    let mut out = [0; 58];
    out[0] = GESTURE;
    out[3] = 54; // bytes that follow
    out[5] = 1; // version
    out[7] = 11; // a scroll
    // The distance three times: in lines of ten points, whole and then as 16.16
    // fixed point, and in points. Each has a third axis, which stays zero.
    for (i, points) in [across, along].into_iter().enumerate() {
        let lines = (points / 10).clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        let fixed = (i64::from(points) << 16) / 10;
        let fixed = fixed.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        out[8 + i * 2..][..2].copy_from_slice(&lines.to_be_bytes());
        out[14 + i * 4..][..4].copy_from_slice(&fixed.to_be_bytes());
        out[26 + i * 4..][..4].copy_from_slice(&points.to_be_bytes());
    }
    out[38..42].copy_from_slice(&(phase as u32).to_be_bytes());
    out[50..54].copy_from_slice(&CONTINUOUS.to_be_bytes());
    out[54..56].copy_from_slice(&x.to_be_bytes());
    out[56..].copy_from_slice(&y.to_be_bytes());
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    pub id: u32,
    pub main: bool,
    /// Where it stands beside the others, and its size, in points.
    pub origin: (i16, i16),
    pub points: (u16, u16),
    /// Pixels per point, or 0 if the Mac does not know.
    density: f64,
    /// By how much the Mac shrinks its picture.
    pub scale: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The framebuffer in pixels.
    pub size: (u16, u16),
    /// The display being sent, or `None` for all of them side by side.
    pub current: Option<u32>,
    pub displays: Vec<Display>,
    pub virtual_display: bool,
}

impl Display {
    /// Its own size in pixels, which can be more than the Mac sends.
    pub fn pixels(&self) -> (u16, u16) {
        let full = |points: u16| match self.density {
            density if density > 0.0 => (f64::from(points) * density).round() as u16,
            _ => points,
        };
        (full(self.points.0), full(self.points.1))
    }
}

impl Layout {
    /// `payload` is what follows the layout's own length.
    pub fn parse(payload: &[u8]) -> Result<Self> {
        let mut fields = Fields::new(payload);
        fields.take(6)?; // version, desktop size in points
        let size = (fields.u16()?, fields.u16()?);
        let current = Some(fields.u32()?).filter(|&id| id != u32::MAX);
        let flags = fields.u32()?;
        let count = fields.u16()?;
        if !(1..=25).contains(&count) || size.0 == 0 || size.1 == 0 {
            return Err(Error::malformed(format!(
                "a layout of {count} displays at {}x{}",
                size.0, size.1
            )));
        }
        let displays = (0..count)
            .map(|_| {
                let density = f64::from_bits(fields.u64()?);
                let scale = f64::from_bits(fields.u64()?);
                let id = fields.u32()?;
                let [top, left] = [fields.u16()?, fields.u16()?];
                let [bottom, right] = [fields.u16()?, fields.u16()?];
                fields.take(8)?; // the same edges in pixels
                let main = fields.u32()? & 0x01 != 0;
                fields.take(16)?; // pixel format
                Ok(Display {
                    id,
                    main,
                    origin: (left as i16, top as i16),
                    // The edges can be negative, which their difference is not.
                    points: (right.wrapping_sub(left), bottom.wrapping_sub(top)),
                    density,
                    scale: if scale > 0.0 && scale <= 1.0 {
                        scale
                    } else {
                        1.0
                    },
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            size,
            current,
            displays,
            virtual_display: flags & 0x01 != 0,
        })
    }

    /// The one display being sent, unless there are several.
    pub fn shown(&self) -> Option<&Display> {
        match &self.displays[..] {
            [only] => Some(only),
            several => several
                .iter()
                .find(|display| Some(display.id) == self.current),
        }
    }

    /// The full size of what is being sent, which pointer positions refer to.
    pub fn desktop(&self) -> (u16, u16) {
        let Some(shown) = self.shown().filter(|shown| shown.scale < 1.0) else {
            return self.size;
        };
        let full = |points: u16, sent: u16| {
            let known = f64::from(points) * shown.density;
            let full = if known > 0.0 {
                known
            } else {
                f64::from(sent) / shown.scale
            };
            full.round() as u16
        };
        (
            full(shown.points.0, self.size.0),
            full(shown.points.1, self.size.1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bitmap zDesk measured on macOS 26.
    #[test]
    fn a_macs_session_details_are_read() {
        let mut field = vec![0, 0, 0, 0, 0, 0x52];
        field.extend_from_slice(&[0xbf, 0xf6, 0xe7, 0x2f, 0xec]);
        field.resize(22, 0);
        field.extend_from_slice("Studio".as_bytes());
        let desktop = Desktop::parse(&field).unwrap();
        assert_eq!(desktop.name, "Studio");
        assert!(desktop.accepts(SET_ENCRYPTION) && desktop.accepts(PROTECTED_INPUT));
        assert!(!desktop.accepts(1) && !desktop.accepts(0xff));
        assert!(!desktop.observe_only() && !desktop.session_choice_follows());
        assert!(Desktop::parse(b"an ordinary VNC server's name").is_err());
        assert!(Desktop::parse(&field[..21]).is_err());
    }

    #[test]
    fn a_session_offer_is_read_and_a_damaged_one_refused() {
        let mut body = vec![0, 1, 0, 0, 0, 5, 0, 0, 0, 0];
        body.extend_from_slice("Zoë".as_bytes());
        body.resize(74, 0);
        let offer = SessionOffer::parse(&body).unwrap();
        assert_eq!(offer.console_user, "Zoë");
        assert!(offer.can_ask() && offer.can_log_in_separately() && !offer.can_share_unasked());
        assert!(SessionOffer::parse(&body[..73]).is_err());
        body.push(0);
        assert!(SessionOffer::parse(&body).is_err());
    }

    #[test]
    fn a_long_viewer_name_keeps_its_end_marker_and_whole_letters() {
        let request = ask_to_share(&"é".repeat(40));
        assert_eq!(request[..10], [0, 72, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(request[10..72], *"é".repeat(31).as_bytes());
        assert_eq!(request[72..], [0, 0]);
    }

    #[test]
    fn only_a_clear_yes_is_consent() {
        assert_eq!(Answer::parse(&[0, 1, 0, 0]).unwrap(), Answer::Accepted);
        assert_eq!(Answer::parse(&[0, 1, 1, 0]).unwrap(), Answer::Declined);
        for unclear in [&[0, 1, 2, 0][..], &[0, 2, 0, 0], &[0, 1], &[]] {
            assert!(Answer::parse(unclear).is_err(), "{unclear:?}");
        }
    }

    #[test]
    fn layouts_that_do_not_add_up_are_refused() {
        let mut payload = vec![0; 0x14 + 0x38];
        payload[6..10].copy_from_slice(&[0x0a, 0x00, 0x06, 0x40]);
        payload[0x13] = 1;
        assert_eq!(Layout::parse(&payload).unwrap().size, (2560, 1600));
        assert!(Layout::parse(&payload[..payload.len() - 1]).is_err());
        // Zeros where the Mac knows nothing.
        let layout = Layout::parse(&payload).unwrap();
        assert_eq!(
            (layout.desktop(), layout.displays[0].scale),
            ((2560, 1600), 1.0)
        );
        for count in [0, 2, 26] {
            let mut bad = payload.clone();
            bad[0x13] = count;
            assert!(Layout::parse(&bad).is_err(), "{count} displays");
        }
    }

    #[test]
    fn a_shrunk_display_keeps_its_full_size() {
        // A display above the main one, so with negative edges.
        let layout = |current: u32, density: f64, scale: f64, size: [u16; 2]| {
            let mut payload = vec![0; 6];
            payload.extend(size.iter().flat_map(|side| side.to_be_bytes()));
            payload.extend(current.to_be_bytes());
            payload.extend([0, 0, 0, 4, 0, 2]);
            for (id, main) in [(7_u32, 0_u32), (9, 1)] {
                payload.extend(density.to_be_bytes());
                payload.extend(scale.to_be_bytes());
                payload.extend(id.to_be_bytes());
                let edges = [-1117_i16, -100, 0, 1628];
                payload.extend(edges.iter().flat_map(|edge| edge.to_be_bytes()));
                payload.extend([0; 8]);
                payload.extend(main.to_be_bytes());
                payload.extend([0; 16]);
            }
            Layout::parse(&payload).unwrap()
        };
        let shrunk = layout(7, 2.0, 0.37, [1279, 827]);
        assert_eq!(shrunk.desktop(), (3456, 2234));
        assert!(!shrunk.shown().unwrap().main);
        assert_eq!(layout(7, 0.0, 0.5, [1728, 1117]).desktop(), (3456, 2234));
        let all = layout(u32::MAX, 2.0, 1.0, [8576, 2880]);
        assert_eq!((all.shown(), all.desktop()), (None, (8576, 2880)));
    }

    #[test]
    fn a_pinch_is_the_macs_version_two_gesture() {
        let bytes = pinch(0.25, ScrollPhase::Changed, 0x0102, 0x0304);
        assert_eq!(bytes[0], GESTURE);
        assert_eq!(u16::from_be_bytes([bytes[2], bytes[3]]), 32);
        assert_eq!(u16::from_be_bytes([bytes[4], bytes[5]]), 2);
        assert_eq!(u16::from_be_bytes([bytes[6], bytes[7]]), 3);
        assert_eq!(f64::from_be_bytes(bytes[8..16].try_into().unwrap()), 0.25);
        assert_eq!(&bytes[16..20], &[1, 2, 3, 4]);
        assert_eq!(u64::from_be_bytes(bytes[20..28].try_into().unwrap()), 2);
        assert_eq!(u64::from_be_bytes(bytes[28..36].try_into().unwrap()), 4);
    }

    /// As both zDesk and OpenScreens send them.
    #[test]
    fn display_requests_have_apples_shape() {
        assert_eq!(show_display(0x2b00_4501), [0x0d, 0, 0, 0, 0x2b, 0, 0x45, 1]);
        assert_eq!(scale_picture(0.5), [8, 0, 0x3f, 0xe0, 0, 0, 0, 0, 0, 0]);
    }
}
