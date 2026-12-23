// GPU ripple warp is Linux-only: the Windows preview and export draw the
// studied click ring directly instead of warping the footage on the GPU.
use super::model::VideoEditState;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WarpClick {
    pub x: f64,
    pub y: f64,
    pub t: f64,
}

#[derive(Debug, Clone)]
pub struct WarpSetup;

impl WarpSetup {
    pub fn from_state(_state: &VideoEditState, _start: f64, _end: f64) -> Option<Self> {
        None
    }
}

pub fn gl_warp_available() -> bool {
    false
}

pub struct ActiveGstWarp;

impl ActiveGstWarp {
    pub fn start(_setup: &WarpSetup) -> Result<Self, String> {
        Err("GPU ripple warp is not available on Windows".to_string())
    }

    pub fn poll_bus_error(&self) -> Option<String> {
        None
    }

    pub fn stop(self) {}

    pub fn abort(&mut self) {}
}
