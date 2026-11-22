//! Code shared between the helper crate and the Tauri app. The app has no workspace, so it
//! `#[path]`-includes this file; everything here may only depend on std, serde, serde_json and
//! the `windows` crate features the app already enables (Foundation, Pipes, Threading).
#![allow(dead_code)]

#[cfg(windows)]
pub mod client;
pub mod input_event;
pub mod proto;
