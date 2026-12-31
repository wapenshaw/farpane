//! This PC's clipboard, through Windows' own functions. Only text and pictures
//! are read or written, and copies that say they are secret are left alone, as
//! password managers mark theirs. Nothing here may run on the UI thread for long: the
//! clipboard can be held by another program.

use std::marker::PhantomData;
use std::mem::{ManuallyDrop, MaybeUninit};
use std::time::Duration;

use async_channel::Sender as Changes;
use farpane_session::{MOST_PICTURE, MOST_TEXT};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::Memory::{GHND, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows::Win32::UI::WindowsAndMessaging::WM_CLIPBOARDUPDATE;
use windows::core::HSTRING;

use super::Found;
use super::picture::{self, ForClipboard, Format, MOST_PIXELS};
use crate::subclass::{Subclass, Watch};

/// Text above this many units of UTF-16 is not read to its end.
const MOST_UNITS: usize = 2 * MOST_TEXT as usize;
/// The clipboard may be held by another program for a moment.
const TRIES: u32 = 20;
const WAIT: Duration = Duration::from_millis(5);

/// The clipboard of this PC.
pub struct Native;

impl Native {
    /// Its text, or else its picture if `pictures` asks for one. The picture is
    /// made a PNG once the clipboard is closed again.
    pub fn read(&self, pictures: bool) -> Found {
        match self.copied(pictures) {
            Ok((format, data)) => {
                picture::png(format, data).map_or(Found::BadPicture, Found::Picture)
            }
            Err(found) => found,
        }
    }

    /// The picture that is there, as it is, or else what there is to tell.
    fn copied(&self, pictures: bool) -> Result<(Format, Vec<u8>), Found> {
        let Some(open) = Open::new() else {
            return Err(Found::Unread);
        };
        // Farpane's own text is not a copy by the user, in any window.
        if open.is_marked() {
            return Err(Found::Ours);
        }
        let text = u32::from(CF_UNICODETEXT.0);
        if open.is_excluded() {
            // Without the mark there may have been something to send.
            let counts = pictures || open.has(text);
            return Err(if counts {
                Found::Secret
            } else {
                Found::Nothing
            });
        }
        match open.see(text, read_text) {
            // Text goes first.
            Some(found) if found != Found::Nothing => Err(found),
            // The program that has the text did not hand it out.
            None if open.has(text) => Err(Found::Unread),
            _ if pictures => open.picture(),
            _ => Err(Found::Nothing),
        }
    }

    /// Puts `text` on the clipboard, marked as Farpane's own, so that no window
    /// sends it back. Unless `expected` is the clipboard's sequence number,
    /// nothing is written: the clipboard then holds a copy made since. Returns
    /// the sequence number that the write made.
    pub fn write(&self, text: &str, expected: Option<u32>) -> Option<u32> {
        let units: Vec<u16> = windows_lines(text).encode_utf16().chain([0]).collect();
        let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        self.put(&[(u32::from(CF_UNICODETEXT.0), &bytes)], expected)
    }

    /// The same for a picture, as the PNG that some programs take and the bitmap
    /// that the others do.
    pub fn write_picture(&self, picture: &ForClipboard, expected: Option<u32>) -> Option<u32> {
        let formats = [
            (format("PNG"), picture.png.as_slice()),
            (u32::from(CF_DIB.0), picture.dib.as_slice()),
        ];
        self.put(&formats, expected)
    }

    fn put(&self, formats: &[(u32, &[u8])], expected: Option<u32>) -> Option<u32> {
        let written = {
            let open = Open::new()?;
            if !unchanged(expected, Open::sequence()) || !open.clear() {
                return None;
            }
            // Without the mark it would come back as a copy by the user. Then the
            // clipboard is emptied, rather than left unmarked.
            let mark = mark_format();
            let written = formats
                .iter()
                .all(|&(format, bytes)| open.give(format, bytes))
                && mark != 0
                && open.give(mark, &[1]);
            if !written {
                open.clear();
            }
            written
        };
        // Closing the clipboard moves the sequence on, so it is read after that.
        written.then(|| self.sequence())
    }

    pub fn sequence(&self) -> u32 {
        Open::sequence()
    }
}

/// Windows ends its lines with two characters, and a Mac with one. Some
/// programs here show text without the first of them as a single line.
fn windows_lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Whether the clipboard is still the one that was expected. Nothing is
/// expected when the change that asked for the text was not seen.
fn unchanged(expected: Option<u32>, now: u32) -> bool {
    expected == Some(now)
}

/// The clipboard, open until dropped. That holds for this thread only, so it cannot
/// be sent to another.
struct Open(PhantomData<*const ()>);

impl Open {
    fn new() -> Option<Self> {
        for _ in 0..TRIES {
            // SAFETY: no window is needed for the clipboard to be opened here.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(Self(PhantomData));
            }
            std::thread::sleep(WAIT);
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: the clipboard was opened by `Open::new`, on this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

impl Open {
    fn sequence() -> u32 {
        // SAFETY: this only reads a counter.
        unsafe { GetClipboardSequenceNumber() }
    }

    fn has(&self, format: u32) -> bool {
        // SAFETY: this only asks about a format.
        format != 0 && unsafe { IsClipboardFormatAvailable(format) }.is_ok()
    }

    /// Whether it is empty now.
    fn clear(&self) -> bool {
        // SAFETY: the clipboard is open on this thread, as `self` says.
        unsafe { EmptyClipboard() }.is_ok()
    }

    /// Has `see` look at the memory of a format, if there is some. What the clipboard
    /// holds stays its own, and does not change while it is open.
    fn see<T>(&self, format: u32, see: impl FnOnce(&Memory) -> T) -> Option<T> {
        // SAFETY: the clipboard is open on this thread, as `self` says.
        let handle = unsafe { GetClipboardData(format) }.ok()?;
        // Windows frees it, so this must not.
        let memory = ManuallyDrop::new(Memory(HGLOBAL(handle.0)));
        Some(see(&memory))
    }

    /// The picture that is there: a PNG if a program gave one, which keeps what can
    /// be seen through, or else the bitmap that Windows has of any picture.
    fn picture(&self) -> Result<(Format, Vec<u8>), Found> {
        type Length = fn(&[MaybeUninit<u8>]) -> Option<usize>;
        let kinds: [(u32, Format, Length); 2] = [
            (format("PNG"), Format::Png, png_length),
            (u32::from(CF_DIB.0), Format::Dib, dib_length),
        ];
        for (format, kind, length) in kinds {
            if !self.has(format) {
                continue;
            }
            return match self.see(format, |memory| read_picture(memory, length)) {
                Some(Some(data)) => Ok((kind, data)),
                Some(None) => Err(Found::BadPicture),
                None => Err(Found::Unread),
            };
        }
        Err(Found::Nothing)
    }

    /// Gives `bytes` to the clipboard as `format`. Windows owns the memory once it
    /// has accepted it.
    fn give(&self, format: u32, bytes: &[u8]) -> bool {
        let Some(memory) = Memory::of(bytes) else {
            return false;
        };
        // SAFETY: the clipboard is open on this thread, and the memory is not locked.
        let given = unsafe { SetClipboardData(format, Some(HANDLE(memory.0.0))) };
        if given.is_ok() {
            std::mem::forget(memory);
        }
        given.is_ok()
    }

    /// Whether it holds Farpane's own mark.
    fn is_marked(&self) -> bool {
        self.has(mark_format())
    }

    /// Whether the copy says it is not for history or for monitoring.
    fn is_excluded(&self) -> bool {
        if self.has(format("ExcludeClipboardContentFromMonitorProcessing")) {
            return true;
        }
        let history = format("CanIncludeInClipboardHistory");
        // Its value is a number, and 0 means it is not for history. One that cannot be
        // read may say so too.
        self.has(history) && !matches!(self.see(history, read_number), Some(Some(1..)))
    }
}

/// A block of Windows' movable memory, which is freed with this.
struct Memory(HGLOBAL);

impl Memory {
    /// New memory that holds `bytes`.
    fn of(bytes: &[u8]) -> Option<Self> {
        // Windows may give more than this, which `GHND` fills with zeros, so that no
        // other program gets what was there before.
        // SAFETY: any size may be asked for.
        let memory = Self(unsafe { GlobalAlloc(GHND, bytes.len()) }.ok()?);
        {
            let lock = memory.lock()?;
            // SAFETY: the memory is new and has room for all of them. Nothing has
            // made a reference into it.
            unsafe {
                lock.start
                    .copy_from_nonoverlapping(bytes.as_ptr(), bytes.len())
            };
        }
        Some(memory)
    }

    fn len(&self) -> usize {
        // SAFETY: the memory is there as long as `self`.
        unsafe { GlobalSize(self.0) }
    }

    /// Keeps it in one place while this lives. None if it is empty or gone.
    fn lock(&self) -> Option<Lock<'_>> {
        // SAFETY: the memory is there as long as `self`.
        let start = unsafe { GlobalLock(self.0) }.cast::<u8>();
        // Not made at all otherwise, as dropping it unlocks.
        (!start.is_null()).then(|| Lock {
            memory: self,
            start,
        })
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: it is this one's, as `give` forgets what Windows has taken.
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

struct Lock<'a> {
    memory: &'a Memory,
    start: *mut u8,
}

impl Lock<'_> {
    /// The whole block. Windows can give more than a program asked for, and the program
    /// need not have written the rest.
    fn bytes(&self) -> &[MaybeUninit<u8>] {
        // SAFETY: it is locked, so it stays here and has at least this size. Bytes
        // may lie anywhere, and these may be unwritten.
        unsafe { std::slice::from_raw_parts(self.start.cast(), self.memory.len()) }
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        // SAFETY: `Memory::lock` locked it once.
        let _ = unsafe { GlobalUnlock(self.memory.0) };
    }
}

/// The number that Windows has for the format with this name, or 0.
fn format(name: &str) -> u32 {
    // SAFETY: the name ends as Windows needs it, and outlives the call.
    unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) }
}

