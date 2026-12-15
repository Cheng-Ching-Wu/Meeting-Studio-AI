//! Meeting recording (F-04): microphone and system audio (WASAPI loopback)
//! captured to separate chunked WAV tracks, then mixed into a meeting.
//! See docs/RECORDING_PLAN.md.
//!
//! Public (hidden) so the `record_probe` example can drive the engine on
//! real hardware without the app.

pub mod capture;
pub mod finalize;
pub mod manager;
pub mod session;
pub mod store;
pub mod wav;
pub mod writer;

/// Chunk length: a crash loses at most the unflushed second of the last
/// chunk, so this only trades file count against chunk size.
pub const CHUNK_SECS: u32 = 300;
