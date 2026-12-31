//! The two sign-in types that carry SRP: 36, and 33 with an RSA envelope around
//! the first message.
//!
//! The sources this follows disagree on some fields. [`Dialect`] names both
//! readings. macOS 27.3 accepted [`Dialect::MacNotes`] for both types.

use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::pkcs8::DecodePublicKey;
use sha2::{Digest, Sha256};

use crate::srp::{Challenge, Response};
use crate::wire::{Fields, prefixed, put_long, put_short};
use crate::{Error, Result};

pub const TYPE_RSA: u8 = 33;
pub const TYPE_SRP: u8 = 36;

/// No sign-in message comes near this size.
pub const MAX_MESSAGE: u32 = 0x8000;

/// Shortest length a real reply has. Anything less is a refusal: the Mac may
/// answer with the bare result word, which reads as a length.
pub const MIN_MESSAGE: u32 = 8;

const RSA_ENVELOPE: [u8; 6] = [0x01, 0x00, b'R', b'S', b'A', b'1'];
const KIND_KEY: [u8; 2] = [0, 0];
const KIND_SRP: [u8; 2] = [0, 2];
/// Sizes the reviewed client pads its type 33 messages to.
const RSA_HELLO_LEN: usize = 650;
const RSA_PROOF_LEN: usize = 1076;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Type 36.
    Srp,
    /// Type 33, kind 2.
    RsaSrp,
}

impl Method {
    pub fn security_type(self) -> u8 {
        match self {
            Self::Srp => TYPE_SRP,
            Self::RsaSrp => TYPE_RSA,
        }
    }

    /// Check the Mac's list. The Mac takes SRP inside type 33 only when it also
    /// lists type 36, so both forms need 36. Nothing weaker is ever chosen.
    pub fn select(self, offered: &[u8]) -> Result<()> {
        if offered.contains(&TYPE_SRP) && offered.contains(&self.security_type()) {
            Ok(())
        } else {
            Err(Error::SrpNotOffered {
                offered: offered.to_vec(),
            })
        }
    }
}

/// How the disputed SRP fields are filled in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// zDesk's reading of the Mac's own code: the user name is the second
    /// field, the other fields are empty, and the Mac's options are repeated.
    MacNotes,
    /// rootshell-vnc's layouts, whose type 36 form was written for wayshare.
    Rootshell,
}

const ROOTSHELL_SRP_OPTIONS: &str = "mda=SHA-512";
const ROOTSHELL_RSA_OPTIONS: &str =
    "mda=SHA-512,replay_detection,conf+int=ChaCha20-Poly1305,kdf=SALTED-SHA512-PBKDF2";

/// The Mac's RSA key from a type 33 sign-in. It is not proof of identity.
pub struct MacKey {
    key: rsa::PublicKey,
    /// SHA-256 of the key exactly as sent, for Gate G.
    pub fingerprint: [u8; 32],
}

/// Ask for the RSA key. The type byte and request must go out together.
pub fn key_request() -> Vec<u8> {
    let mut body = RSA_ENVELOPE.to_vec();
    body.extend_from_slice(&KIND_KEY);
    body.extend_from_slice(&[0, 0]);
    let mut out = vec![TYPE_RSA];
    out.extend_from_slice(&prefixed(&body));
    out
}

pub fn parse_key(body: &[u8]) -> Result<MacKey> {
    let mut fields = Fields::new(body);
    fields.u16()?; // version
    let len = fields.u32()?;
    let der = fields.take(len as usize)?;
    let key = rsa::PublicKey::from_pkcs1_der(der)
        .ok()
        .or_else(|| rsa::PublicKey::from_public_key_der(der).ok())
        .ok_or_else(|| Error::malformed("the Mac's RSA key cannot be read"))?;
    Ok(MacKey {
        key,
        fingerprint: Sha256::digest(der).into(),
    })
}

