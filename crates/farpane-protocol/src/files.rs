//! Files over the Screen Sharing connection, as a drag between the two computers
//! copies them. Everything is big-endian unless it says otherwise.
//!
//! The layouts come from rootshell-vnc (`AppleFileTransferProtocol.swift` at
//! `3d960bc`), which is under the MIT license. `THIRD_PARTY_NOTICES.md` has it.

use std::fmt;
use std::io::{self, Read};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::ZlibDecoder;

use crate::wire::{Fields, flushed, prefixed, put, put_u32, read_array};
use crate::{Error, Result};

/// The Mac's folder that a drag was dropped into.
pub const DROPPED: u8 = 0x1e;
/// Begins a drag on the Mac. From the Mac: what is being dragged there.
pub const DRAG: u8 = 0x20;
/// A part of a copy, either way.
pub const COPY: u8 = 0x22;

/// The most bytes of a file in one message. Each of this side's messages then fits
/// one encrypted record.
pub const MOST_DATA: usize = 32 << 10;
/// The most that one message about a copy may hold. The Mac ends the session above it.
const MOST_COPY: u32 = 1 << 20;
/// The most that data may unpack to, for each message.
const MOST_UNPACKED: u32 = MOST_COPY * 4;
const MOST_PATH: u32 = 64 << 10;
/// The most a path may have for a download.
const MOST_ASKED: usize = 1279;
const MOST_DRAG: u32 = 16 << 20;
const MOST_FLAVORS: u32 = 4096;
const ITEM_LEN: usize = 104;
/// From 1904, where the Mac's time starts, to 1970.
const MAC_EPOCH: Duration = Duration::from_secs(2_082_844_800);
const FILE_URL: &[u8] = b"public.file-url";

const START_DOWNLOAD: u16 = 1;
const START_UPLOAD: u16 = 2;
const STOP: u16 = 5;
const SUMMARY: u16 = 0x64;
const ITEM: u16 = 0x65;
const DATA: u16 = 0x66;
const PACKED_DATA: u16 = 0x67;
const END: u16 = 0x68;
const COMPLETED: u16 = 0xc8;
const PROGRESS: u16 = 0x12c;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    /// A symbolic link.
    Link,
}

/// A file or folder of a copy. The bytes of a file follow it, and then those of its
/// resource fork.
#[derive(Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    pub name: String,
    /// How deep it is below the item that is copied.
    pub level: u16,
    pub len: u64,
    pub resource_len: u64,
    pub modified: Option<SystemTime>,
}

impl fmt::Debug for Item {
    /// Without the name, which must not reach a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} of {} bytes", self.kind, self.len)
    }
}

/// What the Mac says about one copy.
#[derive(Clone, PartialEq)]
pub enum Said {
    /// How many bytes are to come.
    Total(u64),
    Item(Item),
    Data(Vec<u8>),
    /// A part of one zlib stream that goes through the whole copy, and how much it
    /// unpacks to.
    Packed(Vec<u8>, usize),
    /// All of a download has come, unless this is not 0.
    End(i32),
    /// More of an upload is written. The Mac says which part, which nothing here needs.
    Progress,
    /// An upload is done, unless this is not 0.
    Completed(i16),
    /// Something about it that cannot be read, so nothing of it can be relied on.
    Unreadable,
}

impl Said {
    /// How much of the memory it takes.
    pub fn weight(&self) -> usize {
        match self {
            Self::Data(bytes) | Self::Packed(bytes, _) => bytes.len(),
            _ => 0,
        }
    }
}

impl fmt::Debug for Said {
    /// Without names and contents, which must not reach a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Total(bytes) => write!(f, "Total({bytes})"),
            Self::Unreadable => f.write_str("Unreadable"),
            Self::Item(item) => write!(f, "Item({item:?})"),
            Self::Data(bytes) => write!(f, "Data({} bytes)", bytes.len()),
            Self::Packed(bytes, len) => write!(f, "Packed({} of {len} bytes)", bytes.len()),
            Self::End(status) => write!(f, "End({status})"),
            Self::Progress => f.write_str("Progress"),
            Self::Completed(status) => write!(f, "Completed({status})"),
        }
    }
}

