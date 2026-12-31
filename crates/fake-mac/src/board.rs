//! The Mac's clipboard as the fake Mac keeps it, and the archives it answers
//! with. The answers come in the ways a real Mac may send them, and in the ways
//! that must not end a session.

use farpane_protocol::pasteboard::ARCHIVE;
use flate2::{Compress, Compression, FlushCompress};

/// How the answer to a request is made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Answer {
    /// The text, in a stream that ends.
    #[default]
    Finished,
    /// The text, in a stream that only flushes.
    Synced,
    /// The text beside an image of 3 MiB.
    WithImage,
    /// The text, with a mark in an item after it that says it is secret, as password
    /// managers add.
    Secret,
    /// A stream of 64 MiB that the archive says is 16 bytes long.
    Bomb,
    /// An archive that says it is 9 bytes longer than it is.
    LyingLength,
    /// An archive cut in half.
    Cut,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Board {
    /// What the Mac's clipboard holds.
    pub text: Option<String>,
    /// A picture there, and what it is called, such as `public.png`. An answer with
    /// neither an image nor a mistake of its own has it before the text.
    pub picture: Option<(&'static str, Vec<u8>)>,
    /// Whether the Mac reports a change once the picture has come.
    pub changed: bool,
    pub answer: Answer,
}

impl Board {
    /// The archive that answers a request with this id.
    pub fn archive(&self, id: u32) -> Vec<u8> {
        let text = self.text.clone().unwrap_or_default();
        let (scrap, packed, claim) = match self.answer {
            Answer::Finished => {
                let mut flavors = Vec::new();
                if let Some((name, data)) = &self.picture {
                    flavors.push((*name, data.as_slice()));
                }
                if self.text.is_some() {
                    flavors.push(("public.utf8-plain-text", text.as_bytes()));
                }
                let scrap = item(&flavors);
                (scrap.clone(), zlib(&scrap, FlushCompress::Finish), None)
            }
            Answer::Synced => {
                let scrap = item(&[("public.utf8-plain-text", text.as_bytes())]);
                (scrap.clone(), zlib(&scrap, FlushCompress::Sync), None)
            }
            Answer::WithImage => {
                let scrap = item(&[
                    ("public.png", &vec![7; 3 << 20]),
                    ("public.utf8-plain-text", text.as_bytes()),
                ]);
                (scrap.clone(), zlib(&scrap, FlushCompress::Finish), None)
            }
            Answer::Secret => {
                let mut flavors = vec![("public.utf8-plain-text", text.as_bytes())];
                if let Some((name, data)) = &self.picture {
                    flavors.push((*name, data.as_slice()));
                }
                let mut scrap = item(&flavors);
                scrap.extend(item(&[("org.nspasteboard.ConcealedType", b"")]));
                (scrap.clone(), zlib(&scrap, FlushCompress::Finish), None)
            }
            Answer::Bomb => {
                let bomb = zlib(&vec![0; 64 << 20], FlushCompress::Finish);
                (vec![0; 16], bomb, None)
            }
            Answer::LyingLength => {
                let scrap = item(&[("public.utf8-plain-text", text.as_bytes())]);
                let claim = scrap.len() as u32 + 9;
                (
                    scrap.clone(),
                    zlib(&scrap, FlushCompress::Finish),
                    Some(claim),
                )
            }
            Answer::Cut => {
                let scrap = item(&[("public.utf8-plain-text", text.as_bytes())]);
                let packed = zlib(&scrap, FlushCompress::Finish);
                let half = packed[..packed.len() / 2].to_vec();
                (scrap.clone(), half, None)
            }
        };
        let unpacked = claim.unwrap_or(scrap.len() as u32);
        let mut message = vec![ARCHIVE, 0, 0, 0];
        message.extend_from_slice(&id.to_be_bytes());
        message.extend_from_slice(&unpacked.to_be_bytes());
        message.extend_from_slice(&(packed.len() as u32).to_be_bytes());
        message.extend_from_slice(&packed);
        message
    }
}

/// One item with the given flavors, as the Mac packs it.
pub(crate) fn item(flavors: &[(&str, &[u8])]) -> Vec<u8> {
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

pub(crate) fn zlib(data: &[u8], flush: FlushCompress) -> Vec<u8> {
    let mut deflate = Compress::new(Compression::default(), true);
    let mut out = vec![0; data.len() + 1024];
    deflate.compress(data, &mut out, flush).expect("deflate");
    out.truncate(deflate.total_out() as usize);
    out
}
