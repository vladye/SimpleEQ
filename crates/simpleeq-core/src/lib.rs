//! Shared heart of SimpleEQ: filters, settings and the lock-free bus between the
//! Windows audio module (`simpleeq-apo`) and the desktop app (`simpleeq-app`).
//!
//! Nothing in here touches Windows, so all of it can be unit tested.

pub mod apo_text;
pub mod biquad;
pub mod bus;
pub mod engine;
pub mod limiter;
pub mod model;

/// Most channels SimpleEQ processes. Extra channels pass through untouched.
pub const MAX_CHANNELS: usize = 8;
/// Most EQ bands in a profile. A band's `slot` is always below this.
pub const MAX_BANDS: usize = 64;

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn gain_to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-9).log10()
}
