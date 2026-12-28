//! Screen capture, touch injection, H.264 encoding, PipeWire audio I/O and resampling
//! for carlink (the CarPlay sender on a Raspberry Pi 5).
//!
//! The public contract is section 5.4 of `docs/ARCHITECTURE.md`:
//!
//! * [`run_video`]: capture, convert and encode, driven by the car's `VideoRequest`s.
//! * [`make_encoder`] / [`H264Encoder`]: the encoder trait with OpenH264 (feature) and an
//!   ffmpeg/libx264 child process (always available).
//! * [`run_input`]: car touch as uinput multi-touch, buttons as keys, forwarded events.
//! * [`AudioGraph`]: the virtual PipeWire nodes and PCM streams (`LocalAudio`).
//! * [`cushion`]: holds the music of the phone back a little, so that late parts are not heard.
//! * [`Resampler`], [`convert`], [`capture`]: the pure building blocks.
//!
//! The pure modules (`convert`, `avc`, `cushion`, `pacing`, `resample`, `input::TouchMapper`, the
//! uinput ABI in `uinput_abi`) are platform neutral and tested with
//! `cargo test -p carlink-media` on any host. Wayland capture and uinput are Linux only
//! and are checked with `cargo check -p carlink-media --target aarch64-unknown-linux-gnu`.

pub mod audio;
pub mod avc;
pub mod capture;
pub mod convert;
pub mod cushion;
pub mod encoder;
pub mod error;
pub mod input;
pub mod pacing;
pub mod priority;
pub mod resample;
pub mod video;

/// The uinput ABI constants and structs. Platform neutral so that the layout checks run
/// on every host; only [`uinput`] calls into the kernel.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod uinput_abi;

#[cfg(target_os = "linux")]
pub mod uinput;

pub use audio::AudioGraph;
pub use encoder::{H264Encoder, make_encoder};
pub use error::MediaError;
pub use input::{TouchMapper, run_input};
pub use resample::Resampler;
pub use video::run_video;

/// Tries until one run is good, for at most a minute. A busy computer spoils a run now and
/// then; what is too slow by itself is so in every run. So `run` has to be one that code
/// which waits too long can never pass by luck.
#[cfg(test)]
pub(crate) fn in_one_run(mut run: impl FnMut() -> bool) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if run() {
            return true;
        }
        if std::time::Instant::now() >= until {
            return false;
        }
    }
}
