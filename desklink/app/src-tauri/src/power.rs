//! Keeps the host PC (and its display) awake while someone is connected, so a
//! sleeping PC never drops the session.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[derive(Default)]
pub struct Power {
    generation: AtomicU64,
}

impl Power {
    pub fn keep_awake(self: &std::sync::Arc<Self>, on: bool) {
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if !on {
            return;
        }
        let me = self.clone();
        // SetThreadExecutionState is per-thread: a dedicated thread owns the request.
        let _ = std::thread::Builder::new().name("zakilink-awake".into()).spawn(move || {
            #[cfg(windows)]
            {
                use windows::Win32::System::Power::{
                    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
                };
                let mut tick = 0u32;
                while me.generation.load(Ordering::SeqCst) == gen {
                    if tick % 20 == 0 {
                        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
                    }
                    tick += 1;
                    std::thread::sleep(Duration::from_millis(500));
                }
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            }
            #[cfg(not(windows))]
            {
                let _ = (me, gen);
            }
        });
    }
}