/// The private format that marks text Farpane put on the clipboard. Its name
/// names no Mac. Windows gives it to every process, so every Farpane window
/// sees the same mark. A copy by anyone else replaces it.
fn mark_format() -> u32 {
    format("Farpane.Received")
}

/// The bytes of one number in a format that has it there.
///
/// # Safety
///
/// The program that made the format must have written them.
unsafe fn written<const N: usize>(bytes: &[MaybeUninit<u8>; N]) -> [u8; N] {
    // SAFETY: they are written, as the caller says.
    bytes.map(|byte| unsafe { byte.assume_init() })
}

/// The number in `memory`, for a format that is one. None if it has no room for it.
fn read_number(memory: &Memory) -> Option<u32> {
    let lock = memory.lock()?;
    let bytes = lock.bytes().first_chunk::<4>()?;
    // SAFETY: the format is these four bytes, so whoever made it has written them.
    Some(u32::from_le_bytes(unsafe { written(bytes) }))
}

/// The bytes of one field, `at` this place.
///
/// # Safety
///
/// The program that made the format must have written them, as the format has a
/// field there.
unsafe fn field<const N: usize>(bytes: &[MaybeUninit<u8>], at: usize) -> Option<[u8; N]> {
    let field = bytes.get(at..)?.first_chunk::<N>()?;
    // SAFETY: as the caller says.
    Some(unsafe { written(field) })
}

