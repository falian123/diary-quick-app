use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Obsidian Daily directory. Empty means DIARY_DIR env must be set.
    pub diary_dir: String,
    /// Global hotkey to show/hide the window, e.g. "Ctrl+Alt+D" / "Super+Alt+D". Empty = disabled.
    pub global_hotkey: String,
    /// Global hotkey to open the settings window directly. Empty = disabled.
    pub settings_hotkey: String,
    /// Global hotkey to toggle always-on-top. Empty = disabled.
    /// `toggle_topmost_key` was the old in-window name; accepted as an alias when reading old configs.
    #[serde(alias = "toggle_topmost_key")]
    pub topmost_hotkey: String,
    /// In-window key to submit and hide. Empty = disabled.
    pub submit_key: String,
    /// In-window key to submit without hiding. Empty = disabled.
    pub submit_keep_open_key: String,
    /// In-window key to insert a newline. Empty = disabled.
    pub newline_key: String,
    /// In-window key to clear the current draft. Empty = disabled.
    pub clear_draft_key: String,
    /// In-window key to hide while keeping the draft. Empty = disabled.
    pub hide_key: String,
    pub always_on_top: bool,
    pub hide_on_submit: bool,
    pub tray_icon: bool,
    /// Legacy fields kept for config compatibility; no longer read by the UI.
    pub window_width: f32,
    pub window_height: f32,
}

impl Default for Config {
    fn default() -> Self {
        let global_hotkey = "DoubleCtrl".to_string();
        #[cfg(target_os = "macos")]
        let settings_hotkey = "Super+Alt+S".to_string();
        #[cfg(not(target_os = "macos"))]
        let settings_hotkey = "Ctrl+Alt+S".to_string();
        #[cfg(target_os = "macos")]
        let topmost_hotkey = "Super+Alt+T".to_string();
        #[cfg(not(target_os = "macos"))]
        let topmost_hotkey = "Ctrl+Alt+T".to_string();

        Self {
            diary_dir: String::new(),
            global_hotkey,
            settings_hotkey,
            topmost_hotkey,
            submit_key: "Enter".to_string(),
            submit_keep_open_key: "Ctrl+Enter".to_string(),
            newline_key: "Shift+Enter".to_string(),
            clear_draft_key: "Ctrl+Shift+Backspace".to_string(),
            hide_key: "Esc".to_string(),
            always_on_top: false,
            hide_on_submit: true,
            tray_icon: true,
            window_width: 420.0,
            window_height: 180.0,
        }
    }
}

impl Config {
    pub fn config_path() -> PathBuf {
        // macOS：配置与状态放在用户目录的 Application Support 下，
        // 不写进 .app 包内部（避免破坏包签名、避免重装覆盖配置）。
        #[cfg(target_os = "macos")]
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library/Application Support/diary-quick/diary-config.json");
        }
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("diary-config.json")))
            .unwrap_or_else(|| PathBuf::from("diary-config.json"))
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Self>(text.trim_start_matches('\u{feff}')) {
                Ok(mut cfg) => {
                    // 旧默认的呼出键（Ctrl+Alt+D / Super+Alt+D）迁移为双击 Ctrl。
                    if matches!(cfg.global_hotkey.as_str(), "Ctrl+Alt+D" | "Super+Alt+D") {
                        cfg.global_hotkey = "DoubleCtrl".to_string();
                    }
                    cfg
                }
                Err(e) => {
                    eprintln!("配置解析失败 {}: {}", path.display(), e);
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    /// 写回全部已知字段，同时保留配置文件里我们不认识的键；先写临时文件再替换。
    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::config_path();
        let existing = std::fs::read_to_string(&path).ok();
        let parsed = existing
            .as_deref()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok());
        // 原文件存在但读不成 JSON（BOM/手改坏/被占用）时先留一份原样备份，绝不悄悄覆盖。
        if let Some(orig) = &existing {
            if parsed.is_none() {
                let _ = std::fs::write(path.with_extension("json.bak"), orig);
            }
        }
        let mut value: serde_json::Value =
            parsed.unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
        let obj = match value.as_object_mut() {
            Some(o) => o,
            None => {
                value = serde_json::Value::Object(serde_json::Map::new());
                value.as_object_mut().unwrap()
            }
        };
        if let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(self) {
            for (k, v) in fields {
                obj.insert(k, v);
            }
        }
        obj.remove("toggle_topmost_key");
        let text = serde_json::to_string_pretty(&value).unwrap_or_default();
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }

    pub fn effective_diary_dir(&self) -> Option<PathBuf> {
        if let Ok(env_dir) = std::env::var("DIARY_DIR") {
            let trimmed = env_dir.trim();
            if !trimmed.is_empty() {
                return Some(expand_tilde(trimmed));
            }
        }
        let trimmed = self.diary_dir.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(expand_tilde(trimmed))
        }
    }
}

