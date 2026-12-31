//! Client side of Apple's SRP-6a profile: SHA-512, a PBKDF2-stretched password
//! and no user name in the password exponent.
//!
//! The session key can only be taken out through [`Response::verify`], so a
//! caller cannot continue without checking the Mac's proof.

use crypto_bigint::modular::{BoxedMontyForm, BoxedMontyParams};
use crypto_bigint::{BoxedUint, Odd};
use sha2::{Digest, Sha256, Sha512};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::groups::{N2048, N3072, N4096};
use crate::{Error, Result};

/// Far above real verifiers. PBKDF2 cannot be interrupted once it starts.
pub const MAX_ITERATIONS: u32 = 1_000_000;

const HASH: usize = 64;

/// The key the first record-layer key is wrapped under.
pub type SessionKey = Zeroizing<[u8; 16]>;

/// The Mac's half of the exchange, as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub prime: Vec<u8>,
    pub generator: Vec<u8>,
    pub salt: Vec<u8>,
    pub server_public: Vec<u8>,
    pub iterations: u64,
    pub options: String,
}

/// A challenge whose group, public key and work factor have been accepted.
struct Checked<'a> {
    challenge: &'a Challenge,
    prime: Vec<u8>,
    generator: Vec<u8>,
    server_public: Vec<u8>,
    iterations: u32,
}

/// This client's half, holding the Mac's expected proof until it arrives.
pub struct Response {
    pub public_key: Vec<u8>,
    pub proof: [u8; HASH],
    expected: [u8; HASH],
    session_key: SessionKey,
}

impl Response {
    /// Check the Mac's proof and release the session key.
    pub fn verify(self, server_proof: &[u8]) -> Result<SessionKey> {
        if bool::from(self.expected[..].ct_eq(server_proof)) {
            Ok(self.session_key)
        } else {
            Err(Error::ServerProofMismatch)
        }
    }
}

/// Answer a challenge. `proof_identity` is the user name hashed into the proof,
/// which both reviewed sources leave empty.
///
/// The group, key and iteration checks run before any password work.
pub fn respond(challenge: &Challenge, password: &str, proof_identity: &str) -> Result<Response> {
    let checked = check(challenge)?;
    let mut stretched = Zeroizing::new([0u8; 128]);
    pbkdf2::pbkdf2_hmac::<Sha512>(
        password.as_bytes(),
        &challenge.salt,
        checked.iterations,
        &mut stretched[..],
    );
    let inner = Zeroizing::new(hash(&[b":", &stretched[..]]));
    let x = Zeroizing::new(hash(&[&challenge.salt, &inner[..]]));

    let mut a = Zeroizing::new([0u8; HASH]);
    rand::fill(&mut a[..]);
    compute(&checked, &a, &x, proof_identity)
}

fn check(challenge: &Challenge) -> Result<Checked<'_>> {
    let prime = significant(&challenge.prime);
    let generator = significant(&challenge.generator);
    let trusted = [(N2048, 2u8), (N3072, 5), (N4096, 5)]
        .into_iter()
        .any(|(n, g)| prime == unhex(n) && generator == [g]);
    if !trusted {
        let bits = prime.len() * 8 - prime.first().map_or(0, |b| b.leading_zeros() as usize);
        return Err(Error::UntrustedGroup { bits });
    }
    let server_public = significant(&challenge.server_public);
    let server_public = (!server_public.is_empty())
        .then(|| pad(server_public, prime.len()))
        .flatten()
        .filter(|padded| padded.as_slice() < prime)
        .ok_or(Error::InvalidServerKey)?;
    let iterations = u32::try_from(challenge.iterations)
        .ok()
        .filter(|count| (1..=MAX_ITERATIONS).contains(count))
        .ok_or(Error::Iterations(challenge.iterations))?;
    Ok(Checked {
        challenge,
        prime: prime.to_vec(),
        generator: pad(generator, prime.len()).expect("a one-byte generator fits"),
        server_public,
        iterations,
    })
}