/// How long the PNG in `bytes` is, by its own parts, if it is one that may be taken.
fn png_length(bytes: &[MaybeUninit<u8>]) -> Option<usize> {
    // SAFETY: a PNG begins with these eight bytes.
    if unsafe { field(bytes, 0) }? != *b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut at = 8_usize;
    loop {
        // SAFETY: a PNG goes on in parts, each with its length and then its name,
        // up to the one named IEND.
        let (length, name) = unsafe { (field(bytes, at)?, field(bytes, at + 4)?) };
        // The length, the name and a checksum come with what the part holds.
        at = at.checked_add(12 + u32::from_be_bytes(length) as usize)?;
        if at > bytes.len() || at as u64 > MOST_PICTURE {
            return None;
        }
        if name == *b"IEND" {
            return Some(at);
        }
    }
}

/// How long the DIB in `bytes` is, by its header, if it is one that may be taken.
fn dib_length(bytes: &[MaybeUninit<u8>]) -> Option<usize> {
    // SAFETY: a DIB begins with a header of at least 40 bytes, which has its own
    // length, the width, the height, the bits of a pixel, the way it is packed
    // and the number of colors at these places.
    let (header, width, height, bits, packed, colors) = unsafe {
        (
            u32::from_le_bytes(field(bytes, 0)?),
            i32::from_le_bytes(field(bytes, 4)?),
            i32::from_le_bytes(field(bytes, 8)?),
            u16::from_le_bytes(field(bytes, 14)?),
            u32::from_le_bytes(field(bytes, 16)?),
            u32::from_le_bytes(field(bytes, 32)?),
        )
    };
    let (width, height) = (u64::try_from(width).ok()?, u64::from(height.unsigned_abs()));
    // Not packed, or with masks that say where each color is.
    if !(40..=124).contains(&header)
        || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32)
        || !matches!(packed, 0 | 3)
        || width.checked_mul(height)? > MOST_PIXELS
    {
        return None;
    }
    let colors = match colors {
        0 if bits <= 8 => 1 << bits,
        colors => u64::from(colors.min(256)),
    };
    // The longer headers hold the masks themselves.
    let masks = if packed == 3 && header == 40 { 12 } else { 0 };
    let row = (width * u64::from(bits)).div_ceil(32) * 4;
    let length = u64::from(header) + masks + 4 * colors + row * height;
    usize::try_from(length)
        .ok()
        .filter(|&length| length <= bytes.len())
}

