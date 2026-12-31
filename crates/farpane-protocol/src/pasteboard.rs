//! Apple's pasteboard messages: asking for the Mac's clipboard, sending text or a
//! picture to it, and reading the archive that comes back. The archive holds every
//! representation of the clipboard, so it is read as a stream, and only its text is
//! kept, or one picture if it has no text.

use std::io::{self, Read, Take};

use flate2::Compression;
use flate2::read::ZlibDecoder;

use crate::wire::{flushed, put, put_u32, read_array, skip};

/// Asks for the clipboard, which the Mac sends back with the same id.
pub const ASK: u8 = 0x0b;
/// Turns the Mac's own clipboard updates on or off.
pub const AUTO_UPDATE: u8 = 0x15;
/// A clipboard archive, either way.
pub const ARCHIVE: u8 = 0x1f;

/// The most text that is kept, in bytes.
pub const MOST_TEXT: u64 = 1 << 20;
/// The most bytes of a picture, as it is packed.
pub const MOST_PICTURE: u64 = 32 << 20;
/// The most an archive may be once it is unpacked, which the Mac checks too.
const MOST_ARCHIVE: u64 = 100 << 20;
const MOST_FLAVORS: u32 = 4096;
const MOST_NAME: u32 = 1024;
/// The most flavors that are listed.
const MOST_LISTED: usize = 64;

/// The flavors that hold text, as the Mac names them, and how each is encoded.
const UTF8: [&str; 5] = [
    "public.utf8-plain-text",
    "public.plain-text",
    "NSStringPboardType",
    "text/plain",
    "text/plain;charset=utf-8",
];
const UTF16: &str = "public.utf16-plain-text";
const PNG: &str = "public.png";
const TIFF: &str = "public.tiff";
/// The flavor that password managers on the Mac add to a copy that is secret. Its data
/// says nothing.
const SECRET: &str = "org.nspasteboard.ConcealedType";

pub fn ask(id: u32) -> [u8; 8] {
    let [a, b, c, d] = id.to_be_bytes();
    [ASK, 0, 0, 0, a, b, c, d]
}

/// Whether the Mac sends its clipboard by itself when it changes.
pub fn auto_update(on: bool) -> [u8; 8] {
    [AUTO_UPDATE, 0, 0, if on { 1 } else { 2 }, 0, 0, 0, 0]
}

/// A picture as an archive has it. Its Debug output has the length only, so that
/// it is never written to the log.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// PNG, or else TIFF.
    pub is_png: bool,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "picture of {} bytes", self.data.len())
    }
}

/// What an archive held. Its Debug output has the length of a text only.
#[derive(Clone, PartialEq, Eq)]
pub enum Received {
    Text(String),
    /// A picture, in a copy without text.
    Picture(Picture),
    /// A copy without text, whose picture is more than [`MOST_PICTURE`].
    PictureTooLarge,
    /// Text, but more than [`MOST_TEXT`], or an archive too big to read.
    TooLarge,
    /// The Mac marks the copy as secret, so nothing of it is kept.
    Secret,
    /// No text and no picture.
    Nothing,
}

impl std::fmt::Debug for Received {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => write!(f, "text of {} bytes", text.len()),
            Self::Picture(picture) => write!(f, "{picture:?}"),
            Self::PictureTooLarge => f.write_str("PictureTooLarge"),
            Self::TooLarge => f.write_str("TooLarge"),
            Self::Secret => f.write_str("Secret"),
            Self::Nothing => f.write_str("Nothing"),
        }
    }
}

/// The message that gives the Mac `text`, or `None` if it is too big to send.
pub fn send_text(text: &str) -> Option<Vec<u8>> {
    if text.len() as u64 > MOST_TEXT {
        return None;
    }
    send(
        "public.utf8-plain-text",
        text.as_bytes(),
        Compression::default(),
    )
}

/// The message that gives the Mac the picture in `png`, or `None` if it is too big.
pub fn send_picture(png: &[u8]) -> Option<Vec<u8>> {
    if png.len() as u64 > MOST_PICTURE {
        return None;
    }
    // A PNG is packed already, so it is not worth more work.
    send(PNG, png, Compression::fast())
}

