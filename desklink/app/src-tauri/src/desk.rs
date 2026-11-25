//! Is the ordinary desktop the one receiving input? On the lock screen, a UAC prompt or the screen saver
//! it is not: neither the screen capture nor the input injection of this (ordinary) process works there,
//! so the viewers must be told instead of being left looking at a frozen picture.

#[cfg(windows)]
pub fn locked() -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, UOI_NAME,
    };
    const DESKTOP_READOBJECTS: u32 = 0x0001;
    unsafe {
        // an ordinary process cannot even open the secure desktop: that failure IS the answer
        // (a desktop switch in progress can fail the same way for a moment; the UI waits for two answers)
        let Ok(h) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(DESKTOP_READOBJECTS)) else {
            return true;
        };
        let mut buf = [0u16; 128];
        let mut need = 0u32;
        let ok = GetUserObjectInformationW(HANDLE(h.0), UOI_NAME, Some(buf.as_mut_ptr() as *mut _), (buf.len() * 2) as u32, Some(&mut need))
            .is_ok();
        let _ = CloseDesktop(h);
        if !ok {
            return false;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        !String::from_utf16_lossy(&buf[..n]).eq_ignore_ascii_case("Default")
    }
}

#[cfg(not(windows))]
pub fn locked() -> bool {
    false
}