/// Begins a drag of files with these names at the Mac's pointer. The button has to go
/// down after it. The Mac needs a URL for each and uses only the name at its end, so
/// it is not told where they are here.
pub fn drag_in(handle: u32, names: &[String]) -> Option<Vec<u8>> {
    let mut scrap = Vec::new();
    for name in names {
        let url = format!("file:///Farpane/{}", escaped(name));
        // One item with one flavor: its name, its flags and one tag, then the data.
        put_u32(&mut scrap, 1);
        put(&mut scrap, FILE_URL);
        put_u32(&mut scrap, 0);
        put_u32(&mut scrap, 1);
        put(&mut scrap, b"com.apple.ostype");
        put(&mut scrap, b"furl");
        put(&mut scrap, url.as_bytes());
    }
    if scrap.len() > MOST_DRAG as usize {
        return None;
    }
    let packed = flushed(&scrap, Compression::default())?;
    let mut message = vec![DRAG, 0, 0, 0];
    put_u32(&mut message, handle);
    put_u32(&mut message, scrap.len() as u32);
    put(&mut message, &packed);
    Some(message)
}

/// Asks for the file or folder at this path. `None` if the path is too long.
pub fn download(copy: u32, path: &str) -> Option<Vec<u8>> {
    if path.len() > MOST_ASKED {
        return None;
    }
    // Now, and not paused.
    let mut body = vec![0, 0, 0, 1, 0, 0];
    put(&mut body, path.as_bytes());
    body.push(0);
    Some(part(START_DOWNLOAD, copy, &body))
}

/// Begins a copy into this folder of the Mac.
pub fn upload(copy: u32, folder: &str) -> Vec<u8> {
    let mut body = vec![0; 6];
    put(&mut body, folder.as_bytes());
    body.push(0);
    part(START_UPLOAD, copy, &body)
}

/// How much an upload has.
pub fn total(copy: u32, bytes: u64, files: u64, folders: u64) -> Vec<u8> {
    let mut body = vec![0; 8];
    for number in [bytes, bytes, files, files, folders] {
        body.extend_from_slice(&number.to_be_bytes());
    }
    put_u32(&mut body, 0);
    part(SUMMARY, copy, &body)
}

/// A file or folder of an upload. `None` if its name is too long.
pub fn item(copy: u32, item: &Item) -> Option<Vec<u8>> {
    // The Mac's catalog writes the one for the other.
    let name = item.name.replace(':', "/");
    let name_len = u16::try_from(name.len()).ok()?;
    // The Mac gives it these rights, so without them nobody could open it there.
    let (kind, flags, rights, len) = match item.kind {
        Kind::File => (1, 0u16, 0o100_644u16, item.len),
        Kind::Folder => (2, 0x10, 0o040_755, 0),
        Kind::Link => return None,
    };
    let mut body = vec![kind, 0];
    body.extend_from_slice(&[0; 32]);
    body.extend_from_slice(&0u64.to_be_bytes());
    body.extend_from_slice(&len.to_be_bytes());
    let modified = mac_time(item.modified);
    for time in [modified, modified, modified, modified, [0; 8]] {
        body.extend_from_slice(&time);
    }
    for number in [flags, item.level, rights, 0, 0, name_len, 0] {
        body.extend_from_slice(&number.to_be_bytes());
    }
    debug_assert_eq!(body.len(), ITEM_LEN);
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    Some(part(ITEM, copy, &body))
}

/// The next bytes of the file, at most [`MOST_DATA`].
pub fn data(copy: u32, bytes: &[u8]) -> Vec<u8> {
    part(DATA, copy, &prefixed(bytes))
}

/// All of an upload was sent.
pub fn end(copy: u32) -> Vec<u8> {
    part(END, copy, &[])
}

/// Ends a copy before it is done.
pub fn stop(copy: u32) -> Vec<u8> {
    part(STOP, copy, &[])
}

fn part(command: u16, copy: u32, body: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(14 + body.len());
    message.extend_from_slice(&[COPY, 0]);
    put_u32(&mut message, 8 + body.len() as u32);
    message.extend_from_slice(&1u16.to_be_bytes());
    message.extend_from_slice(&command.to_be_bytes());
    put_u32(&mut message, copy);
    message.extend_from_slice(body);
    message
}

/// The rest of [`DROPPED`]: the handle of the drag, and the folder.
pub fn read_dropped(reader: &mut impl Read) -> io::Result<(u32, String)> {
    let head: [u8; 11] = read_array(reader)?;
    let (handle, len) = (u32_at(&head, 3), u32_at(&head, 7));
    if len > MOST_PATH {
        return Err(malformed(format!("a folder's path of {len} bytes")));
    }
    let path = bytes(reader, len)?;
    Ok((handle, String::from_utf8_lossy(&path).into_owned()))
}

