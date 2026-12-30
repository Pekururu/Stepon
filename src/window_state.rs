//! Remembers Stepon's window size, position, and maximized state across restarts.

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

pub const DEFAULT_WIDTH: f32 = 1280.0;
pub const DEFAULT_HEIGHT: f32 = 860.0;
pub const MIN_WIDTH: f32 = 1160.0;
pub const MIN_HEIGHT: f32 = 640.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub width: f32,
    pub height: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

impl WindowState {
    fn clamped(mut self) -> Self {
        if !self.width.is_finite() || self.width < MIN_WIDTH {
            self.width = DEFAULT_WIDTH;
        }
        if !self.height.is_finite() || self.height < MIN_HEIGHT {
            self.height = DEFAULT_HEIGHT;
        }
        if self.x.is_some_and(|v| !v.is_finite()) || self.y.is_some_and(|v| !v.is_finite()) {
            self.x = None;
            self.y = None;
        }
        self
    }
}

pub fn load(folder: &Path) -> WindowState {
    fs::read_to_string(folder.join("window_state.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<WindowState>(&text).ok())
        .map(WindowState::clamped)
        .unwrap_or_default()
}

pub fn save(folder: &Path, state: &WindowState) {
    let path = folder.join("window_state.json");
    let tmp = path.with_extension("tmp");
    if let Ok(json) = serde_json::to_string_pretty(state)
        && fs::create_dir_all(folder).is_ok()
        && fs::write(&tmp, json).is_ok()
    {
        let _ = fs::rename(&tmp, &path);
    }
}