/// 把设置里填的目录字符串展开成真实路径（支持 `~/` 与 `~\`）。
pub fn expand_diary_dir(s: &str) -> PathBuf {
    expand_tilde(s.trim())
}

fn expand_tilde(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        if let Some(home) = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
        {
            return home.join(rest);
        }
    }
    PathBuf::from(s)
}

/// Parse a simple in-window key combo such as "Ctrl+Enter", "Shift+Enter", "Esc", "F2".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
    pub key: egui::Key,
}

impl KeyCombo {
    pub fn parse(s: &str) -> Option<Self> {
        let mut ctrl = false;
        let mut shift = false;
        let mut alt = false;
        let mut super_key = false;
        let mut name: Option<egui::Key> = None;
        for part in s.split('+') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "shift" => shift = true,
                "alt" | "option" => alt = true,
                "super" | "cmd" | "command" | "win" | "meta" => super_key = true,
                other => match egui_key_from_name(other) {
                    Some(k) => name = Some(k),
                    None => return None,
                },
            }
        }
        Some(Self {
            ctrl,
            shift,
            alt,
            super_key,
            key: name?,
        })
    }

    pub fn matches(&self, key: egui::Key, modifiers: &egui::Modifiers) -> bool {
        self.key == key
            && modifiers.ctrl == self.ctrl
            && modifiers.shift == self.shift
            && modifiers.alt == self.alt
            && modifiers.mac_cmd == self.super_key
    }

    /// 组合键的显示写法：每个部分用 " + " 连接。
    pub fn display(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.super_key {
            parts.push("Super".to_string());
        }
        parts.push(key_display_name(self.key).to_string());
        parts.join(" + ")
    }

    /// 是否有修饰键（Ctrl/Alt/Shift/Super 之一）。
    pub fn has_modifier(&self) -> bool {
        self.ctrl || self.shift || self.alt || self.super_key
    }

    /// 无空格的规范写法，用于保存与比较（如 "Ctrl+Alt+S"）。
    pub fn canonical(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.super_key {
            parts.push("Super".to_string());
        }
        parts.push(key_canonical_name(self.key).to_string());
        parts.join("+")
    }

    /// 转为 egui 的键盘快捷键（用于 TextEdit::return_key 等场景）。
    pub fn to_shortcut(&self) -> egui::KeyboardShortcut {
        let mut mods = egui::Modifiers::NONE;
        mods.alt = self.alt;
        mods.shift = self.shift;
        if self.ctrl {
            mods.ctrl = true;
            mods.command = true;
        }
        if self.super_key {
            mods.mac_cmd = true;
            if cfg!(target_os = "macos") {
                mods.command = true;
            }
        }
        egui::KeyboardShortcut::new(mods, self.key)
    }
}

pub fn key_display_name(key: egui::Key) -> &'static str {
    use egui::Key as K;
    match key {
        K::ArrowUp => "↑",
        K::ArrowDown => "↓",
        K::ArrowLeft => "←",
        K::ArrowRight => "→",
        K::Enter => "Enter",
        K::Escape => "Esc",
        K::Space => "Space",
        K::Backspace => "Backspace",
        K::Delete => "Delete",
        K::Tab => "Tab",
        other => key_canonical_name(other),
    }
}

