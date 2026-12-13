//! Zaki Link secure-desktop helper: an opt-in SYSTEM service that keeps a session agent running in
//! the active console session, plus the agent itself (captures and injects input on the lock
//! screen / UAC desktop and talks to the app over a locked-down named pipe).
//!
//! `shared` is also compiled into the Tauri app (via `#[path]`).

pub mod shared;

// the arming state machine and the service-pipe wire formats are shared sources (the app uses them too)
pub use shared::{aclcheck, arm, ctl};
#[cfg(windows)]
pub use shared::trust;

#[cfg(windows)]
pub mod agent;
#[cfg(windows)]
pub mod bridgerun;
#[cfg(windows)]
pub mod dpapi;
#[cfg(windows)]
pub mod gdi;
#[cfg(windows)]
pub mod inject;
#[cfg(windows)]
pub mod install;
#[cfg(windows)]
pub mod netproc;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod sas;
#[cfg(windows)]
pub mod service;
#[cfg(windows)]
pub mod state;
#[cfg(windows)]
pub mod winutil;

/// Version reported in HelloAck.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Default name of the agent's pipe (`\\.\pipe\zakilink-helper`).
pub const DEFAULT_PIPE: &str = "zakilink-helper";
/// Default service name.
pub const DEFAULT_SERVICE: &str = "ZakiLinkHelper";

/// Exit codes of the session agent (the service reads them).
/// The app's session ended: the arming ends with it.
pub const EXIT_CLIENT_LEFT: u32 = 10;
/// The arming window ran out.
pub const EXIT_EXPIRED: u32 = 11;
/// The agent was asked to stop (service disarm / stop).
pub const EXIT_STOPPED: u32 = 0;
/// The pipe could not be created (name taken).
pub const EXIT_NO_PIPE: u32 = 3;
