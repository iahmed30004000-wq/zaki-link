//! Machine-scope DPAPI (8-3c): the pre-login host's secrets must be readable by the service BEFORE anybody logs in, so the user-scope DPAPI
//! the app uses elsewhere cannot be used. Machine scope means any local process that can read the ciphertext can decrypt it: the FILE is the
//! protection (SYSTEM + Administrators only, see `state::write_prelogin_in`), the encryption keeps the secret out of backups, disk images and
//! anybody who gets the file without the machine.

use std::io;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

/// Mixed into the key derivation: a blob made for another purpose does not decrypt here.
const ENTROPY: &[u8] = b"ZakiLink prelogin v1";

fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 }
}

fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let v = if out.pbData.is_null() { Vec::new() } else { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        if !out.pbData.is_null() {
            let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        }
        v
    }
}

pub fn protect_machine(plain: &[u8]) -> io::Result<Vec<u8>> {
    let (inb, ent) = (blob(plain), blob(ENTROPY));
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&inb, PCWSTR::null(), Some(&ent), None, None, CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN, &mut out).map_err(|e| io::Error::other(e.to_string()))?;
    }
    Ok(take(out))
}

pub fn unprotect_machine(cipher: &[u8]) -> io::Result<Vec<u8>> {
    let (inb, ent) = (blob(cipher), blob(ENTROPY));
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&inb, None, Some(&ent), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).map_err(|e| io::Error::other(e.to_string()))?;
    }
    Ok(take(out))
}
