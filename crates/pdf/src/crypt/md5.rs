//! MD5 for the standard security handler's revisions 2 to 4 and document
//! identifiers: limetools' own `hash` module (no second implementation).

pub use hash::Md5;

/// MD5 of one buffer.
pub fn md5(data: &[u8]) -> [u8; 16] {
    let mut hasher = Md5::new();
    hasher.update(data);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    #[test]
    fn rfc_1321_vector() {
        let hex: String = super::md5(b"abc")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(hex, "900150983cd24fb0d6963f7d28e17f72");
    }
}
