//! The smallest Matroska file that holds the Mac's sound. The units do not say
//! what they are, so a player needs the settings stored with them.

use farpane_protocol::media::{SOUND_CONFIG, SOUND_RATE};

/// An element with its size written in eight bytes.
fn element(out: &mut Vec<u8>, id: &[u8], fill: impl FnOnce(&mut Vec<u8>)) {
    out.extend_from_slice(id);
    let at = out.len();
    out.extend_from_slice(&[0; 8]);
    fill(out);
    let len = (out.len() - at - 8) as u64 | 1 << 56;
    out[at..at + 8].copy_from_slice(&len.to_be_bytes());
}

fn value(out: &mut Vec<u8>, id: &[u8], bytes: &[u8]) {
    element(out, id, |out| out.extend_from_slice(bytes));
}

/// `units` are timestamps in samples, and the sound data at each.
pub fn sound(units: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let start = units.first().map_or(0, |unit| unit.0);
    let millis =
        |timestamp: u32| u64::from(timestamp.wrapping_sub(start)) * 1000 / u64::from(SOUND_RATE);
    let mut out = Vec::new();
    element(&mut out, &[0x1a, 0x45, 0xdf, 0xa3], |out| {
        value(out, &[0x42, 0x82], b"matroska");
        value(out, &[0x42, 0x87], &[4]);
        value(out, &[0x42, 0x85], &[2]);
    });
    element(&mut out, &[0x18, 0x53, 0x80, 0x67], |out| {
        element(out, &[0x15, 0x49, 0xa9, 0x66], |out| {
            value(out, &[0x2a, 0xd7, 0xb1], &1_000_000u32.to_be_bytes()); // milliseconds
            value(out, &[0x4d, 0x80], b"farpane-probe");
            value(out, &[0x57, 0x41], b"farpane-probe");
        });
        element(out, &[0x16, 0x54, 0xae, 0x6b], |out| {
            element(out, &[0xae], |out| {
                value(out, &[0xd7], &[1]);
                value(out, &[0x73, 0xc5], &[1]);
                value(out, &[0x83], &[2]); // sound
                value(out, &[0x86], b"A_AAC");
                value(out, &[0x63, 0xa2], &SOUND_CONFIG);
                element(out, &[0xe1], |out| {
                    value(out, &[0xb5], &f64::from(SOUND_RATE).to_be_bytes());
                    value(out, &[0x9f], &[2]);
                });
            });
        });
        // Times inside a cluster are 16-bit, so start one every second.
        for cluster in units.chunk_by(|a, b| millis(a.0) / 1000 == millis(b.0) / 1000) {
            let base = millis(cluster[0].0);
            element(out, &[0x1f, 0x43, 0xb6, 0x75], |out| {
                value(out, &[0xe7], &base.to_be_bytes());
                for (timestamp, unit) in cluster {
                    element(out, &[0xa3], |out| {
                        out.push(0x81);
                        let offset = (millis(*timestamp) - base) as u16;
                        out.extend_from_slice(&offset.to_be_bytes());
                        out.push(0x80);
                        out.extend_from_slice(unit);
                    });
                }
            });
        }
    });
    out
}