/// The picture in `memory`, as long as `length` finds it to be.
fn read_picture(
    memory: &Memory,
    length: fn(&[MaybeUninit<u8>]) -> Option<usize>,
) -> Option<Vec<u8>> {
    let lock = memory.lock()?;
    let bytes = lock.bytes();
    let picture = &bytes[..length(bytes)?];
    // SAFETY: the format is this long by its own account, so whoever made it has
    // written that far.
    Some(
        picture
            .iter()
            .map(|byte| unsafe { byte.assume_init() })
            .collect(),
    )
}

/// The text in `memory`, or why there is none.
fn read_text(memory: &Memory) -> Found {
    let Some(lock) = memory.lock() else {
        return Found::Nothing;
    };
    let mut units = Vec::new();
    let mut ends = false;
    for unit in lock.bytes().as_chunks::<2>().0 {
        // SAFETY: the format is text up to its first zero, so whoever made it has
        // written that far. This goes no further.
        let unit = u16::from_le_bytes(unsafe { written(unit) });
        if unit == 0 {
            ends = true;
            break;
        }
        if units.len() == MOST_UNITS {
            return Found::TooLarge;
        }
        units.push(unit);
    }
    // Without that zero it is not what the format says.
    if !ends {
        return Found::Nothing;
    }
    let text = String::from_utf16_lossy(&units);
    if text.len() as u64 > MOST_TEXT {
        Found::TooLarge
    } else if text.is_empty() {
        Found::Nothing
    } else {
        Found::Text(text)
    }
}

/// Tells the UI thread when the clipboard changes, through a window that
/// receives Windows' own messages.
pub struct Listener {
    hwnd: HWND,
    _subclass: Subclass<Changed>,
}

struct Changed(Changes<()>);

