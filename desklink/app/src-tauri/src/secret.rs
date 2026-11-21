//! Protect small secrets (saved contact passwords) with Windows DPAPI: the blob can only be
//! decrypted by the same Windows user on the same PC, so a copied profile folder is useless.

#[cfg(windows)]
mod win {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };
    use windows::core::PCWSTR;

    fn blob_of(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        unsafe {
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
            v
        }
    }

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob_of(data);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(&input, PCWSTR::null(), None, None, None, 0, &mut out).ok()?;
        }
        Some(take(out))
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob_of(data);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&input, None, None, None, None, 0, &mut out).ok()?;
        }
        Some(take(out))
    }
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || s.len() > 8192 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// text -> opaque hex blob (None if protection is unavailable)
pub fn protect(text: &str) -> Option<String> {
    #[cfg(windows)]
    {
        win::protect(text.as_bytes()).map(|b| to_hex(&b))
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        None
    }
}

pub fn unprotect(blob: &str) -> Option<String> {
    #[cfg(windows)]
    {
        let raw = from_hex(blob)?;
        String::from_utf8(win::unprotect(&raw)?).ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (blob, from_hex);
        None
    }
}
