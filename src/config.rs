//! Persistent local settings stored in `%APPDATA%\cornix-health\config.txt`.

use std::fs;
use std::path::PathBuf;

pub const BT_SLOTS: usize = 3;
pub const LAYER_COUNT: usize = 10;

pub const LAYER_PALETTE_NAMES: [&str; 6] = ["青", "緑", "黄", "紫", "水", "赤"];

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub bt_names: [String; BT_SLOTS],
    pub layer_names: [String; LAYER_COUNT],
    pub layer_colors: [u8; LAYER_COUNT],
    pub notify_low_battery: bool,
    pub low_battery_threshold: u8,
    pub central_delay_ms: u8,
    pub led_brightness: u8,
    /// Brightness of the charging lamp alone (0..=100)
    pub charge_brightness: u8,
    /// Bitmask: bit0=BT switch, bit1=USB connect, bit2=Modifiers
    pub led_flags: u8,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            bt_names: [
                "メイン PC".to_string(),
                "サブデバイス 1".to_string(),
                "サブデバイス 2".to_string(),
            ],
            layer_names: [
                "Base".to_string(),
                "数字".to_string(),
                "矢印".to_string(),
                "記号".to_string(),
                "F / BT".to_string(),
                "数字ロック".to_string(),
                "記号ロック".to_string(),
                "".to_string(),
                "".to_string(),
                "".to_string(),
            ],
            // 0=Blue, 1=Green, 2=Amber, 3=Purple, 4=Cyan, 5=Red
            layer_colors: [0, 4, 1, 2, 5, 4, 2, 3, 3, 3],
            notify_low_battery: true,
            low_battery_threshold: 20,
            central_delay_ms: 5,
            led_brightness: 50,
            charge_brightness: 50,
            led_flags: 0x07,
        }
    }
}

impl AppConfig {
    pub fn layer_display_name(&self, layer: u8) -> String {
        let idx = layer as usize;
        if idx >= LAYER_COUNT {
            return format!("L{layer}");
        }
        let name = self.layer_names[idx].trim();
        if name.is_empty() {
            format!("L{layer}")
        } else {
            format!("L{layer} {name}")
        }
    }

    pub fn load() -> Self {
        let mut cfg = Self::default();
        let Some(path) = config_path() else {
            return cfg;
        };
        let Ok(content) = fs::read_to_string(path) else {
            return cfg;
        };
        for line in content.lines() {
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();

            if let Some(idx_str) = key.strip_prefix("bt") {
                if let Ok(idx) = idx_str.parse::<usize>() {
                    if idx < BT_SLOTS {
                        cfg.bt_names[idx] = val.to_string();
                    }
                }
            } else if let Some(rest) = key.strip_prefix("layer") {
                if let Some(idx_str) = rest.strip_suffix("_name") {
                    if let Ok(idx) = idx_str.parse::<usize>() {
                        if idx < LAYER_COUNT {
                            cfg.layer_names[idx] = val.to_string();
                        }
                    }
                } else if let Some(idx_str) = rest.strip_suffix("_color") {
                    if let Ok(idx) = idx_str.parse::<usize>() {
                        if idx < LAYER_COUNT {
                            if let Ok(c) = val.parse::<u8>() {
                                cfg.layer_colors[idx] = c % (LAYER_PALETTE_NAMES.len() as u8);
                            }
                        }
                    }
                }
            } else if key == "notify_low_battery" {
                cfg.notify_low_battery = matches!(val, "1" | "true" | "yes");
            } else if key == "low_battery_threshold" {
                if let Ok(t) = val.parse::<u8>() {
                    cfg.low_battery_threshold = t.clamp(5, 50);
                }
            } else if key == "central_delay_ms" {
                if let Ok(ms) = val.parse::<u8>() {
                    cfg.central_delay_ms = ms.min(20);
                }
            } else if key == "led_brightness" {
                if let Ok(b) = val.parse::<u8>() {
                    cfg.led_brightness = b.min(100);
                }
            } else if key == "charge_brightness" {
                if let Ok(b) = val.parse::<u8>() {
                    cfg.charge_brightness = b.min(100);
                }
            } else if key == "led_flags" {
                if let Ok(f) = val.parse::<u8>() {
                    cfg.led_flags = f & 0x07;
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
            let clean = sanitize(name);
            out.push_str(&format!("bt{i}={clean}\n"));
        }
        for i in 0..LAYER_COUNT {
            let clean = sanitize(&self.layer_names[i]);
            out.push_str(&format!("layer{i}_name={clean}\n"));
            out.push_str(&format!("layer{i}_color={}\n", self.layer_colors[i]));
        }
        out.push_str(&format!(
            "notify_low_battery={}\n",
            u8::from(self.notify_low_battery)
        ));
        out.push_str(&format!(
            "low_battery_threshold={}\n",
            self.low_battery_threshold
        ));
        out.push_str(&format!("central_delay_ms={}\n", self.central_delay_ms));
        out.push_str(&format!("led_brightness={}\n", self.led_brightness));
        out.push_str(&format!("charge_brightness={}\n", self.charge_brightness));
        out.push_str(&format!("led_flags={}\n", self.led_flags));
        fs::write(&path, out).map_err(|e| e.to_string())
    }
}

fn sanitize(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

fn config_path() -> Option<PathBuf> {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join("cornix-health").join("config.txt"));
    }
    std::env::var_os("HOME").map(|h| {
        PathBuf::from(h)
            .join(".config")
            .join("cornix-health")
            .join("config.txt")
    })
}
