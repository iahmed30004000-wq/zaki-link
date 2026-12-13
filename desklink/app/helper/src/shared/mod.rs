//! Code shared between the helper crate and the Tauri app. The app has no workspace, so it
//! `#[path]`-includes this file; everything here may only depend on std, serde, serde_json and
//! the `windows` crate features the app already enables (Foundation, Pipes, Threading, IO,
//! Security, Shell), plus `minisign-verify` and `base64` (upgrade.rs; the app's updater already pulls both).
#![allow(dead_code)]

pub mod aclcheck;
pub mod arm;
pub mod bridge;
#[cfg(windows)]
pub mod client;
pub mod ctl;
#[cfg(windows)]
pub mod hash;
pub mod input_event;
pub mod netproto;
#[cfg(windows)]
pub mod paths;
pub mod prelogin_store;
pub mod proto;
pub mod upgrade;
#[cfg(windows)]
pub mod trust;
