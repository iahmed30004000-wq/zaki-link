//! Code shared between the helper crate and the Tauri app. The app has no workspace, so it
//! `#[path]`-includes this file; everything here may only depend on std, serde, serde_json and
//! the `windows` crate features the app already enables (Foundation, Pipes, Threading, IO,
//! Security, Shell).
#![allow(dead_code)]

pub mod arm;
#[cfg(windows)]
pub mod client;
pub mod ctl;
pub mod input_event;
#[cfg(windows)]
pub mod paths;
pub mod proto;