/// The rest of [`DRAG`] from the Mac: the paths of what is being dragged there. One
/// that cannot be read has none, and the session goes on. Its number tells nothing, as
/// the Mac always writes 1.
pub fn read_drag(reader: &mut impl Read) -> io::Result<Vec<String>> {
    let head: [u8; 15] = read_array(reader)?;
    let (plain, packed) = (u32_at(&head, 7), u32_at(&head, 11));
    if plain > MOST_DRAG || packed > MOST_DRAG {
        return Err(malformed(format!("a drag of {plain} bytes")));
    }
    let packed = bytes(reader, packed)?;
    let mut scrap = Vec::new();
    // It does not end with the stream, so the last read can fail after all has come.
    let _ = ZlibDecoder::new(&packed[..])
        .take(u64::from(plain) + 1)
        .read_to_end(&mut scrap);
    // One that is cut short, or longer than it says, names nothing.
    match scrap.len() == plain as usize {
        true => Ok(dragged(&scrap)),
        false => Ok(Vec::new()),
    }
}

fn dragged(scrap: &[u8]) -> Vec<String> {
    let mut paths = Vec::new();
    let mut fields = Fields::new(scrap);
    let mut read = || -> Result<()> {
        loop {
            let flavors = few(fields.u32()?)?;
            for _ in 0..flavors {
                let name = fields.counted()?;
                fields.u32()?;
                for _ in 0..few(fields.u32()?)? * 2 {
                    fields.counted()?;
                }
                let data = fields.counted()?;
                if name == FILE_URL {
                    paths.extend(path_of(data));
                }
            }
        }
    };
    // It ends where nothing is left.
    let _ = read();
    paths
}

fn few(count: u32) -> Result<u32> {
    match count <= MOST_FLAVORS {
        true => Ok(count),
        false => Err(Error::malformed("too many parts in a drag")),
    }
}

/// The path of a file URL.
fn path_of(url: &[u8]) -> Option<String> {
    let rest = url.strip_prefix(b"file://")?;
    let path = &rest[rest.iter().position(|&byte| byte == b'/')?..];
    let mut out = Vec::with_capacity(path.len());
    let mut at = 0;
    while let Some(&byte) = path.get(at) {
        let code = path.get(at + 1..at + 3).filter(|_| byte == b'%');
        let code = code.and_then(|two| std::str::from_utf8(two).ok());
        match code.and_then(|two| u8::from_str_radix(two, 16).ok()) {
            Some(code) => {
                out.push(code);
                at += 3;
            }
            None => {
                out.push(byte);
                at += 1;
            }
        }
    }
    let path = String::from_utf8(out).ok()?;
    (path.len() > 1 && !path.contains('\0')).then_some(path)
}

fn escaped(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for &byte in name.as_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte.into());
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The rest of [`COPY`]: which copy it is about, and what it says. One of a kind that is
/// not known says nothing. The session goes on after any of them.
pub fn read_copy(reader: &mut impl Read) -> io::Result<(u32, Option<Said>)> {
    let head: [u8; 5] = read_array(reader)?;
    let len = u32_at(&head, 1);
    if !(8..=MOST_COPY).contains(&len) {
        return Err(malformed(format!("a part of a copy of {len} bytes")));
    }
    let message = bytes(reader, len)?;
    let (head, body) = message.split_at(8);
    let command = u16::from_be_bytes([head[2], head[3]]);
    let said = said(command, Fields::new(body)).unwrap_or(Some(Said::Unreadable));
    Ok((u32_at(head, 4), said))
}

fn said(command: u16, mut fields: Fields) -> Result<Option<Said>> {
    Ok(Some(match command {
        SUMMARY => {
            fields.u64()?;
            Said::Total(fields.u64()?)
        }
        ITEM => match read_item(fields)? {
            Some(item) => Said::Item(item),
            None => return Ok(None),
        },
        DATA => Said::Data(fields.counted()?.to_vec()),
        PACKED_DATA => {
            fields.u16()?;
            let plain = fields.u32()?;
            if plain > MOST_UNPACKED {
                return Err(Error::malformed("too much data in one part of a copy"));
            }
            Said::Packed(fields.counted()?.to_vec(), plain as usize)
        }
        // The Mac writes this in its own order.
        END => Said::End(match fields.rest() {
            [] => 0, // An omitted status is allowed, a partial one is not.
            [a, b, c, d, ..] => i32::from_le_bytes([*a, *b, *c, *d]),
            _ => return Err(Error::malformed("incomplete file status")),
        }),
        PROGRESS => {
            fields.u64()?;
            Said::Progress
        }
        COMPLETED => Said::Completed(fields.u16()? as i16),
        _ => return Ok(None),
    }))
}

