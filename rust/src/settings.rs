//! Persisted preferences, stored as JSON in the platform config directory.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn title(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Accent {
    #[default]
    Red,
    Blue,
    Green,
    Orange,
    Purple,
}

impl Accent {
    pub const ALL: [Accent; 5] = [
        Accent::Red,
        Accent::Blue,
        Accent::Green,
        Accent::Orange,
        Accent::Purple,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Accent::Red => "Red",
            Accent::Blue => "Blue",
            Accent::Green => "Green",
            Accent::Orange => "Orange",
            Accent::Purple => "Purple",
        }
    }

    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Accent::Red => (0xE5, 0x39, 0x35),
            Accent::Blue => (0x1E, 0x88, 0xE5),
            Accent::Green => (0x43, 0xA0, 0x47),
            Accent::Orange => (0xFB, 0x8C, 0x00),
            Accent::Purple => (0x8E, 0x24, 0xAA),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub simple_mode: bool,
    pub appearance: Appearance,
    pub accent: Accent,
    pub show_estimates: bool,
    pub check_ffmpeg_on_launch: bool,
    pub ask_before_replace: bool,
    /// Last used quality preset, kept by name so settings survive upgrades.
    pub last_preset: String,
    pub last_encoder: String,
    pub last_resolution: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            simple_mode: true,
            appearance: Appearance::System,
            accent: Accent::Red,
            show_estimates: true,
            check_ffmpeg_on_launch: true,
            ask_before_replace: true,
            last_preset: "Balanced".into(),
            last_encoder: "Hardware H.264".into(),
            last_resolution: "Original".into(),
        }
    }
}

impl Settings {
    pub fn config_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("com", "desmondk", "Squeeze")
            .map(|dirs| dirs.config_dir().join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }
}
