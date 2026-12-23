//! Headless capture backends and visual annotation engine built on `jacana-protocol`.
//!
//! The capture contract ([`session`]) and what backends do (`backend`) are shared.
//! Backends come in the flavour a feature selects, and none is on by default, so a user
//! must choose: `sync` builds [`sync`], which blocks on its processes, and `async` builds
//! `asynchronous`, which runs them on tokio. Both may be on.
//!
//! Clips, annotations and the Linux desktop backends need `ffmpeg`, and come with a feature:
//! `ffmpeg` runs the installed one and `ffmpeg-vendored` brings one. Without either, web
//! backends do not offer [`session::Capability::Video`]; Android records on the device.

#[cfg(not(any(feature = "sync", feature = "async")))]
compile_error!("enable the `sync` or the `async` feature of jacana to choose how captures run");

#[cfg(feature = "async")]
pub mod asynchronous;

mod backend;
mod common;
#[cfg(not(feature = "ffmpeg"))]
mod ffmpeg;
#[cfg(feature = "ffmpeg")]
pub mod ffmpeg;
pub mod session;
#[cfg(feature = "sync")]
pub mod sync;
