//! SHA-256, SHA-384 and SHA-512 for the AES-256 security handler
//! (revisions 5 and 6): limetools' own `hash` module (no second
//! implementation).

use hash::{Sha256, Sha512};

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finish()
}

pub fn sha384(data: &[u8]) -> [u8; 48] {
    let mut h = Sha512::new_384();
    h.update(data);
    h.finish_384()
}

pub fn sha512(data: &[u8]) -> [u8; 64] {
    let mut h = Sha512::new();
    h.update(data);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn fips_vectors() {
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(hex(&sha384(b"abc")).starts_with("cb00753f45a35e8b"));
        assert!(hex(&sha512(b"abc")).starts_with("ddaf35a193617aba"));
    }
}
