//! The Mac's files, as the fake Mac copies them. It answers in the order a real Mac
//! does. The layouts are written again here.

use std::collections::HashMap;
use std::io::Read as _;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use flate2::read::ZlibDecoder;
use flate2::{Compress, Compression, FlushCompress};

use crate::{Done, Seen, board};

/// The most copies to work on at once, both ways. A real Mac's copying quits with 143.
const MOST: usize = 4;
const CHUNK: usize = 60_000;
const ESCAPE: u32 = 0xff1b;

#[derive(Debug, Clone)]
pub struct Shelf {
    /// Each file with its path. A path that ends with a slash is a folder.
    pub files: Vec<(String, Vec<u8>)>,
    /// What the client drags when it moves the pointer with the button down, one after
    /// another. After the last of them there is nothing under the pointer.
    pub dragged: Vec<Vec<String>>,
    /// Hold the first announcement until the second drag, and the remaining
    /// replies until that drag ends. Preserve wire order throughout.
    pub overlap_drags: bool,
    /// The folder where the client lets files go. Without one the Mac takes none.
    pub lands: Option<String>,
    /// How each copy to the Mac ends.
    pub status: i16,
    /// Truncate the first upload acknowledgment or download status.
    pub short_upload: bool,
    pub short_download: bool,
    /// How long each part of a copy from the Mac takes.
    pub slow: Duration,
    /// The Mac says it sends this much more of each file than it does.
    pub missing: u64,
    /// It sends this after each file, and says that this much of it is a resource fork.
    pub more: (Vec<u8>, u64),
    /// Names for the files that go to the client, in place of those above.
    pub names: HashMap<String, String>,
}

impl Default for Shelf {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            dragged: Vec::new(),
            overlap_drags: false,
            lands: Some("/Users/alex/Desktop".into()),
            status: 0,
            short_upload: false,
            short_download: false,
            slow: Duration::ZERO,
            missing: 0,
            more: (Vec::new(), 0),
            names: HashMap::new(),
        }
    }
}

/// A copy to the Mac.
struct Copy {
    /// Index of this copy's current file in Seen, even if another copy starts.
    file: Option<usize>,
    /// The path so far, for each level.
    folders: Vec<String>,
    /// How much of the last file is still to come.
    left: u64,
    total: u64,
    came: u64,
}

pub struct Files {
    shelf: Shelf,
    answers: Sender<Vec<u8>>,
    /// The drag from the client, until it lets go.
    drag: Option<u32>,
    /// The client was told of what it drags, until that ends.
    told: bool,
    /// The button went down since the last drag.
    fresh: bool,
    delayed: Vec<Vec<u8>>,
    copies: HashMap<u32, Copy>,
    /// The copies to the client that go on.
    sending: Arc<Mutex<Vec<u32>>>,
}

impl Files {
    pub fn new(shelf: &Shelf, answers: Sender<Vec<u8>>) -> Self {
        Self {
            shelf: shelf.clone(),
            answers,
            drag: None,
            told: false,
            fresh: false,
            delayed: Vec::new(),
            copies: HashMap::new(),
            sending: Arc::default(),
        }
    }

    /// Take a message about files. False if it is about something else.
    pub fn take(&mut self, message: &[u8], seen: &mut Seen) -> bool {
        match message[0] {
            0x20 => {
                self.drag = Some(long(&message[4..]));
                seen.drags.push(names(message));
            }
            0x22 => {
                assert_eq!(long(&message[2..]) as usize, message.len() - 6);
                assert_eq!(message[6..8], [0, 1], "the version of a copy");
                let (command, id) = (short(&message[8..]), long(&message[10..]));
                self.copy(command, id, &message[14..], seen);
                let open = self.copies.len() + self.sending.lock().unwrap().len();
                assert!(open <= MOST, "{open} copies at once");
                seen.most_copies = seen.most_copies.max(open);
            }
            _ => return false,
        }
        true
    }

    /// The client did this with the pointer.
    pub fn did(&mut self, done: Option<&Done>, seen: &mut Seen) {
        match done {
            Some(Done::Buttons(1, _, _)) => self.fresh = true,
            Some(Done::Drag(1, _)) if self.drag.is_none() && self.fresh => {
                self.fresh = false;
                if !self.shelf.dragged.is_empty() {
                    self.told = true;
                    let paths = self.shelf.dragged.remove(0);
                    let offer = self.dragged(&paths);
                    if self.shelf.overlap_drags {
                        if !self.delayed.is_empty() {
                            let first = self.delayed.remove(0);
                            self.answer(first);
                            self.shelf.overlap_drags = false;
                        }
                        self.delayed.push(offer);
                    } else {
                        self.answer(offer);
                    }
                }
            }
            // The key ends the drag, and nothing is let go.
            Some(Done::Key(ESCAPE, true)) => self.drag_ends(),
            Some(Done::Buttons(0, _, _)) => {
                seen.let_go += usize::from(self.told);
                self.drag_ends();
                let Some(handle) = self.drag.take() else {
                    return;
                };
                seen.dropped += 1;
                if let Some(folder) = &self.shelf.lands {
                    let mut message = vec![0x1e, 0, 0, 0];
                    message.extend(handle.to_be_bytes());
                    put(&mut message, folder.as_bytes());
                    self.answer(message);
                }
            }
            _ => {}
        }
    }

