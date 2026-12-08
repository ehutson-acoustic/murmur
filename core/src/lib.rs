//! Murmur's engine: microphone capture, whisper.cpp transcription, cleanup through
//! the `claude` CLI, paste into the focused app, and dictation history.
//!
//! The macOS app (SwiftUI, in `app/`) links this crate as a static library and
//! drives it through the C functions in `ffi`. `murmur-cli` uses it directly.

pub mod logging;

pub mod api;
pub mod audio;
pub mod cleanup;
pub mod config;
pub mod engine;
pub mod ffi;
pub mod history;
pub mod models;
pub mod paste;
pub mod preview;
pub mod replace;
pub mod stt;
pub mod tidy;