fn read_item(mut fields: Fields) -> Result<Option<Item>> {
    let kind = match fields.u8()? {
        1 => Kind::File,
        2 => Kind::Folder,
        3 => Kind::Link,
        _ => return Ok(None),
    };
    fields.take(33)?;
    let (resource_len, len) = (fields.u64()?, fields.u64()?);
    fields.u64()?;
    let modified = from_mac_time(fields.take(8)?);
    fields.take(26)?;
    let level = fields.u16()?;
    fields.take(6)?;
    let name_len = fields.u16()?;
    fields.u16()?;
    let name = String::from_utf8_lossy(fields.take(name_len.into())?).replace('/', ":");
    let sizes = if kind == Kind::File {
        (len, resource_len)
    } else {
        (0, 0)
    };
    Ok(Some(Item {
        kind,
        name,
        level,
        len: sizes.0,
        resource_len: sizes.1,
        modified,
    }))
}

/// Seconds in 48 bits, then the fraction in 16. All of it is 0 for no time.
fn mac_time(time: Option<SystemTime>) -> [u8; 8] {
    let since = time.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    let bits = since.map_or(0, |since| (since + MAC_EPOCH).as_secs() << 16);
    bits.to_be_bytes()
}

fn from_mac_time(bytes: &[u8]) -> Option<SystemTime> {
    let bits = u64::from_be_bytes(bytes.try_into().ok()?);
    let since = Duration::from_secs(bits >> 16).checked_sub(MAC_EPOCH)?;
    UNIX_EPOCH.checked_add(since)
}