fn send(name: &str, data: &[u8], level: Compression) -> Option<Vec<u8>> {
    let mut scrap = Vec::with_capacity(data.len() + name.len() + 32);
    // One item with one flavor: its name, its flags, its tags, then the data.
    put_u32(&mut scrap, 1);
    put(&mut scrap, name.as_bytes());
    put_u32(&mut scrap, 0);
    put_u32(&mut scrap, 0);
    put(&mut scrap, data);

    let packed = flushed(&scrap, level)?;
    let mut message = vec![ARCHIVE, 0, 0, 0, 0, 0, 0, 0];
    put_u32(&mut message, scrap.len() as u32);
    put(&mut message, &packed);
    Some(message)
}

/// An archive as it was read: what is kept of it, and the name and size of each flavor,
/// which is all anyone may know of what it did not keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
    pub received: Received,
    pub formats: Vec<(String, u64)>,
}

/// Read the archive whose body is `compressed` bytes long and unpacks to
/// `uncompressed` bytes. A picture is kept only if `pictures` asks for one, and is
/// otherwise passed over like the rest. The body is always read to its end, whatever the
/// outcome, so that the session goes on after an archive that cannot be read.
pub fn read(
    reader: &mut impl Read,
    compressed: u64,
    uncompressed: u64,
    pictures: bool,
) -> io::Result<Archive> {
    let mut body = reader.by_ref().take(compressed);
    let outcome = if uncompressed > MOST_ARCHIVE {
        Ok(Archive {
            received: Received::TooLarge,
            formats: Vec::new(),
        })
    } else {
        let mut plain = ZlibDecoder::new(&mut body).take(uncompressed);
        scan(&mut plain, pictures)
    };
    io::copy(&mut body, &mut io::sink())?;
    outcome
}

/// Walk the items of an unpacked archive, keeping the first text, or else one
/// picture, a PNG if there is one. Only those are held in memory, at most
/// [`MOST_TEXT`] and [`MOST_PICTURE`] of them. The mark of a secret copy can come
/// in any item, also after those, so all of them are looked at.
fn scan<R: Read>(plain: &mut Take<R>, pictures: bool) -> io::Result<Archive> {
    let mut found = Received::Nothing;
    let mut picture: Option<Picture> = None;
    let mut large_picture = false;
    let mut formats = Vec::new();
    while plain.limit() > 0 {
        let flavors = u32_from(plain)?;
        if flavors > MOST_FLAVORS {
            return Err(invalid("too many flavors in the clipboard"));
        }
        for _ in 0..flavors {
            let name = string(plain)?;
            let _flags = u32_from(plain)?;
            let tags = u32_from(plain)?;
            if tags > MOST_FLAVORS {
                return Err(invalid("too many tags in the clipboard"));
            }
            for _ in 0..tags {
                string(plain)?;
                string(plain)?;
            }
            let length = u64::from(u32_from(plain)?);
            if formats.len() < MOST_LISTED {
                formats.push((name.clone(), length));
            }
            if name == SECRET {
                found = Received::Secret;
            }
            let utf16 = name == UTF16;
            let is_text = utf16 || UTF8.contains(&name.as_str());
            let is_png = name == PNG;
            // Text goes first, so a picture is kept only while there is none.
            let wanted = pictures
                && matches!(found, Received::Nothing)
                && (is_png && !picture.as_ref().is_some_and(|it| it.is_png)
                    || name == TIFF && picture.is_none());
            if wanted && length <= MOST_PICTURE {
                let data = bytes(plain, length)?;
                picture = Some(Picture { is_png, data });
            } else if !is_text || matches!(found, Received::Text(_) | Received::Secret) {
                large_picture |= wanted;
                skip(plain, length)?;
            } else if length > MOST_TEXT {
                skip(plain, length)?;
                found = Received::TooLarge;
            } else {
                let data = bytes(plain, length)?;
                if let Some(text) = decode(&data, utf16) {
                    found = Received::Text(text);
                }
            }
            if !matches!(found, Received::Nothing) {
                picture = None;
            }
        }
    }
    if found == Received::Nothing {
        found = match picture {
            Some(picture) => Received::Picture(picture),
            None if large_picture => Received::PictureTooLarge,
            None => Received::Nothing,
        };
    }
    Ok(Archive {
        received: found,
        formats,
    })
}