/// The first message. Type 36 includes the type byte. Type 33 needs `key`.
pub fn hello(
    method: Method,
    dialect: Dialect,
    username: &str,
    key: Option<&MacKey>,
) -> Result<Vec<u8>> {
    let mut fields = Vec::new();
    match (dialect, method) {
        (Dialect::MacNotes, _) => {
            put_long(&mut fields, b"")?;
            put_long(&mut fields, username.as_bytes())?;
            put_long(&mut fields, b"")?;
            put_short(&mut fields, b"")?;
        }
        (Dialect::Rootshell, Method::Srp) => {
            put_long(&mut fields, username.as_bytes())?;
            put_long(&mut fields, b"")?;
            put_long(&mut fields, b"")?;
            put_short(&mut fields, &rand::random::<[u8; 16]>())?;
        }
        (Dialect::Rootshell, Method::RsaSrp) => {
            put_long(&mut fields, b"sha512")?;
            put_long(&mut fields, b"rfc5054_4096")?;
            put_long(&mut fields, username.as_bytes())?;
            put_short(&mut fields, ROOTSHELL_RSA_OPTIONS.as_bytes())?;
        }
    }
    let message = prefixed(&fields);
    match method {
        Method::Srp => {
            let mut out = vec![TYPE_SRP];
            out.extend_from_slice(&prefixed(&message));
            Ok(out)
        }
        Method::RsaSrp => {
            let key = key.expect("type 33 fetches the Mac's key first");
            let sealed = key
                .key
                .encrypt(&mut rand::rng(), rsa::Pkcs1v15Encrypt, &message)
                .map_err(|_| Error::malformed("the user name does not fit the Mac's RSA key"))?;
            rsa_message(&sealed, RSA_HELLO_LEN)
        }
    }
}

pub fn parse_challenge(method: Method, body: &[u8]) -> Result<Challenge> {
    let mut fields = Fields::new(srp_message(method, body)?);
    fields.u8()?; // step
    let prime = fields.long()?.to_vec();
    let generator = fields.long()?.to_vec();
    let salt = fields.short()?.to_vec();
    let server_public = fields.long()?.to_vec();
    let iterations = fields.u64()?;
    let options = fields.string()?;
    fields.finish()?;
    Ok(Challenge {
        prime,
        generator,
        salt,
        server_public,
        iterations,
        options,
    })
}

pub fn proof(
    method: Method,
    dialect: Dialect,
    challenge: &Challenge,
    response: &Response,
) -> Result<Vec<u8>> {
    let options = match (dialect, method) {
        (Dialect::MacNotes, _) => challenge.options.as_str(),
        (Dialect::Rootshell, Method::Srp) => ROOTSHELL_SRP_OPTIONS,
        (Dialect::Rootshell, Method::RsaSrp) => ROOTSHELL_RSA_OPTIONS,
    };
    let mut fields = Vec::new();
    put_long(&mut fields, &response.public_key)?;
    put_short(&mut fields, &response.proof)?;
    put_long(&mut fields, options.as_bytes())?;
    put_short(&mut fields, &rand::random::<[u8; 16]>())?;
    let message = prefixed(&fields);
    match method {
        Method::Srp => Ok(prefixed(&message)),
        Method::RsaSrp => rsa_message(&message, RSA_PROOF_LEN),
    }
}

/// The Mac's proof out of its last message, for [`Response::verify`].
pub fn parse_server_proof(method: Method, body: &[u8]) -> Result<Vec<u8>> {
    let mut fields = Fields::new(srp_message(method, body)?);
    let proof = fields.short()?.to_vec();
    fields.short()?; // initial vector, unused by the record layer
    fields.string()?;
    fields.u32()?;
    fields.finish()?;
    Ok(proof)
}

fn rsa_message(content: &[u8], padded_to: usize) -> Result<Vec<u8>> {
    let mut body = RSA_ENVELOPE.to_vec();
    body.extend_from_slice(&KIND_SRP);
    put_long(&mut body, content)?;
    body.resize(body.len().max(padded_to), 0);
    Ok(prefixed(&body))
}

/// Strip type 33's envelope if there is one, then the inner length.
fn srp_message(method: Method, body: &[u8]) -> Result<&[u8]> {
    let message = match method {
        Method::Srp => body,
        Method::RsaSrp => {
            let mut fields = Fields::new(body);
            fields.u32()?; // kind
            fields.long()?
        }
    };
    let mut fields = Fields::new(message);
    let len = fields.u32()?;
    let inner = fields.rest();
    if inner.len() == len as usize {
        Ok(inner)
    } else {
        Err(Error::malformed(format!(
            "an SRP message says {len} bytes but holds {}",
            inner.len()
        )))
    }
}