    fn drag_ends(&mut self) {
        if std::mem::take(&mut self.told) {
            if self.shelf.overlap_drags {
                self.delayed.push(self.dragged(&[]));
                return;
            }
            for message in std::mem::take(&mut self.delayed) {
                self.answer(message);
            }
            self.answer(self.dragged(&[]));
        }
    }

    fn answer(&self, message: Vec<u8>) {
        // The client may have left.
        let _ = self.answers.send(message);
    }

    fn dragged(&self, paths: &[String]) -> Vec<u8> {
        let mut scrap = Vec::new();
        for path in paths {
            let url = format!("file://{}", path.replace('%', "%25").replace(' ', "%20"));
            scrap.extend(board::item(&[("public.file-url", url.as_bytes())]));
        }
        let packed = pack(&mut Compress::new(Compression::default(), true), &scrap);
        let mut message = vec![0x20, 0, 0, 0, 0, 0, 0, 1];
        message.extend((scrap.len() as u32).to_be_bytes());
        put(&mut message, &packed);
        message
    }

    fn copy(&mut self, command: u16, id: u32, body: &[u8], seen: &mut Seen) {
        match command {
            1 => {
                assert_eq!(body[..6], [0, 0, 0, 1, 0, 0]);
                self.send(id, &path(&body[6..]));
            }
            2 => {
                let copy = Copy {
                    file: None,
                    folders: vec![path(&body[6..])],
                    left: 0,
                    total: 0,
                    came: 0,
                };
                assert!(self.copies.insert(id, copy).is_none(), "a copy twice");
            }
            5 => {
                seen.stops.push(id);
                self.copies.remove(&id);
                self.sending.lock().unwrap().retain(|&one| one != id);
            }
            0x64 => self.copies.get_mut(&id).unwrap().total = wide(&body[16..]),
            0x65 => {
                let copy = self.copies.get_mut(&id).unwrap();
                assert_eq!(copy.left, 0, "a file before the end of the last");
                let level = usize::from(short(&body[92..]));
                let len = usize::from(short(&body[100..]));
                let name = std::str::from_utf8(&body[104..104 + len]).unwrap();
                assert_eq!(body[104 + len..], [0]);
                copy.folders.truncate(level + 1);
                let mut path = format!("{}/{name}", copy.folders[level]);
                match body[0] {
                    1 => copy.left = wide(&body[42..]),
                    2 => {
                        copy.folders.push(path.clone());
                        path.push('/');
                    }
                    kind => panic!("an item of kind {kind}"),
                }
                copy.file = Some(seen.files.len());
                seen.files.push((path, Vec::new()));
            }
            0x66 => {
                let copy = self.copies.get_mut(&id).unwrap();
                assert_eq!(long(body) as usize, body.len() - 4);
                copy.left -= (body.len() - 4) as u64;
                copy.came += (body.len() - 4) as u64;
                seen.files[copy.file.expect("data follows an item")]
                    .1
                    .extend(&body[4..]);
            }
            0x68 => {
                let copy = self.copies.remove(&id).unwrap();
                assert_eq!(copy.left, 0, "the end before that of a file");
                // A file that cannot be read is left out. A real Mac takes that.
                assert!(copy.came <= copy.total);
                let status = self.shelf.status.to_be_bytes();
                let short = std::mem::take(&mut self.shelf.short_upload);
                self.answer(part(0xc8, id, if short { &status[..1] } else { &status }));
            }
            command => panic!("a copy of command {command:#x}"),
        }
    }