fn decode(data: &[u8], utf16: bool) -> Option<String> {
    if !utf16 {
        return String::from_utf8(data.to_vec()).ok();
    }
    let (little, data) = match data {
        [0xff, 0xfe, rest @ ..] => (true, rest),
        [0xfe, 0xff, rest @ ..] => (false, rest),
        // The Mac's own order.
        _ => (true, data),
    };
    if data.len() % 2 != 0 {
        return None;
    }
    let (pairs, _) = data.as_chunks::<2>();
    let units = pairs.iter().map(|pair| {
        if little {
            u16::from_le_bytes(*pair)
        } else {
            u16::from_be_bytes(*pair)
        }
    });
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .ok()
}

fn u32_from(reader: &mut impl Read) -> io::Result<u32> {
    Ok(u32::from_be_bytes(read_array(reader)?))
}

fn string(reader: &mut impl Read) -> io::Result<String> {
    let length = u32_from(reader)?;
    if length > MOST_NAME {
        return Err(invalid("a name in the clipboard is too long"));
    }
    let data = bytes(reader, u64::from(length))?;
    String::from_utf8(data).map_err(|_| invalid("a name in the clipboard is not UTF-8"))
}

/// Read `length` bytes. Only a length that is kept in memory is read at once.
fn bytes(reader: &mut impl Read, length: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    let copied = reader.by_ref().take(length).read_to_end(&mut data)?;
    if (copied as u64) < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(data)
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use flate2::{Compress, Compression, FlushCompress};

    use super::*;

    /// An archive from its parts: flavor name and data, in one item.
    fn item(flavors: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = (flavors.len() as u32).to_be_bytes().to_vec();
        for (name, data) in flavors {
            out.extend_from_slice(&(name.len() as u32).to_be_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&[0; 4]); // flags
            out.extend_from_slice(&[0; 4]); // tags
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    fn zlib(data: &[u8], flush: FlushCompress) -> Vec<u8> {
        let mut deflate = Compress::new(Compression::default(), true);
        let mut out = vec![0; data.len() + 256];
        deflate.compress(data, &mut out, flush).unwrap();
        out.truncate(deflate.total_out() as usize);
        out
    }

    #[test]
    fn what_was_copied_stays_out_of_the_log() {
        let received = Received::Text("secret".into());
        let formats = vec![("public.utf8-plain-text".into(), 6)];
        let said = format!("{:?}", Archive { received, formats });
        assert!(!said.contains("secret"), "{said}");
        assert!(said.contains("text of 6 bytes"), "{said}");
    }

    /// The text of an archive that is read, as the session keeps it.
    fn received(
        reader: &mut impl Read,
        compressed: u64,
        uncompressed: u64,
    ) -> io::Result<Received> {
        read(reader, compressed, uncompressed, true).map(|archive| archive.received)
    }

    /// What is read of an archive that holds this, and says so.
    fn archived(scrap: &[u8], flush: FlushCompress) -> io::Result<Archive> {
        let packed = zlib(scrap, flush);
        let len = packed.len() as u64;
        read(&mut Cursor::new(packed), len, scrap.len() as u64, true)
    }

    /// Read a whole message as the session does, and say what it held.
    fn receive(message: &[u8]) -> (io::Result<Received>, usize) {
        let compressed = u32::from_be_bytes(message[12..16].try_into().unwrap());
        let uncompressed = u32::from_be_bytes(message[8..12].try_into().unwrap());
        let mut reader = Cursor::new(&message[16..]);
        let found = received(&mut reader, u64::from(compressed), u64::from(uncompressed));
        (found, reader.position() as usize)
    }

    #[test]
    fn a_text_is_sent_and_read_back_as_it_was() {
        let message = send_text("hello, there").expect("a message");
        assert_eq!(message[0], ARCHIVE);
        let (found, used) = receive(&message);
        assert_eq!(found.unwrap(), Received::Text("hello, there".into()));
        assert_eq!(used, message.len() - 16);
    }

    #[test]
    fn a_text_too_big_to_send_is_not_sent() {
        assert!(send_text(&"x".repeat(MOST_TEXT as usize)).is_some());
        assert!(send_text(&"x".repeat(MOST_TEXT as usize + 1)).is_none());
    }

    #[test]
    fn the_text_is_kept_from_an_archive_with_an_image() {
        let scrap = item(&[
            ("public.png", &vec![7; 3 << 20]),
            ("public.utf8-plain-text", b"kept"),
        ]);
        let found = archived(&scrap, FlushCompress::Finish).unwrap();
        assert_eq!(found.received, Received::Text("kept".into()));
    }

    #[test]
    fn utf16_text_is_kept_as_utf8() {
        let utf16: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain("é!".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let scrap = item(&[("public.utf16-plain-text", &utf16)]);
        let found = archived(&scrap, FlushCompress::Finish).unwrap();
        assert_eq!(found.received, Received::Text("é!".into()));
    }

    #[test]
    fn a_text_over_a_mebibyte_is_too_large_and_the_session_goes_on() {
        let big = vec![b'a'; MOST_TEXT as usize + 1];
        let scrap = item(&[("public.utf8-plain-text", &big), ("public.png", &[1, 2])]);
        let found = archived(&scrap, FlushCompress::Sync).unwrap();
        assert_eq!(found.received, Received::TooLarge);
    }

    #[test]
    fn nothing_is_kept_of_a_copy_that_is_marked_as_secret_wherever_the_mark_is() {
        let text: (&str, &[u8]) = ("public.utf8-plain-text", b"hunter2");
        let mark: (&str, &[u8]) = (SECRET, b"");
        let big = vec![b'a'; MOST_TEXT as usize + 1];
        let many = [("public.png", &[1][..]); MOST_LISTED + 1];
        for (case, scrap) in [
            ("before the text", item(&[mark, text])),
            ("after the text", item(&[text, mark])),
            ("with data", item(&[text, (SECRET, b"1")])),
            ("in an item before", [item(&[mark]), item(&[text])].concat()),
            ("in an item after", [item(&[text]), item(&[mark])].concat()),
            (
                "past what is listed",
                item(&[&[text][..], &many, &[mark]].concat()),
            ),
            ("before a text too large", item(&[mark, (text.0, &big)])),
            ("after a text too large", item(&[(text.0, &big), mark])),
        ] {
            let found = archived(&scrap, FlushCompress::Finish).unwrap();
            // Without what it held, as a failure goes to the log of the tests.
            assert!(found.received == Received::Secret, "{case}");
        }
        let like = item(&[("org.nspasteboard.TransientType", b""), text]);
        let found = archived(&like, FlushCompress::Finish).unwrap();
        assert_eq!(found.received, Received::Text("hunter2".into()));
    }

    fn picture(is_png: bool, data: &[u8]) -> Received {
        Received::Picture(Picture {
            is_png,
            data: data.to_vec(),
        })
    }

    #[test]
    fn an_archive_without_text_or_picture_has_nothing() {
        let scrap = item(&[("public.html", b"<b>")]);
        let found = archived(&scrap, FlushCompress::Finish).unwrap();
        assert_eq!(found.received, Received::Nothing);
    }

    #[test]
    fn a_copy_without_text_gives_its_picture_a_png_before_a_tiff() {
        let png: (&str, &[u8]) = (PNG, b"png");
        let tiff: (&str, &[u8]) = (TIFF, b"tiff");
        for (scrap, expected) in [
            (item(&[tiff, png]), picture(true, b"png")),
            (item(&[png, tiff]), picture(true, b"png")),
            (item(&[tiff]), picture(false, b"tiff")),
        ] {
            let found = archived(&scrap, FlushCompress::Finish).unwrap();
            assert_eq!(found.received, expected);
        }
    }

    #[test]
    fn a_picture_that_is_not_asked_for_is_not_kept() {
        let big = vec![0; MOST_PICTURE as usize + 1];
        for data in [&b"png"[..], &big] {
            let scrap = item(&[(PNG, data)]);
            let packed = zlib(&scrap, FlushCompress::Finish);
            let len = packed.len() as u64;
            let found = read(&mut Cursor::new(packed), len, scrap.len() as u64, false);
            assert_eq!(found.unwrap().received, Received::Nothing);
        }
    }

    #[test]
    fn text_goes_before_a_picture_and_a_secret_mark_before_both_in_any_order() {
        let text: (&str, &[u8]) = ("public.utf8-plain-text", b"words");
        let png: (&str, &[u8]) = (PNG, b"png");
        let mark: (&str, &[u8]) = (SECRET, b"");
        for scrap in [item(&[png, text]), item(&[text, png])] {
            let found = archived(&scrap, FlushCompress::Finish).unwrap();
            assert_eq!(found.received, Received::Text("words".into()));
        }
        for scrap in [item(&[mark, png]), item(&[png, mark])] {
            let found = archived(&scrap, FlushCompress::Finish).unwrap();
            assert_eq!(found.received, Received::Secret);
        }
    }

    #[test]
    fn a_picture_over_the_limit_is_left_out_and_one_is_sent_and_read_back() {
        let big = vec![0; MOST_PICTURE as usize + 1];
        let found = archived(&item(&[(PNG, &big)]), FlushCompress::Finish).unwrap();
        assert_eq!(found.received, Received::PictureTooLarge);
        assert!(send_picture(&big).is_none());
        let message = send_picture(b"a picture").expect("a message");
        assert_eq!(receive(&message).0.unwrap(), picture(true, b"a picture"));
    }

    #[test]
    fn a_sync_flushed_stream_without_its_end_is_read() {
        let scrap = item(&[("public.utf8-plain-text", b"sync")]);
        let found = archived(&scrap, FlushCompress::Sync).unwrap();
        assert_eq!(found.received, Received::Text("sync".into()));
    }

    #[test]
    fn a_bomb_is_read_only_as_far_as_the_archive_says() {
        // The stream unpacks to 64 MiB, but the archive claims 16 bytes.
        let bomb = zlib(&vec![0; 64 << 20], FlushCompress::Finish);
        let mut reader = Cursor::new(bomb.clone());
        let found = received(&mut reader, bomb.len() as u64, 16);
        assert_eq!(found.unwrap(), Received::Nothing);
        assert_eq!(
            reader.position(),
            bomb.len() as u64,
            "the body is read to its end"
        );
    }

    #[test]
    fn a_lying_length_or_a_truncated_scrap_is_an_error_and_the_body_is_read_to_its_end() {
        let scrap = item(&[("public.utf8-plain-text", b"text")]);
        let packed = zlib(&scrap, FlushCompress::Finish);
        let mut reader = Cursor::new(packed.clone());
        assert!(received(&mut reader, packed.len() as u64, scrap.len() as u64 + 9).is_err());

        let cut = &packed[..packed.len() / 2];
        let mut reader = Cursor::new(cut.to_vec());
        assert!(received(&mut reader, cut.len() as u64, scrap.len() as u64).is_err());
        assert_eq!(reader.position(), cut.len() as u64);
    }

    #[test]
    fn a_name_that_is_too_long_is_an_error() {
        let long = "n".repeat(MOST_NAME as usize + 1);
        let scrap = item(&[(&long, b"text")]);
        assert!(archived(&scrap, FlushCompress::Finish).is_err());
    }

    #[test]
    fn the_formats_and_sizes_are_listed_without_their_contents() {
        let scrap = item(&[
            ("public.png", &[1, 2, 3]),
            ("public.utf8-plain-text", b"hi"),
        ]);
        let archive = archived(&scrap, FlushCompress::Finish).unwrap();
        assert_eq!(
            archive.formats,
            [
                ("public.png".to_owned(), 3),
                ("public.utf8-plain-text".to_owned(), 2)
            ]
        );
        assert_eq!(archive.received, Received::Text("hi".into()));
    }

    #[test]
    fn auto_update_and_ask_have_the_mac_s_shape() {
        assert_eq!(auto_update(true), [0x15, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(auto_update(false), [0x15, 0, 0, 2, 0, 0, 0, 0]);
        assert_eq!(ask(0x0102_0304), [0x0b, 0, 0, 0, 1, 2, 3, 4]);
    }
}
