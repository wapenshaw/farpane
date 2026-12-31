//! SRTP and SRTCP (RFC 3711 and 6188): AES-256 counter mode with an 80-bit
//! HMAC-SHA1 tag.

use aes::Aes256;
use aes::cipher::{BlockCipherEncrypt as _, KeyInit as _};
use hmac::{Hmac, Mac as _};
use sha1::Sha1;
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

use super::MasterKey;

const TAG: usize = 10;
/// How far behind the newest packet a late one may be. The Mac's first burst
/// has come with hundreds out of order.
const WINDOW: usize = 2048;
/// Senders whose place is remembered. A large screen's four strips have one each.
const SENDERS: usize = super::STRIPS;

/// XOR the keystream that starts at `counter` into `data`.
fn apply_keystream(cipher: &Aes256, counter: u128, data: &mut [u8]) {
    for (i, chunk) in data.chunks_mut(16).enumerate() {
        let mut block = counter.wrapping_add(i as u128).to_be_bytes();
        cipher.encrypt_block((&mut block).into());
        for (byte, key) in chunk.iter_mut().zip(block) {
            *byte ^= key;
        }
    }
}

struct Keys {
    cipher: Aes256,
    auth: Zeroizing<[u8; 20]>,
    salt: u128,
}

impl Keys {
    /// `label` is 0 for media and 3 for reports. The authentication key and the
    /// salt use the next two.
    fn derive(master: &MasterKey, label: u8) -> Self {
        let (key, salt) = master.split_at(32);
        let master = Aes256::new_from_slice(key).expect("32 bytes");
        let widen = |salt: &[u8]| {
            let mut wide = [0; 16];
            wide[2..].copy_from_slice(salt);
            u128::from_be_bytes(wide)
        };
        let salt = widen(salt);
        let derive = |label: u8, out: &mut [u8]| {
            apply_keystream(&master, (salt ^ u128::from(label) << 48) << 16, out);
        };
        let mut key = Zeroizing::new([0; 32]);
        derive(label, &mut key[..]);
        let mut auth = Zeroizing::new([0; 20]);
        derive(label + 1, &mut auth[..]);
        let mut session_salt = [0; 14];
        derive(label + 2, &mut session_salt);
        Self {
            cipher: Aes256::new_from_slice(&key[..]).expect("32 bytes"),
            auth,
            salt: widen(&session_salt),
        }
    }

    fn crypt(&self, ssrc: u32, index: u64, data: &mut [u8]) {
        let counter = self.salt << 16 ^ u128::from(ssrc) << 64 ^ u128::from(index) << 16;
        apply_keystream(&self.cipher, counter, data);
    }

    fn tag(&self, parts: &[&[u8]]) -> [u8; TAG] {
        let mut mac = Hmac::<Sha1>::new_from_slice(&self.auth[..]).expect("any key length");
        for part in parts {
            mac.update(part);
        }
        mac.finalize().into_bytes()[..TAG]
            .try_into()
            .expect("SHA-1 is 20 bytes")
    }
}

/// Why a datagram was not a media packet to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Rejected {
    #[error("not a media packet")]
    NotMedia,
    #[error("one of the Mac's reports")]
    Report,
    #[error("its authentication tag is wrong")]
    Forged,
    #[error("a repeat, or far older than the newest")]
    Stale,
}

/// An authentic, decrypted packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet<'a> {
    pub payload_type: u8,
    /// The last packet of a picture.
    pub marker: bool,
    /// Part of the Mac's answer to a refresh request.
    pub refresh: bool,
    pub sequence: u16,
    /// The sequence number, counting on past 65535.
    pub index: u64,
    pub timestamp: u32,
    pub ssrc: u32,
    pub payload: &'a [u8],
}

/// What has come from one sender, who counts its own packets.
struct Sender {
    ssrc: u32,
    newest: u64,
    /// One more than the index last received in each place, to refuse repeats.
    received: Box<[u64; WINDOW]>,
}

pub struct SrtpReceiver {
    keys: Keys,
    /// The oldest first, which gives way to a new one.
    senders: Vec<Sender>,
}

impl SrtpReceiver {
    pub fn new(master: &MasterKey) -> Self {
        Self {
            keys: Keys::derive(master, 0),
            senders: Vec::new(),
        }
    }

