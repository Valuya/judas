//! What the application remembers between runs, the password excepted.

use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;

use gtk::glib;
use serde::{Deserialize, Serialize};
use tapo_stream::cloud::AppKeys;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where the camera was last seen.
    pub address: Option<SocketAddr>,
    pub high_definition: bool,
    pub muted: bool,
    pub saves_battery: bool,
    /// How TP-Link recognises this computer.
    pub terminal: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            address: None,
            high_definition: true,
            muted: true,
            saves_battery: true,
            terminal: None,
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

/// The keys that sign requests to TP-Link's cloud, if the user provided them.
pub fn app_keys() -> Option<AppKeys> {
    AppKeys::parse(&fs::read_to_string(app_keys_path()).ok()?)
}

pub fn app_keys_path() -> PathBuf {
    glib::user_config_dir().join("judas/tapo-app.json")
}

fn path() -> PathBuf {
    glib::user_config_dir().join("judas/settings.json")
}