    /// Send what is at this path, on a thread of its own.
    fn send(&mut self, id: u32, path: &str) {
        let root = path.rsplit_once('/').expect("a whole path").0.len() + 1;
        let inside = format!("{path}/");
        let items: Vec<_> = self
            .shelf
            .files
            .iter()
            .filter(|(one, _)| one == path || one.starts_with(&inside))
            .map(|(one, bytes)| {
                let one = &one[root..];
                let level = one.trim_end_matches('/').matches('/').count();
                let name = one.trim_end_matches('/').rsplit('/').next().unwrap();
                let name = self.shelf.names.get(name).map_or(name, String::as_str);
                let mut item = vec![if one.ends_with('/') { 2 } else { 1 }, 0];
                item.extend([0; 32]);
                item.extend(self.shelf.more.1.to_be_bytes());
                let claim = match one.ends_with('/') {
                    true => 0,
                    false => bytes.len() as u64 + self.shelf.missing,
                };
                item.extend(claim.to_be_bytes());
                item.extend([0; 8]);
                item.extend(3_800_000_000u64.to_be_bytes());
                item.extend([0; 26]);
                item.extend((level as u16).to_be_bytes());
                item.extend([0; 6]);
                item.extend((name.len() as u16).to_be_bytes());
                item.extend([0; 2]);
                item.extend(name.as_bytes());
                item.push(0);
                let more = match one.ends_with('/') {
                    true => &[][..],
                    false => &self.shelf.more.0,
                };
                (item, [bytes, more].concat())
            })
            .collect();
        let short = std::mem::take(&mut self.shelf.short_download);
        let end = move |status: i32| {
            let status = status.to_le_bytes();
            part(0x68, id, if short { &status[..2] } else { &status })
        };
        if items.is_empty() {
            return self.answer(end(-43));
        }
        self.sending.lock().unwrap().push(id);
        let (answers, sending) = (self.answers.clone(), Arc::clone(&self.sending));
        let slow = self.shelf.slow;
        thread::spawn(move || {
            let total: usize = items.iter().map(|(_, bytes)| bytes.len()).sum();
            let mut summary = vec![0; 8];
            summary.extend((total as u64).to_be_bytes());
            summary.extend([0; 28]);
            let mut deflate = Compress::new(Compression::default(), true);
            let _ = answers.send(part(0x64, id, &summary));
            for (number, (item, bytes)) in items.into_iter().enumerate() {
                let _ = answers.send(part(0x65, id, &item));
                for chunk in bytes.chunks(CHUNK) {
                    if !sending.lock().unwrap().contains(&id) {
                        return;
                    }
                    thread::sleep(slow);
                    let mut body = Vec::new();
                    // Both ways, as the Mac chooses.
                    let command = if number % 2 == 0 {
                        put(&mut body, chunk);
                        0x66
                    } else {
                        body.extend([0, 1]);
                        body.extend((chunk.len() as u32).to_be_bytes());
                        put(&mut body, &pack(&mut deflate, chunk));
                        0x67
                    };
                    let _ = answers.send(part(command, id, &body));
                }
            }
            sending.lock().unwrap().retain(|&one| one != id);
            let _ = answers.send(end(0));
        });
    }
}

fn part(command: u16, id: u32, body: &[u8]) -> Vec<u8> {
    let mut message = vec![0x22, 0];
    message.extend((body.len() as u32 + 8).to_be_bytes());
    message.extend([0, 1]);
    message.extend(command.to_be_bytes());
    message.extend(id.to_be_bytes());
    message.extend(body);
    message
}

/// The names at the ends of the URLs that a drag from the client has.
fn names(message: &[u8]) -> Vec<String> {
    let mut scrap = vec![0; long(&message[8..]) as usize];
    ZlibDecoder::new(&message[16..])
        .read_exact(&mut scrap)
        .expect("a drag");
    let mut names = Vec::new();
    let mut rest = &scrap[..];
    while !rest.is_empty() {
        assert_eq!(number(&mut rest), 1, "one flavor");
        assert_eq!(counted(&mut rest), b"public.file-url");
        number(&mut rest);
        for _ in 0..number(&mut rest) * 2 {
            counted(&mut rest);
        }
        let url = String::from_utf8(counted(&mut rest).to_vec()).unwrap();
        names.push(url.rsplit('/').next().unwrap().to_owned());
    }
    names
}

fn number(rest: &mut &[u8]) -> u32 {
    long(rest.split_off(..4).expect("a whole drag"))
}

fn counted<'a>(rest: &mut &'a [u8]) -> &'a [u8] {
    let len = number(rest) as usize;
    rest.split_off(..len).expect("a whole drag")
}

pub(crate) fn pack(deflate: &mut Compress, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 64 + 1024);
    deflate
        .compress_vec(bytes, &mut out, FlushCompress::Sync)
        .expect("deflate");
    out
}

fn path(body: &[u8]) -> String {
    let len = long(body) as usize;
    assert_eq!(body[4 + len..], [0]);
    String::from_utf8(body[4..4 + len].to_vec()).unwrap()
}

fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_be_bytes());
    out.extend(bytes);
}

fn short(bytes: &[u8]) -> u16 {
    u16::from_be_bytes(bytes[..2].try_into().unwrap())
}

fn long(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

fn wide(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes[..8].try_into().unwrap())
}

#[test]
fn interleaved_uploads_write_to_their_own_files() {
    let (tell, _) = std::sync::mpsc::channel();
    let mut mac = Files::new(&Shelf::default(), tell);
    let mut seen = Seen::default();
    for (id, name) in [(1, b'a'), (2, b'b')] {
        let mut folder = vec![0; 6];
        put(&mut folder, b"/T");
        folder.push(0);
        mac.copy(2, id, &folder, &mut seen);
        let mut item = vec![0; 104];
        item[0] = 1;
        item[49] = 2;
        item[101] = 1;
        item.extend([name, 0]);
        mac.copy(0x65, id, &item, &mut seen);
    }
    for (id, byte) in [(1, 4), (2, 7), (1, 5), (2, 8)] {
        mac.copy(0x66, id, &[0, 0, 0, 1, byte], &mut seen);
    }
    assert_eq!(
        seen.files,
        [("/T/a".into(), vec![4, 5]), ("/T/b".into(), vec![7, 8])]
    );
}
