//! Zaki Link secure-desktop helper: an opt-in SYSTEM service that keeps a session agent running in
//! the active console session, plus the agent itself (captures and injects input on the lock
//! screen / UAC desktop and talks to the app over a locked-down named pipe).
//!
//! `shared` is also compiled into the Tauri app (via `#[path]`).

pub mod shared;

#[cfg(windows)]
pub mod agent;
#[cfg(windows)]
pub mod gdi;
#[cfg(windows)]
pub mod inject;
#[cfg(windows)]
pub mod install;
#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
pub mod sas;
#[cfg(windows)]
pub mod service;
#[cfg(windows)]
pub mod winutil;

/// Version reported in HelloAck.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Default name of the agent's pipe (`\\.\pipe\zakilink-helper`).
pub const DEFAULT_PIPE: &str = "zakilink-helper";
/// Default service name.
pub const DEFAULT_SERVICE: &str = "ZakiLinkHelper";