    /// Check and decrypt a datagram in place.
    pub fn open<'a>(&mut self, data: &'a mut [u8]) -> Result<Packet<'a>, Rejected> {
        if data.len() < 12 + TAG || data[0] >> 6 != 2 {
            return Err(Rejected::NotMedia);
        }
        if (192..=223).contains(&data[1]) {
            return Err(Rejected::Report);
        }
        let end = data.len() - TAG;
        let mut start = 12 + 4 * usize::from(data[0] & 0x0f);
        let mut refresh = false;
        if data[0] & 0x10 != 0 {
            let extension = data.get(start..start + 4).ok_or(Rejected::NotMedia)?;
            // Two bits of the Mac's extension type vary. One marks a refresh.
            let kind = u16::from_be_bytes([extension[0], extension[1]]);
            refresh = kind & !0x10 == 0x9321;
            start += 4 + 4 * usize::from(u16::from_be_bytes([extension[2], extension[3]]));
        }
        if start > end {
            return Err(Rejected::NotMedia);
        }
        let long = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().expect("4 bytes"));
        let (timestamp, ssrc) = (long(4), long(8));
        let sequence = u16::from_be_bytes([data[2], data[3]]);
        let known = self.senders.iter().position(|sender| sender.ssrc == ssrc);
        let index = match known {
            Some(at) => extend(self.senders[at].newest, sequence),
            None => sequence.into(),
        };

        let rollover = (index >> 16) as u32;
        let tag = self.keys.tag(&[&data[..end], &rollover.to_be_bytes()]);
        if !bool::from(tag.ct_eq(&data[end..])) {
            return Err(Rejected::Forged);
        }
        let at = known.unwrap_or_else(|| {
            if self.senders.len() == SENDERS {
                self.senders.remove(0);
            }
            self.senders.push(Sender {
                ssrc,
                newest: index,
                received: Box::new([0; WINDOW]),
            });
            self.senders.len() - 1
        });
        let sender = &mut self.senders[at];
        sender.newest = sender.newest.max(index);
        let place = &mut sender.received[index as usize % WINDOW];
        if index + WINDOW as u64 <= sender.newest || *place == index + 1 {
            return Err(Rejected::Stale);
        }
        *place = index + 1;
        self.keys.crypt(ssrc, index, &mut data[start..end]);
        Ok(Packet {
            payload_type: data[1] & 0x7f,
            marker: data[1] & 0x80 != 0,
            refresh,
            sequence,
            index,
            timestamp,
            ssrc,
            payload: &data[start..end],
        })
    }
}

/// The packet index nearest `newest` that ends in `sequence`.
pub(super) fn extend(newest: u64, sequence: u16) -> u64 {
    let ahead = sequence.wrapping_sub(newest as u16) as i16;
    // Before the first packet there is nothing to go back to.
    newest
        .checked_add_signed(ahead.into())
        .unwrap_or(sequence.into())
}

/// Encrypts the reports this side sends.
pub struct ReportSealer {
    keys: Keys,
    index: u32,
}

impl ReportSealer {
    pub fn new(master: &MasterKey) -> Self {
        Self {
            keys: Keys::derive(master, 3),
            index: 0,
        }
    }

