//! SHA-256 through Windows CNG (no extra crates). Used to pin the exact helper exe the person confirmed.

use std::io;
use std::path::Path;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

pub fn sha256(data: &[u8]) -> io::Result<[u8; 32]> {
    let mut out = [0u8; 32];
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    if st.0 != 0 {
        return Err(io::Error::other(format!("BCryptHash failed ({:#x})", st.0)));
    }
    Ok(out)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Lower-case hex SHA-256 of a file (at most 64 MiB).
pub fn sha256_file(p: &Path) -> io::Result<String> {
    let len = std::fs::metadata(p)?.len();
    if len > 64 * 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "file too large"));
    }
    Ok(hex(&sha256(&std::fs::read(p)?)?))
}

/// `a` and `b` are 64-char lower/upper hex digests: equal?
pub fn same_digest(a: &str, b: &str) -> bool {
    a.len() == 64 && a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        assert_eq!(hex(&sha256(b"abc").unwrap()), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex(&sha256(b"").unwrap()), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert!(same_digest(&"A".repeat(64), &"a".repeat(64)));
        assert!(!same_digest("ab", "ab"));
    }
}