fn compute(
    checked: &Checked<'_>,
    a: &[u8; HASH],
    x: &[u8; HASH],
    proof_identity: &str,
) -> Result<Response> {
    let (n, g) = (&checked.prime[..], &checked.generator[..]);
    let bits = (n.len() * 8) as u32;
    let number = |bytes: &[u8]| BoxedUint::from_be_slice(bytes, bits).expect("padded to the group");
    let exponent = |bytes: &[u8; HASH]| {
        Zeroizing::new(BoxedUint::from_be_slice(bytes, 512).expect("a 512-bit exponent"))
    };
    let modulus = Odd::new(number(n))
        .into_option()
        .ok_or(Error::InvalidServerKey)?;
    let params = BoxedMontyParams::new(modulus);
    let in_group = |bytes: &[u8]| BoxedMontyForm::new(number(bytes), &params);

    let base = in_group(g);
    let (a, x) = (exponent(a), exponent(x));
    let public_key = base.pow(&a).retrieve().to_be_bytes().to_vec();

    let k = hash(&[n, g]);
    let u = hash(&[&public_key, &checked.server_public]);
    // S = (B - k * g^x) ^ (a + u * x), written as two powers so that no
    // exponent grows past 512 bits. k is far below the smallest group.
    let k = in_group(&pad(&k, n.len()).expect("a hash fits the group"));
    let blinded = in_group(&checked.server_public).sub(&k.mul(&base.pow(&x)));
    let shared = blinded
        .pow(&a)
        .mul(&blinded.pow(&exponent(&u)).pow(&x))
        .retrieve();
    let shared = Zeroizing::new(shared.to_be_bytes().to_vec());
    let key = Zeroizing::new(hash(&[&shared]));

    let mut group_hash = hash(&[n]);
    for (byte, other) in group_hash.iter_mut().zip(hash(&[g])) {
        *byte ^= other;
    }
    let proof = hash(&[
        &group_hash,
        &hash(&[proof_identity.as_bytes()]),
        &checked.challenge.salt,
        &public_key,
        &checked.server_public,
        &key[..],
    ]);
    let expected = hash(&[&public_key, &proof, &key[..]]);
    let mut session_key = SessionKey::default();
    session_key.copy_from_slice(&Sha256::digest(&key[..])[..16]);
    Ok(Response {
        public_key,
        proof,
        expected,
        session_key,
    })
}

fn hash(parts: &[&[u8]]) -> [u8; HASH] {
    let mut hasher = Sha512::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

fn significant(bytes: &[u8]) -> &[u8] {
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    &bytes[zeros..]
}

/// Left-pad to `len`, or `None` when the value is already longer.
fn pad(bytes: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0; len.checked_sub(bytes.len())?];
    out.extend_from_slice(bytes);
    Some(out)
}

fn unhex(text: &str) -> Vec<u8> {
    let digit = |c: u8| (c as char).to_digit(16).expect("a hex constant") as u8;
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[high, low]| digit(high) << 4 | digit(low))
        .collect()
}

#[cfg(test)]
mod tests {
    use num_bigint::BigUint;

    use super::*;

    fn challenge() -> Challenge {
        Challenge {
            prime: unhex(N2048),
            generator: vec![2],
            salt: vec![7; 16],
            server_public: vec![9; 256],
            iterations: 1000,
            options: String::new(),
        }
    }

    fn refusal(challenge: Challenge) -> Error {
        respond(&challenge, "secret", "")
            .err()
            .expect("the challenge must be refused")
    }

    /// Catches a damaged constant: every trusted modulus is a safe prime.
    #[test]
    fn trusted_groups_are_safe_primes() {
        for (text, bits) in [(N2048, 2048), (N3072, 3072), (N4096, 4096)] {
            let n = BigUint::from_bytes_be(&unhex(text));
            assert_eq!(n.bits(), bits);
            let one = BigUint::from(1u8);
            let q = (&n - 1u8) / 2u8;
            for base in [3u8, 7] {
                let base = BigUint::from(base);
                assert_eq!(base.modpow(&(&n - 1u8), &n), one, "{bits}-bit modulus");
                assert_eq!(base.modpow(&(&q - 1u8), &q), one, "{bits}-bit cofactor");
            }
        }
    }

    /// A tiny group lets an impostor forge its proof without the password.
    #[test]
    fn weak_or_mismatched_groups_are_refused() {
        let weak = Challenge {
            prime: vec![3],
            server_public: vec![1],
            ..challenge()
        };
        assert!(matches!(refusal(weak), Error::UntrustedGroup { bits: 2 }));
        let wrong_generator = Challenge {
            generator: vec![1],
            ..challenge()
        };
        assert!(matches!(
            refusal(wrong_generator),
            Error::UntrustedGroup { .. }
        ));
        let empty = Challenge {
            prime: vec![],
            ..challenge()
        };
        assert!(matches!(refusal(empty), Error::UntrustedGroup { bits: 0 }));
    }

    #[test]
    fn degenerate_server_keys_are_refused() {
        for server_public in [vec![], vec![0; 256], unhex(N2048), vec![0xff; 257]] {
            let bad = Challenge {
                server_public,
                ..challenge()
            };
            assert!(matches!(refusal(bad), Error::InvalidServerKey));
        }
    }

    #[test]
    fn unreasonable_work_is_refused() {
        for iterations in [0, u64::from(MAX_ITERATIONS) + 1, u64::MAX] {
            let bad = Challenge {
                iterations,
                ..challenge()
            };
            assert!(matches!(refusal(bad), Error::Iterations(n) if n == iterations));
        }
    }
}
