//! Tools the built-in assistant can call. Each tool runs the same command
//! function the UI does, so module guards and generation guards apply
//! unchanged; nothing here exposes credentials or provider connections.

mod classroom;
mod mail;
mod news;
pub(crate) mod tools;
mod window;
pub(crate) mod work;