fn bytes(reader: &mut impl Read, len: u32) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; len as usize];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn malformed(what: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, Error::malformed(what))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 November 2026, which is 0xE7180F00 seconds after 1904.
    fn date() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_794_268_800)
    }

    fn file(name: &str) -> Item {
        Item {
            kind: Kind::File,
            name: name.into(),
            level: 0,
            len: 5,
            resource_len: 0,
            modified: Some(date()),
        }
    }

    fn read(message: &[u8]) -> (u32, Option<Said>) {
        let mut rest = &message[1..];
        let read = read_copy(&mut rest).unwrap();
        assert!(rest.is_empty());
        read
    }

    // The bytes in these are those of rootshell-vnc's own tests.

    #[test]
    fn a_copy_starts_as_the_mac_expects() {
        let head = |len, command, rest: &[u8]| {
            [&[0x22, 0, 0, 0, 0, len, 0, 1, 0, command, 0, 0, 0, 1], rest].concat()
        };
        let path = b"/Users/x/Desktop";
        assert_eq!(
            upload(1, "/Users/x/Desktop"),
            [
                &head(0x23, 2, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10])[..],
                path,
                &[0]
            ]
            .concat()
        );
        let path = b"/Users/x/Desktop/a.txt";
        assert_eq!(
            download(1, "/Users/x/Desktop/a.txt").unwrap(),
            [
                &head(0x29, 1, &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0x16])[..],
                path,
                &[0]
            ]
            .concat()
        );
        assert_eq!(download(1, &"x".repeat(1280)), None);
        assert_eq!(data(1, b"hello"), head(0x11, 0x66, b"\0\0\0\x05hello"));
        assert_eq!(end(1), head(8, 0x68, &[]));
        assert_eq!(stop(7), [0x22, 0, 0, 0, 0, 8, 0, 1, 0, 5, 0, 0, 0, 7]);
        let total = total(1, 5, 1, 0);
        assert_eq!(
            (total.len(), &total[..6]),
            (66, &[0x22, 0, 0, 0, 0, 0x3c][..])
        );
        assert_eq!(read(&total), (1, Some(Said::Total(5))));
    }

    #[test]
    fn an_item_is_laid_out_as_the_mac_expects() {
        let message = item(1, &file("a.txt")).unwrap();
        assert_eq!(
            message[..14],
            [0x22, 0, 0, 0, 0, 0x76, 0, 1, 0, 0x65, 0, 0, 0, 1]
        );
        let body = &message[14..];
        assert_eq!((body.len(), body[0]), (104 + 6, 1));
        assert_eq!(
            body[34..50],
            [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5]
        );
        for at in [50, 58, 66, 74] {
            assert_eq!(body[at..at + 8], [0, 0, 0xe7, 0x18, 0x0f, 0, 0, 0]);
        }
        assert_eq!(body[82..90], [0; 8]);
        assert_eq!(body[90..96], [0, 0, 0, 0, 0x81, 0xa4]);
        assert_eq!(body[100..104], [0, 5, 0, 0]);
        assert_eq!(&body[104..], b"a.txt\0");

        let folder = Item {
            kind: Kind::Folder,
            level: 1,
            ..file("a:b")
        };
        let message = item(2, &folder).unwrap();
        let body = &message[14..];
        assert_eq!(
            (body[0], &body[90..96]),
            (2, &[0, 0x10, 0, 1, 0x41, 0xed][..])
        );
        assert_eq!(&body[104..], b"a/b\0");
    }

    #[test]
    fn what_the_mac_says_is_read() {
        let sent = item(3, &file("a:b.txt")).unwrap();
        assert_eq!(read(&sent), (3, Some(Said::Item(file("a:b.txt")))));
        assert_eq!(
            read(&data(3, b"hello")),
            (3, Some(Said::Data(b"hello".into())))
        );
        let part = |body: &[u8]| {
            let len = (body.len() as u32).to_be_bytes();
            [&[0x22, 0], &len[..], body].concat()
        };
        let end = part(&[0, 1, 0, 0x68, 0, 0, 0, 3, 0xd5, 0xff, 0xff, 0xff]);
        assert_eq!(read(&end), (3, Some(Said::End(-43))));
        let body = [0, 1, 0, 0x68, 0, 0, 0, 3, 0, 0, 0, 0];
        assert_eq!(read(&part(&body[..8])), (3, Some(Said::End(0))));
        for bytes in 1..4 {
            assert_eq!(read(&part(&body[..8 + bytes])), (3, Some(Said::Unreadable)));
        }
        assert_eq!(read(&part(&body)), (3, Some(Said::End(0))));
        let half = [&[0, 1, 1, 0x2c, 0, 0, 0, 1], &0.5f64.to_be_bytes()[..]].concat();
        assert_eq!(read(&part(&half)), (1, Some(Said::Progress)));
        let done = [&[0, 1, 0, 0xc8, 0, 0, 0, 1, 0, 0, 0, 5][..], b"a.txt\0"].concat();
        assert_eq!(read(&part(&done)), (1, Some(Said::Completed(0))));
        assert_eq!(read(&part(&[0, 1, 9, 9, 0, 0, 0, 4])), (4, None));
        // One that is known, but cut short.
        assert_eq!(
            read(&part(&[0, 1, 0, 0x66, 0, 0, 0, 4, 0, 0, 0, 9, 1])),
            (4, Some(Said::Unreadable))
        );
    }

    #[test]
    fn a_part_of_no_possible_length_ends_the_session() {
        for len in [[0, 0x20, 0, 0], [0, 0, 0, 4]] {
            let message = [&[0], &len[..]].concat();
            assert!(read_copy(&mut &message[..]).is_err());
        }
    }

    #[test]
    fn a_drag_has_the_same_form_both_ways() {
        let names = ["Zoë 50%.txt".to_owned(), "b".to_owned()];
        let message = drag_in(9, &names).unwrap();
        assert_eq!(message[..8], [0x20, 0, 0, 0, 0, 0, 0, 9]);
        let paths = read_drag(&mut &message[1..]).unwrap();
        assert_eq!(paths, ["/Farpane/Zoë 50%.txt", "/Farpane/b"]);
        let dropped = [&[0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 5][..], b"/tmp/"].concat();
        assert_eq!(
            read_dropped(&mut &dropped[..]).unwrap(),
            (9, "/tmp/".into())
        );
    }

    #[test]
    fn a_drag_that_makes_no_sense_has_no_files() {
        assert_eq!(dragged(&[]), Vec::<String>::new());
        assert_eq!(dragged(&[0xff; 40]), Vec::<String>::new());
        for url in [
            "http://a/b",
            "file://",
            "file:///",
            "file:///a%00b",
            "file:///%ff",
        ] {
            assert_eq!(path_of(url.as_bytes()), None, "{url}");
        }
        assert_eq!(path_of(b"file://localhost/a%2").as_deref(), Some("/a%2"));
    }

    #[test]
    fn names_and_contents_stay_out_of_the_log() {
        let said = [Said::Item(file("secret")), Said::Data(b"secret".into())];
        assert_eq!(
            format!("{said:?}"),
            "[Item(File of 5 bytes), Data(6 bytes)]"
        );
    }
}