impl Listener {
    pub fn new(hwnd: HWND, changes: Changes<()>) -> Option<Self> {
        let subclass = Subclass::new(hwnd, Changed(changes))?;
        // SAFETY: this only names a window, which `drop` takes back.
        unsafe { AddClipboardFormatListener(hwnd) }.ok()?;
        Some(Self {
            hwnd,
            _subclass: subclass,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: this only names a window. Windows does it itself for one that ended.
        let _ = unsafe { RemoveClipboardFormatListener(self.hwnd) };
    }
}

impl Watch for Changed {
    const ID: usize = 0x0C11_B0A2;

    fn message(&self, msg: u32, _: LPARAM, pass_on: impl FnOnce() -> LRESULT) -> LRESULT {
        if msg == WM_CLIPBOARDUPDATE {
            // A change that is already waiting needs no second one.
            let _ = self.0.try_send(());
        }
        pass_on()
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::StationsAndDesktops::{
        CreateWindowStationW, SetProcessWindowStation,
    };
    use windows::core::PCWSTR;

    use super::*;

    #[test]
    fn lines_end_as_windows_has_them() {
        assert_eq!(windows_lines("a\nb\r\nc\n"), "a\r\nb\r\nc\r\n");
    }

    #[test]
    fn a_write_goes_only_onto_the_clipboard_it_was_asked_for() {
        assert!(!unchanged(None, 7), "nothing asked for");
        assert!(unchanged(Some(7), 7));
        assert!(!unchanged(Some(7), 8), "a copy was made since");
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// None of these touch the clipboard.
    #[test]
    fn only_what_a_format_defines_is_read_from_its_memory() {
        let text = |bytes: &[u8]| read_text(&Memory::of(bytes).expect("memory"));
        assert_eq!(text(&utf16("Zoë 🙂\0")), Found::Text("Zoë 🙂".into()));
        // More than the text, as Windows can give, and what was in there before.
        let more = [utf16("ab\0"), vec![0xa5; 4099]].concat();
        assert_eq!(text(&more), Found::Text("ab".into()));
        assert_eq!(text(&utf16("\0ab")), Found::Nothing);
        let long = [vec![b'x'; 2 * MOST_UNITS + 2], vec![0; 2]].concat();
        assert_eq!(text(&long), Found::TooLarge);

        let number = |bytes: &[u8]| read_number(&Memory::of(bytes).expect("memory"));
        assert_eq!(number(&[0, 0, 0, 0, 0xa5]), Some(0));
        assert_eq!(number(&[1, 0, 0, 0]), Some(1));
    }

    #[test]
    fn a_picture_is_read_only_as_far_as_it_says_it_is_long() {
        let sample = farpane_session::Picture {
            is_png: true,
            data: picture::sample(),
        };
        let ready = picture::for_clipboard(sample).expect("a picture");
        for (bytes, length) in [
            (&ready.png, png_length as fn(&[MaybeUninit<u8>]) -> _),
            (&ready.dib, dib_length),
        ] {
            // Windows can give more than the program wrote.
            let more = [bytes.clone(), vec![0xa5; 4099]].concat();
            let memory = Memory::of(&more).expect("memory");
            assert!(read_picture(&memory, length).as_ref() == Some(bytes));
            let cut = Memory::of(&bytes[..bytes.len() - 17]).expect("memory");
            // A block can be rounded up to the next eight bytes, not by this much.
            assert_eq!(read_picture(&cut, length), None);
        }
    }

    /// Windows has nothing to lock in a block of no size.
    #[test]
    fn memory_that_cannot_be_locked_is_not_unlocked() {
        // SAFETY: any size may be asked for.
        let empty = Memory(unsafe { GlobalAlloc(GHND, 0) }.expect("a block"));
        assert!(empty.lock().is_none());
        assert_eq!(read_text(&empty), Found::Nothing);
        assert_eq!(read_number(&empty), None);
    }

    fn wrote(text: &str, expected: Option<u32>) -> bool {
        Native.write(text, expected).is_some()
    }

    /// Puts `text` on the clipboard as a user copy would, without the mark.
    /// Only for the station of the test below, which has a clipboard of its own.
    fn copy_unmarked(text: &str) {
        let bytes = utf16(&format!("{text}\0"));
        let open = Open::new().expect("the clipboard");
        assert!(open.clear() && open.give(u32::from(CF_UNICODETEXT.0), &bytes));
    }

    /// In a window station of its own, which has a clipboard of its own, so that
    /// the user's stays as it is. That moves the whole process, so it runs alone:
    /// `cargo test -p farpane -- --ignored --exact` and its name.
    #[test]
    #[ignore = "moves the process to another window station"]
    fn text_goes_onto_the_clipboard_and_comes_back() {
        const ALL: u32 = 0x37f;
        // SAFETY: Both only take what is handed to them, and the station stays
        // open for as long as the process.
        unsafe {
            let station = CreateWindowStationW(PCWSTR::null(), 0, ALL, None).expect("a station");
            SetProcessWindowStation(station).expect("to move there");
            // Windows gives the same station again while anything still holds it,
            // with what an earlier run left there.
            OpenClipboard(None).expect("the clipboard of the station");
            EmptyClipboard().expect("to empty it");
            CloseClipboard().expect("to close it");
        }
        assert_eq!(Native.read(true), Found::Nothing);
        let before = Native.sequence();
        assert!(wrote("a\nZoë 🙂", Some(before)));
        assert_ne!(Native.sequence(), before);
        // Farpane's own text is marked, so it is not read back as a copy.
        assert_eq!(Native.read(false), Found::Ours);
        assert!(wrote(
            &"x".repeat(MOST_TEXT as usize),
            Some(Native.sequence())
        ));
        assert_eq!(Native.read(false), Found::Ours);

        // A copy by the user, even of the same text, is read.
        copy_unmarked("a\r\nZoë 🙂");
        assert_eq!(Native.read(false), Found::Text("a\r\nZoë 🙂".into()));
        copy_unmarked(&"x".repeat(MOST_TEXT as usize + 1));
        assert_eq!(Native.read(false), Found::TooLarge);

        // A late answer does not replace a copy made since it was asked for.
        let asked = Native.sequence();
        copy_unmarked("typed by the user");
        assert!(!wrote("from the Mac", Some(asked)));
        assert!(!wrote("from the Mac", None));
        assert_eq!(Native.read(false), Found::Text("typed by the user".into()));
        let written = Native.write("from the Mac", Some(Native.sequence()));
        assert_eq!(Native.read(false), Found::Ours);
        // The sequence that a write made is the one a later answer finds.
        assert!(wrote("again", Some(written.expect("written"))));
        assert_eq!(Native.read(false), Found::Ours);

        // A picture goes onto it and, as a user's copy, comes back.
        let sample = farpane_session::Picture {
            is_png: true,
            data: picture::sample(),
        };
        let ready = picture::for_clipboard(sample).expect("a picture");
        let written = Native.write_picture(&ready, Some(Native.sequence()));
        assert!(written.is_some());
        assert_eq!(Native.read(true), Found::Ours);
        let copy = |format: u32, bytes: &[u8]| {
            let open = Open::new().expect("the clipboard");
            assert!(open.clear() && open.give(format, bytes));
        };
        copy(format("PNG"), &ready.png);
        assert_eq!(Native.read(true), Found::Picture(ready.png.clone()));
        assert_eq!(Native.read(false), Found::Nothing, "pictures are off");
        // A screenshot of a program that gives Windows' bitmap alone.
        copy(u32::from(CF_DIB.0), &ready.dib);
        assert!(matches!(Native.read(true), Found::Picture(_)));
        // Text goes first.
        {
            let open = Open::new().expect("the clipboard");
            assert!(open.clear() && open.give(format("PNG"), &ready.png));
            assert!(open.give(u32::from(CF_UNICODETEXT.0), &utf16("words\0")));
        }
        assert_eq!(Native.read(true), Found::Text("words".into()));

        // The two marks of password managers, and a program that has nothing against it.
        for (mark, value, found) in [
            (
                "ExcludeClipboardContentFromMonitorProcessing",
                1,
                Found::Secret,
            ),
            ("CanIncludeInClipboardHistory", 0, Found::Secret),
            (
                "CanIncludeInClipboardHistory",
                1,
                Found::Text("made up".into()),
            ),
        ] {
            copy_unmarked("made up");
            let mark = format(mark);
            assert!(
                Open::new()
                    .expect("the clipboard")
                    .give(mark, &[value, 0, 0, 0])
            );
            assert_eq!(Native.read(false), found);
        }
    }
}