/// 与 egui_key_from_name 互逆的规范名。
pub fn key_canonical_name(key: egui::Key) -> &'static str {
    use egui::Key as K;
    match key {
        K::A => "A",
        K::B => "B",
        K::C => "C",
        K::D => "D",
        K::E => "E",
        K::F => "F",
        K::G => "G",
        K::H => "H",
        K::I => "I",
        K::J => "J",
        K::K => "K",
        K::L => "L",
        K::M => "M",
        K::N => "N",
        K::O => "O",
        K::P => "P",
        K::Q => "Q",
        K::R => "R",
        K::S => "S",
        K::T => "T",
        K::U => "U",
        K::V => "V",
        K::W => "W",
        K::X => "X",
        K::Y => "Y",
        K::Z => "Z",
        K::Num0 => "0",
        K::Num1 => "1",
        K::Num2 => "2",
        K::Num3 => "3",
        K::Num4 => "4",
        K::Num5 => "5",
        K::Num6 => "6",
        K::Num7 => "7",
        K::Num8 => "8",
        K::Num9 => "9",
        K::F1 => "F1",
        K::F2 => "F2",
        K::F3 => "F3",
        K::F4 => "F4",
        K::F5 => "F5",
        K::F6 => "F6",
        K::F7 => "F7",
        K::F8 => "F8",
        K::F9 => "F9",
        K::F10 => "F10",
        K::F11 => "F11",
        K::F12 => "F12",
        K::F13 => "F13",
        K::F14 => "F14",
        K::F15 => "F15",
        K::F16 => "F16",
        K::F17 => "F17",
        K::F18 => "F18",
        K::F19 => "F19",
        K::F20 => "F20",
        K::F21 => "F21",
        K::F22 => "F22",
        K::F23 => "F23",
        K::F24 => "F24",
        K::Space => "Space",
        K::Enter => "Enter",
        K::Tab => "Tab",
        K::Backspace => "Backspace",
        K::Delete => "Delete",
        K::Insert => "Insert",
        K::Home => "Home",
        K::End => "End",
        K::PageUp => "PageUp",
        K::PageDown => "PageDown",
        K::ArrowUp => "ArrowUp",
        K::ArrowDown => "ArrowDown",
        K::ArrowLeft => "ArrowLeft",
        K::ArrowRight => "ArrowRight",
        K::Minus => "-",
        K::Equals => "=",
        K::Comma => ",",
        K::Period => ".",
        K::Slash => "/",
        K::Backslash => "\\",
        K::Semicolon => ";",
        K::Quote => "'",
        K::Backtick => "`",
        K::OpenBracket => "[",
        K::CloseBracket => "]",
        K::Escape => "Esc",
        _ => "?",
    }
}

/// 把 egui 的按键名解析回 Key。接受规范名及常见别名（不区分大小写）。
pub fn egui_key_from_name(name: &str) -> Option<egui::Key> {
    use egui::Key as K;
    let lower = name.trim().to_ascii_lowercase();
    Some(match lower.as_str() {
        "a" => K::A,
        "b" => K::B,
        "c" => K::C,
        "d" => K::D,
        "e" => K::E,
        "f" => K::F,
        "g" => K::G,
        "h" => K::H,
        "i" => K::I,
        "j" => K::J,
        "k" => K::K,
        "l" => K::L,
        "m" => K::M,
        "n" => K::N,
        "o" => K::O,
        "p" => K::P,
        "q" => K::Q,
        "r" => K::R,
        "s" => K::S,
        "t" => K::T,
        "u" => K::U,
        "v" => K::V,
        "w" => K::W,
        "x" => K::X,
        "y" => K::Y,
        "z" => K::Z,
        "0" => K::Num0,
        "1" => K::Num1,
        "2" => K::Num2,
        "3" => K::Num3,
        "4" => K::Num4,
        "5" => K::Num5,
        "6" => K::Num6,
        "7" => K::Num7,
        "8" => K::Num8,
        "9" => K::Num9,
        "f1" => K::F1,
        "f2" => K::F2,
        "f3" => K::F3,
        "f4" => K::F4,
        "f5" => K::F5,
        "f6" => K::F6,
        "f7" => K::F7,
        "f8" => K::F8,
        "f9" => K::F9,
        "f10" => K::F10,
        "f11" => K::F11,
        "f12" => K::F12,
        "f13" => K::F13,
        "f14" => K::F14,
        "f15" => K::F15,
        "f16" => K::F16,
        "f17" => K::F17,
        "f18" => K::F18,
        "f19" => K::F19,
        "f20" => K::F20,
        "f21" => K::F21,
        "f22" => K::F22,
        "f23" => K::F23,
        "f24" => K::F24,
        "space" | "spacebar" => K::Space,
        "enter" | "return" => K::Enter,
        "esc" | "escape" => K::Escape,
        "tab" => K::Tab,
        "backspace" => K::Backspace,
        "delete" | "del" => K::Delete,
        "insert" | "ins" => K::Insert,
        "home" => K::Home,
        "end" => K::End,
        "pageup" | "pgup" | "page up" => K::PageUp,
        "pagedown" | "pgdn" | "page down" => K::PageDown,
        "arrowup" | "up" | "↑" => K::ArrowUp,
        "arrowdown" | "down" | "↓" => K::ArrowDown,
        "arrowleft" | "left" | "←" => K::ArrowLeft,
        "arrowright" | "right" | "→" => K::ArrowRight,
        "minus" | "-" => K::Minus,
        "equal" | "equals" | "=" => K::Equals,
        "comma" | "," => K::Comma,
        "period" | "dot" | "." => K::Period,
        "slash" | "/" => K::Slash,
        "backslash" | "\\" => K::Backslash,
        "semicolon" | ";" => K::Semicolon,
        "quote" | "'" => K::Quote,
        "backquote" | "backtick" | "`" => K::Backtick,
        "bracketleft" | "openbracket" | "[" => K::OpenBracket,
        "bracketright" | "closebracket" | "]" => K::CloseBracket,
        _ => return None,
    })
}
