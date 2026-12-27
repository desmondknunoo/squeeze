//! Squeeze — shared library for the app and its tests.
//!
//! The ffmpeg engine, presets and settings live here so they can be tested
//! without starting a window.

pub mod engine;
pub mod format;
pub mod presets;
pub mod settings;
pub mod theme;
