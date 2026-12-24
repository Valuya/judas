//! What the application remembers between runs, the password excepted.

use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;

use gtk::glib;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where the camera was last seen.
    pub address: Option<SocketAddr>,
    pub high_definition: bool,
    pub muted: bool,
    pub saves_battery: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            address: None,
            high_definition: true,
            muted: true,
            saves_battery: true,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        fs::read_to_string(path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let path = path();
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(path, serde_json::to_string_pretty(self)?)
    }
}

fn path() -> PathBuf {
    glib::user_config_dir().join("poulailler/settings.json")
}
