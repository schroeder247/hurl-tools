//! Hashing, HMAC and random bytes for hooks, done in Rust. The prelude builds the
//! standard `crypto` global (`crypto.subtle.digest`, `importKey`, `sign`, `verify`,
//! `crypto.getRandomValues`, `crypto.randomUUID`) and `hurl.hash()` / `hurl.hmac()` on them.

use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};

/// The hash algorithms hooks can use, by their Web Crypto names.
pub const ALGORITHMS: &[&str] = &["SHA-1", "SHA-256", "SHA-384", "SHA-512"];

/// The Web Crypto name of a hash algorithm: `SHA-256`, `sha256` or `sha-256` give `SHA-256`.
pub fn algorithm(name: &str) -> Option<&'static str> {
    let key: String = name
        .chars()
        .filter(|c| *c != '-' && *c != '_')
        .collect::<String>()
        .to_ascii_uppercase();
    ALGORITHMS
        .iter()
        .copied()
        .find(|a| a.replace('-', "") == key)
}

/// The digest of `data`, or `None` for an unknown algorithm.
pub fn digest(algorithm_name: &str, data: &[u8]) -> Option<Vec<u8>> {
    Some(match algorithm(algorithm_name)? {
        "SHA-1" => Sha1::digest(data).to_vec(),
        "SHA-256" => Sha256::digest(data).to_vec(),
        "SHA-384" => Sha384::digest(data).to_vec(),
        _ => Sha512::digest(data).to_vec(),
    })
}

/// The HMAC of `data` with `key`, or `None` for an unknown algorithm.
pub fn hmac(algorithm_name: &str, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    fn mac<M: Mac + hmac::digest::KeyInit>(key: &[u8], data: &[u8]) -> Vec<u8> {
        // HMAC takes a key of any length.
        let mut m = <M as hmac::digest::KeyInit>::new_from_slice(key).expect("any key length");
        m.update(data);
        m.finalize().into_bytes().to_vec()
    }
    Some(match algorithm(algorithm_name)? {
        "SHA-1" => mac::<Hmac<Sha1>>(key, data),
        "SHA-256" => mac::<Hmac<Sha256>>(key, data),
        "SHA-384" => mac::<Hmac<Sha384>>(key, data),
        _ => mac::<Hmac<Sha512>>(key, data),
    })
}

/// Whether `signature` is the HMAC of `data` with `key`, compared in constant time.
pub fn hmac_verify(algorithm_name: &str, key: &[u8], data: &[u8], signature: &[u8]) -> bool {
    fn check<M: Mac + hmac::digest::KeyInit>(key: &[u8], data: &[u8], sig: &[u8]) -> bool {
        let mut m = <M as hmac::digest::KeyInit>::new_from_slice(key).expect("any key length");
        m.update(data);
        m.verify_slice(sig).is_ok()
    }
    match algorithm(algorithm_name) {
        Some("SHA-1") => check::<Hmac<Sha1>>(key, data, signature),
        Some("SHA-256") => check::<Hmac<Sha256>>(key, data, signature),
        Some("SHA-384") => check::<Hmac<Sha384>>(key, data, signature),
        Some(_) => check::<Hmac<Sha512>>(key, data, signature),
        None => false,
    }
}

#[cfg(feature = "v8")]
pub(crate) mod ops {
    /// `crypto.subtle.digest` and `hurl.hash`: empty for an unknown algorithm (the
    /// prelude checks names first).
    #[deno_core::op2]
    #[buffer]
    pub fn op_hurl_digest(#[string] algorithm: String, #[buffer] data: &[u8]) -> Vec<u8> {
        super::digest(&algorithm, data).unwrap_or_default()
    }

    #[deno_core::op2]
    #[buffer]
    pub fn op_hurl_hmac(
        #[string] algorithm: String,
        #[buffer] key: &[u8],
        #[buffer] data: &[u8],
    ) -> Vec<u8> {
        super::hmac(&algorithm, key, data).unwrap_or_default()
    }

    #[deno_core::op2(fast)]
    pub fn op_hurl_hmac_verify(
        #[string] algorithm: String,
        #[buffer] key: &[u8],
        #[buffer] data: &[u8],
        #[buffer] signature: &[u8],
    ) -> bool {
        super::hmac_verify(&algorithm, key, data, signature)
    }

    /// `crypto.getRandomValues`: fills the buffer from the operating system's generator.
    #[deno_core::op2(fast)]
    pub fn op_hurl_random(#[buffer] buf: &mut [u8]) -> bool {
        getrandom::fill(buf).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn names_normalize() {
        assert_eq!(algorithm("sha256"), Some("SHA-256"));
        assert_eq!(algorithm("SHA-512"), Some("SHA-512"));
        assert_eq!(algorithm("Sha-1"), Some("SHA-1"));
        assert_eq!(algorithm("md5"), None);
        assert_eq!(algorithm("SHA-3"), None);
    }

    #[test]
    fn digests_match_known_vectors() {
        assert_eq!(
            hex(&digest("SHA-256", b"abc").unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&digest("sha1", b"abc").unwrap()),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(digest("SHA-384", b"").unwrap().len(), 48);
        assert_eq!(digest("SHA-512", b"").unwrap().len(), 64);
        assert!(digest("md5", b"").is_none());
    }

    #[test]
    fn hmac_matches_rfc_4231() {
        // RFC 4231 test case 2.
        let mac = hmac("SHA-256", b"Jefe", b"what do ya want for nothing?").unwrap();
        assert_eq!(
            hex(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert!(hmac_verify(
            "SHA-256",
            b"Jefe",
            b"what do ya want for nothing?",
            &mac
        ));
        assert!(!hmac_verify(
            "SHA-256",
            b"jefe",
            b"what do ya want for nothing?",
            &mac
        ));
        assert!(!hmac_verify(
            "SHA-256",
            b"Jefe",
            b"what do ya want for nothing?",
            &mac[..31]
        ));
        // Keys longer than the block size are hashed first.
        assert_eq!(hmac("SHA-512", &[0xaa; 131], b"x").unwrap().len(), 64);
    }
}
