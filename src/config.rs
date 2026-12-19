//! Persistent local settings (BT profile nicknames) stored in `%APPDATA%\cornix-health\config.txt`.

use std::fs;
use std::path::PathBuf;

pub const BT_SLOTS: usize = 3;

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub bt_names: [String; BT_SLOTS],
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            bt_names: [
                "メイン PC".to_string(),
                "サブデバイス 1".to_string(),
                "サブデバイス 2".to_string(),
            ],
        }
    }
}

impl AppConfig {
    pub fn load() -> Self {
        let mut cfg = Self::default();
        let Some(path) = config_path() else {
            return cfg;
        };
        let Ok(content) = fs::read_to_string(path) else {
            return cfg;
        };
        for line in content.lines() {
            if let Some((key, val)) = line.split_once('=') {
                let key = key.trim();
                let val = val.trim();
                if let Some(idx_str) = key.strip_prefix("bt") {
                    if let Ok(idx) = idx_str.parse::<usize>() {
                        if idx < BT_SLOTS {
                            cfg.bt_names[idx] = val.to_string();
                        }
                    }
                }
            }
        }
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_path().ok_or_else(|| "APPDATA が取得できません".to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = String::new();
        for (i, name) in self.bt_names.iter().enumerate() {
            let clean = name.replace(['\r', '\n'], " ");
            out.push_str(&format!("bt{i}={clean}\n"));
        }
        fs::write(&path, out).map_err(|e| e.to_string())
    }
}

fn config_path() -> Option<PathBuf> {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join("cornix-health").join("config.txt"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join("cornix-health").join("config.txt"))
}