    /// The first eight bytes stay readable: the kind, length and sender.
    pub fn seal(&mut self, report: &[u8]) -> Vec<u8> {
        let ssrc = u32::from_be_bytes(report[4..8].try_into().expect("4 bytes"));
        let mut out = Vec::with_capacity(report.len() + 4 + TAG);
        out.extend_from_slice(report);
        self.keys.crypt(ssrc, self.index.into(), &mut out[8..]);
        out.extend_from_slice(&(0x8000_0000 | self.index).to_be_bytes());
        let tag = self.keys.tag(&[&out]);
        out.extend_from_slice(&tag);
        self.index = (self.index + 1) & 0x7fff_ffff;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    /// RFC 6188, section 7.4.
    #[test]
    fn keys_match_the_rfc() {
        let master = hex(concat!(
            "f0f04914b513f2763a1b1fa130f10e2998f6f6e43e4309d1e622a0e332b9f1b6",
            "3b04803de51ee7c96423ab5b78d2"
        ));
        let keys = Keys::derive(&master.try_into().unwrap(), 0);
        let expected = hex("5ba1064e30ec51613cad926c5a28ef731ec7fb397f70a960653caf06554cd8c4");
        let expected = Aes256::new_from_slice(&expected).unwrap();
        let (mut ours, mut theirs) = ([0; 16], [0; 16]);
        apply_keystream(&keys.cipher, 0, &mut ours);
        apply_keystream(&expected, 0, &mut theirs);
        assert_eq!(ours, theirs, "cipher key");
        assert_eq!(
            keys.salt.to_be_bytes()[2..],
            hex("fa31791685ca444a9e07c6c64e93")
        );
        assert_eq!(
            keys.auth[..],
            hex("fd9c32d39ed5fbb5a9dc96b30818454d1313dc05")
        );
    }

    #[test]
    fn sequence_numbers_carry_on_past_65535() {
        assert_eq!(extend(65_534, 65_535), 65_535);
        assert_eq!(extend(65_535, 2), 65_538);
        assert_eq!(extend(65_538, 65_535), 65_535, "a late packet");
        assert_eq!(extend(1, 65_535), 65_535, "nothing comes before the first");
    }

    /// The packet with this index from this sender.
    fn seal(keys: &Keys, ssrc: u32, index: u64) -> Vec<u8> {
        let mut data = vec![0x80, 0xe4, 0, 0, 0, 0, 0, 9];
        data[2..4].copy_from_slice(&(index as u16).to_be_bytes());
        data.extend_from_slice(&ssrc.to_be_bytes());
        data.extend_from_slice(b"picture");
        keys.crypt(ssrc, index, &mut data[12..]);
        let tag = keys.tag(&[&data, &((index >> 16) as u32).to_be_bytes()]);
        data.extend_from_slice(&tag);
        data
    }

    /// The four strips of a large screen take turns on one port.
    #[test]
    fn senders_that_take_turns_each_carry_on_past_65535() {
        let master = [7; 46];
        let keys = Keys::derive(&master, 0);
        let mut receiver = SrtpReceiver::new(&master);
        // They wrap at different times.
        for step in 0..3000u64 {
            for strip in 0..4 {
                let index = 64_000 + step + u64::from(strip) * 100;
                let mut data = seal(&keys, 90 + strip, index);
                let packet = receiver.open(&mut data).expect("authentic and new");
                assert_eq!((packet.ssrc, packet.index), (90 + strip, index));
                let mut again = seal(&keys, 90 + strip, index);
                assert_eq!(receiver.open(&mut again), Err(Rejected::Stale));
            }
        }
        // A new sender takes the place of the oldest, but only with a true tag.
        let mut forged = seal(&keys, 7, 1);
        forged[20] ^= 1;
        assert_eq!(receiver.open(&mut forged), Err(Rejected::Forged));
        assert_eq!(receiver.senders[0].ssrc, 90);
        assert!(receiver.open(&mut seal(&keys, 7, 1)).is_ok());
        assert_eq!(receiver.senders[0].ssrc, 91);
        assert_eq!(receiver.senders.len(), SENDERS);
    }

    #[test]
    fn altered_repeated_and_short_packets_are_refused() {
        let master = [7; 46];
        let keys = Keys::derive(&master, 0);
        let sealed = |sequence: u16| seal(&keys, 0x0102_0304, sequence.into());
        let mut receiver = SrtpReceiver::new(&master);
        for at in [1, 6, 13, sealed(5).len() - 1] {
            let mut altered = sealed(5);
            altered[at] ^= 1;
            assert_eq!(receiver.open(&mut altered), Err(Rejected::Forged), "{at}");
        }
        let mut good = sealed(5);
        let packet = receiver.open(&mut good).unwrap();
        assert_eq!(
            (packet.payload, packet.payload_type),
            (&b"picture"[..], 100)
        );
        assert!(packet.marker);
        assert_eq!(receiver.open(&mut sealed(5)), Err(Rejected::Stale));
        assert!(receiver.open(&mut sealed(4)).is_ok(), "late, but new");
        assert_eq!(receiver.open(&mut sealed(4)), Err(Rejected::Stale));
        assert!(receiver.open(&mut sealed(6)).is_ok());
        assert_eq!(receiver.open(&mut sealed(5)), Err(Rejected::Stale));
        let far = 6 + WINDOW as u16;
        assert!(receiver.open(&mut sealed(far)).is_ok());
        assert_eq!(receiver.open(&mut sealed(6)), Err(Rejected::Stale));
        assert!(receiver.open(&mut sealed(7)).is_ok(), "just near enough");
        assert_eq!(receiver.open(&mut sealed(7)), Err(Rejected::Stale));
        let mut extension_past_the_end = sealed(8);
        extension_past_the_end[0] |= 0x10;
        assert_eq!(
            receiver.open(&mut extension_past_the_end),
            Err(Rejected::NotMedia)
        );
        assert_eq!(receiver.open(&mut [0x80; 21]), Err(Rejected::NotMedia));
    }
}
