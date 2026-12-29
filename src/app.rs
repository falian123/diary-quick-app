use crate::config::{Config, KeyCombo};
use crate::diary;
use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey, Modifiers as GModifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const HIDDEN_POS: [f32; 2] = [-32000.0, -32000.0];
const STATE_FILE: &str = "diary-state.json";

const FONT_SIZE: f32 = 16.0;
const PAD_X: f32 = 16.0;
const PAD_Y: f32 = 6.0;
const DRAG_H: f32 = 24.0;
const HINT_H: f32 = 24.0;
const MIN_BOX_W: f32 = 300.0;
const MAX_BOX_W: f32 = 560.0;
const MAX_ROWS: usize = 10;

pub const MIN_WINDOW_W: f32 = MIN_BOX_W;
pub const MIN_WINDOW_H: f32 = 88.0;

const SETTINGS_W: f32 = 520.0;
const SETTINGS_H: f32 = 720.0;
const SETTINGS_TITLE_H: f32 = 54.0;
const SETTINGS_STATUS_H: f32 = 30.0;
const ROW_H: f32 = 42.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Input,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RecTarget {
    GlobalShow,
    GlobalSettings,
    GlobalTopmost,
    Submit,
    SubmitKeep,
    Newline,
    Clear,
    Hide,
}

impl RecTarget {
    fn is_global(self) -> bool {
        matches!(
            self,
            Self::GlobalShow | Self::GlobalSettings | Self::GlobalTopmost
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsAction {
    None,
    StartRecording(RecTarget),
    ResetDefaults,
}

const GLOBAL_ROWS: [(&str, RecTarget); 3] = [
    ("显示 / 隐藏速记窗", RecTarget::GlobalShow),
    ("打开设置窗口", RecTarget::GlobalSettings),
    ("切换窗口总在最前", RecTarget::GlobalTopmost),
];

const INWINDOW_ROWS: [(&str, RecTarget); 5] = [
    ("提交", RecTarget::Submit),
    ("提交但不收起", RecTarget::SubmitKeep),
    ("换行", RecTarget::Newline),
    ("清空草稿", RecTarget::Clear),
    ("隐藏窗口（保留草稿）", RecTarget::Hide),
];

const PREF_ROWS: [(&str, u8); 3] = [
    ("提交后自动收起窗口", 0),
    ("窗口总在最前", 1),
    ("显示托盘图标（重启后生效）", 2),
];

fn default_value(t: RecTarget) -> &'static str {
    match t {
        RecTarget::GlobalShow => "DoubleCtrl",
        RecTarget::GlobalSettings => {
            if cfg!(target_os = "macos") {
                "Super+Alt+S"
            } else {
                "Ctrl+Alt+S"
            }
        }
        RecTarget::GlobalTopmost => {
            if cfg!(target_os = "macos") {
                "Super+Alt+T"
            } else {
                "Ctrl+Alt+T"
            }
        }
        RecTarget::Submit => "Enter",
        RecTarget::SubmitKeep => "Ctrl+Enter",
        RecTarget::Newline => "Shift+Enter",
        RecTarget::Clear => "Ctrl+Shift+Backspace",
        RecTarget::Hide => "Esc",
    }
}

/// 恢复默认设置：重置快捷键与偏好，保留日记目录，避免恢复默认后无法写入。
fn restored_defaults(current: &Config) -> Config {
    let mut defaults = Config::default();
    defaults.diary_dir = current.diary_dir.clone();
    defaults
}

enum UiCmd {
    Toggle,
    OpenSettings,
    ToggleTopmost,
    Quit,
}

enum WriteEvent {
    Ok {
        hide_after: bool,
        info: diary::AppendInfo,
        content: String,
    },
    Err(String, String),
}

/// 刚成功写入、可撤回的一条记录（仅本次运行内保存在内存中）。
struct LastWrite {
    info: diary::AppendInfo,
    content: String,
}

/// 提交（Commit）结束后短时间内的回车忽略窗口：
/// 输入法用回车上屏英文时，按键事件可能比 Commit 晚一帧到达。
const IME_COMMIT_GUARD: Duration = Duration::from_millis(150);

/// 跨帧跟踪输入法组字状态。单看“这一帧有没有 IME 事件”不够：
/// 组字期间（Preedit 已发生、本帧只有回车）会被当成普通回车直接提交。
#[derive(Default)]
struct ImeTracker {
    composing: bool,
    committed_at: Option<Instant>,
}

impl ImeTracker {
    fn reset(&mut self) {
        self.composing = false;
        self.committed_at = None;
    }

    /// 观察本帧事件，返回本帧是否应屏蔽提交类快捷键。
    fn should_block(&mut self, events: &[egui::Event], now: Instant) -> bool {
        let mut saw_ime = false;
        for e in events {
            if let egui::Event::Ime(ime) = e {
                saw_ime = true;
                match ime {
                    egui::ImeEvent::Preedit(s) => self.composing = !s.is_empty(),
                    egui::ImeEvent::Commit(_) => {
                        self.composing = false;
                        self.committed_at = Some(now);
                    }
                    egui::ImeEvent::Disabled => {
                        self.composing = false;
                        self.committed_at = Some(now);
                    }
                    egui::ImeEvent::Enabled => {}
                }
            }
        }
        if saw_ime || self.composing {
            return true;
        }
        match self.committed_at {
            Some(t) => now.saturating_duration_since(t) < IME_COMMIT_GUARD,
            None => false,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
struct UiState {
    pos: Option<[f32; 2]>,
    settings_pos: Option<[f32; 2]>,
}

fn load_state() -> UiState {
    let path = Config::config_path().with_file_name(STATE_FILE);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_state(state: &UiState) {
    let path = Config::config_path().with_file_name(STATE_FILE);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(state) {
        let _ = std::fs::write(path, text);
    }
}

/// winit 在托盘菜单的模态消息循环里会吞掉 `request_repaint` 的唤醒，
/// 所以再由工作线程直接给主窗 post 一条 WM_PAINT（在模态循环中也会被派发）。
fn post_wake(hwnd: &Arc<Mutex<isize>>) {
    #[cfg(windows)]
    {
        let h = *hwnd.lock().unwrap();
        if h != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    h as windows_sys::Win32::Foundation::HWND,
                    windows_sys::Win32::UI::WindowsAndMessaging::WM_PAINT,
                    0,
                    0,
                );
            }
        }
    }
    #[cfg(not(windows))]
    let _ = hwnd;
}

fn wake_thread(ctx: &egui::Context, hwnd: &Arc<Mutex<isize>>) {
    ctx.request_repaint();
    post_wake(hwnd);
}

/// 热键切换的判据：只有窗口已经显示且当前确实拥有焦点时才隐藏；
/// 窗口被其他程序盖住/切走时，再按热键应当重新拉到前台。
fn should_hide_on_toggle(gui_visible: bool, focused: bool) -> bool {
    gui_visible && focused
}

/// Windows 的前台锁会拒绝普通 SetForegroundWindow 请求：热键刚把窗口拉回来时，
/// `ViewportCommand::Focus` 可能被系统忽略，表现为「按了热键窗口却不出来」。
/// 这里在窗口已移到屏幕内之后，借前台线程输入队列把焦点强制抢回来。
#[cfg(windows)]
fn force_foreground(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let h = hwnd as HWND;
    if h.is_null() {
        return;
    }
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        if GetForegroundWindow() == h {
            return;
        }
        let fg = GetForegroundWindow();
        let fg_tid = if fg.is_null() {
            0
        } else {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        };
        let cur_tid = GetCurrentThreadId();
        let attached = fg_tid != 0
            && fg_tid != cur_tid
            && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
        BringWindowToTop(h);
        SetForegroundWindow(h);
        SetFocus(h);
        if attached {
            AttachThreadInput(cur_tid, fg_tid, 0);
        }
    }
}

mod colors {
    use eframe::egui::Color32;
    pub const BG: Color32 = Color32::from_rgb(253, 253, 254);
    pub const PAGE: Color32 = Color32::from_rgb(244, 246, 249);
    pub const BG_BORDER: Color32 = Color32::from_rgb(226, 229, 235);
    pub const INPUT_BG: Color32 = Color32::from_rgb(243, 245, 248);
    pub const INPUT_BORDER: Color32 = Color32::from_rgb(229, 232, 238);
    pub const CARD: Color32 = Color32::WHITE;
    pub const CARD_BORDER: Color32 = Color32::from_rgb(231, 234, 240);
    pub const DIVIDER: Color32 = Color32::from_rgb(238, 240, 244);
    pub const TEXT: Color32 = Color32::from_rgb(24, 28, 36);
    pub const MUTED: Color32 = Color32::from_rgb(100, 108, 122);
    pub const FAINT: Color32 = Color32::from_rgb(148, 156, 170);
    pub const ACCENT: Color32 = Color32::from_rgb(79, 99, 240);
    pub const ACCENT_LIGHT: Color32 = Color32::from_rgb(108, 126, 245);
    pub const PILL_BG: Color32 = Color32::from_rgb(243, 245, 248);
    pub const PILL_BG_HOVER: Color32 = Color32::from_rgb(233, 236, 242);
    pub const PILL_BORDER: Color32 = Color32::from_rgb(224, 228, 235);
    pub const ERROR: Color32 = Color32::from_rgb(214, 69, 69);
    pub const OK: Color32 = Color32::from_rgb(28, 132, 92);
    pub const SWITCH_OFF_BG: Color32 = Color32::from_rgb(212, 217, 226);
    pub const SWITCH_OFF_BORDER: Color32 = Color32::from_rgb(212, 217, 226);
    pub const CHECK_MARK: Color32 = Color32::WHITE;
}

#[cfg(windows)]
fn map_font_file(path: &str) -> Option<&'static [u8]> {
    use std::os::windows::io::AsRawHandle;
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 || len > usize::MAX as u64 {
        return None;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileMappingW(
            hfile: *mut core::ffi::c_void,
            attrs: *mut core::ffi::c_void,
            protect: u32,
            max_hi: u32,
            max_lo: u32,
            name: *const u16,
        ) -> *mut core::ffi::c_void;
        fn MapViewOfFile(
            mapping: *mut core::ffi::c_void,
            access: u32,
            off_hi: u32,
            off_lo: u32,
            bytes: usize,
        ) -> *mut core::ffi::c_void;
    }
    unsafe {
        // PAGE_READONLY + FILE_MAP_READ：整个字体文件只读映射，映射随进程存活，
        // egui 用 FontData::from_static 直接借用，不再把 10MB 字体复制进堆。
        let mapping = CreateFileMappingW(
            file.as_raw_handle(),
            std::ptr::null_mut(),
            0x02,
            0,
            0,
            std::ptr::null(),
        );
        if mapping.is_null() {
            return None;
        }
        let ptr = MapViewOfFile(mapping, 0x0004, 0, 0, 0);
        if ptr.is_null() {
            return None;
        }
        Some(std::slice::from_raw_parts(ptr as *const u8, len as usize))
    }
}

pub fn setup_fonts(ctx: &egui::Context) {
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/System/Library/Fonts/PingFang.ttc",
            "/Library/Fonts/Arial Unicode.ttf",
        ]
    } else {
        &[
            "C:\\Windows\\Fonts\\simhei.ttf",
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\simsun.ttc",
        ]
    };
    for path in candidates {
        #[cfg(windows)]
        let data = match map_font_file(path) {
            Some(bytes) => egui::FontData::from_static(bytes),
            None => match std::fs::read(path) {
                Ok(bytes) => egui::FontData::from_owned(bytes),
                Err(_) => continue,
            },
        };
        #[cfg(not(windows))]
        let data = match std::fs::read(path) {
            Ok(bytes) => egui::FontData::from_owned(bytes),
            Err(_) => continue,
        };
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("diary_cjk".to_owned(), data.into());
        fonts
            .families
            .get_mut(&egui::FontFamily::Proportional)
            .unwrap()
            .insert(0, "diary_cjk".to_owned());
        fonts
            .families
            .get_mut(&egui::FontFamily::Monospace)
            .unwrap()
            .push("diary_cjk".to_owned());
        ctx.set_fonts(fonts);
        return;
    }
}

fn apply_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::light();
    v.override_text_color = Some(colors::TEXT);
    v.selection.bg_fill = egui::Color32::from_rgba_unmultiplied(55, 110, 180, 80);
    v.selection.stroke = egui::Stroke::new(1.0, colors::TEXT);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, colors::ACCENT);
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, colors::INPUT_BORDER);
    ctx.set_visuals(v);
}

struct HotkeyCtl {
    manager: GlobalHotKeyManager,
    ids: Arc<Mutex<[u32; 3]>>,
    registered: Vec<HotKey>,
}

impl HotkeyCtl {
    fn new(ids: Arc<Mutex<[u32; 3]>>) -> Option<Self> {
        GlobalHotKeyManager::new().ok().map(|manager| Self {
            manager,
            ids,
            registered: Vec::new(),
        })
    }

    fn suspend(&mut self) {
        for hk in self.registered.drain(..) {
            let _ = self.manager.unregister(hk);
        }
        if let Ok(mut ids) = self.ids.lock() {
            *ids = [0; 3];
        }
    }

    /// 依次注册 show / settings / topmost，返回各自是否注册成功（未配置为 None）。
    fn register_all(&mut self, keys: [Option<HotKey>; 3]) -> [Option<bool>; 3] {
        self.suspend();
        let mut result = [None; 3];
        for (i, hk) in keys.into_iter().enumerate() {
            if let Some(hk) = hk {
                let ok = self.manager.register(hk.clone()).is_ok();
                result[i] = Some(ok);
                if ok {
                    self.registered.push(hk);
                    if let Ok(mut ids) = self.ids.lock() {
                        ids[i] = hk.id();
                    }
                }
            }
        }
        result
    }
}

fn parse_global_hotkey(s: &str) -> Result<Option<HotKey>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let combo = KeyCombo::parse(s).ok_or_else(|| format!("无法识别的按键写法：{}", s))?;
    if !(combo.ctrl || combo.alt || combo.super_key) {
        return Err(format!("{} 至少要包含 Ctrl、Alt 或 Super 之一", s));
    }
    let code = global_code(combo.key).ok_or_else(|| format!("{} 不支持设为全局快捷键", s))?;
    let mut mods = GModifiers::empty();
    if combo.ctrl {
        mods |= GModifiers::CONTROL;
    }
    if combo.alt {
        mods |= GModifiers::ALT;
    }
    if combo.shift {
        mods |= GModifiers::SHIFT;
    }
    if combo.super_key {
        mods |= GModifiers::SUPER;
    }
    Ok(Some(HotKey::new(Some(mods), code)))
}

/// 全局呼出键：可以是普通组合键，或特殊值 "DoubleCtrl"（双击 Ctrl）。
enum GlobalKey {
    DoubleCtrl,
    Combo(HotKey),
}

fn parse_global_key(s: &str) -> Result<Option<GlobalKey>, String> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.eq_ignore_ascii_case("DoubleCtrl") {
        return Ok(Some(GlobalKey::DoubleCtrl));
    }
    parse_global_hotkey(t).map(|k| k.map(GlobalKey::Combo))
}

/// 配置值 → 界面显示文本；None 表示未设置或无法解析。
fn shortcut_label(value: &str, global: bool) -> Option<String> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    if global && v.eq_ignore_ascii_case("DoubleCtrl") {
        return Some("双击 Ctrl".to_string());
    }
    KeyCombo::parse(v).map(|c| c.display())
}

fn global_code(key: egui::Key) -> Option<Code> {
    use egui::Key as K;
    Some(match key {
        K::A => Code::KeyA,
        K::B => Code::KeyB,
        K::C => Code::KeyC,
        K::D => Code::KeyD,
        K::E => Code::KeyE,
        K::F => Code::KeyF,
        K::G => Code::KeyG,
        K::H => Code::KeyH,
        K::I => Code::KeyI,
        K::J => Code::KeyJ,
        K::K => Code::KeyK,
        K::L => Code::KeyL,
        K::M => Code::KeyM,
        K::N => Code::KeyN,
        K::O => Code::KeyO,
        K::P => Code::KeyP,
        K::Q => Code::KeyQ,
        K::R => Code::KeyR,
        K::S => Code::KeyS,
        K::T => Code::KeyT,
        K::U => Code::KeyU,
        K::V => Code::KeyV,
        K::W => Code::KeyW,
        K::X => Code::KeyX,
        K::Y => Code::KeyY,
        K::Z => Code::KeyZ,
        K::Num0 => Code::Digit0,
        K::Num1 => Code::Digit1,
        K::Num2 => Code::Digit2,
        K::Num3 => Code::Digit3,
        K::Num4 => Code::Digit4,
        K::Num5 => Code::Digit5,
        K::Num6 => Code::Digit6,
        K::Num7 => Code::Digit7,
        K::Num8 => Code::Digit8,
        K::Num9 => Code::Digit9,
        K::F1 => Code::F1,
        K::F2 => Code::F2,
        K::F3 => Code::F3,
        K::F4 => Code::F4,
        K::F5 => Code::F5,
        K::F6 => Code::F6,
        K::F7 => Code::F7,
        K::F8 => Code::F8,
        K::F9 => Code::F9,
        K::F10 => Code::F10,
        K::F11 => Code::F11,
        K::F12 => Code::F12,
        K::F13 => Code::F13,
        K::F14 => Code::F14,
        K::F15 => Code::F15,
        K::F16 => Code::F16,
        K::F17 => Code::F17,
        K::F18 => Code::F18,
        K::F19 => Code::F19,
        K::F20 => Code::F20,
        K::F21 => Code::F21,
        K::F22 => Code::F22,
        K::F23 => Code::F23,
        K::F24 => Code::F24,
        K::Space => Code::Space,
        K::Enter => Code::Enter,
        K::Escape => Code::Escape,
        K::Tab => Code::Tab,
        K::Backspace => Code::Backspace,
        K::Delete => Code::Delete,
        K::Insert => Code::Insert,
        K::Home => Code::Home,
        K::End => Code::End,
        K::PageUp => Code::PageUp,
        K::PageDown => Code::PageDown,
        K::ArrowUp => Code::ArrowUp,
        K::ArrowDown => Code::ArrowDown,
        K::ArrowLeft => Code::ArrowLeft,
        K::ArrowRight => Code::ArrowRight,
        K::Minus => Code::Minus,
        K::Equals => Code::Equal,
        K::Comma => Code::Comma,
        K::Period => Code::Period,
        K::Slash => Code::Slash,
        K::Backslash => Code::Backslash,
        K::Semicolon => Code::Semicolon,
        K::Quote => Code::Quote,
        K::Backtick => Code::Backquote,
        K::OpenBracket => Code::BracketLeft,
        K::CloseBracket => Code::BracketRight,
        _ => return None,
    })
}

fn center_on_screen(ctx: &egui::Context, w: f32, h: f32) -> [f32; 2] {
    let (mw, mh) = ctx.input(|i| {
        let v = i.viewport();
        (
            v.monitor_size.map(|s| s.x).unwrap_or(1920.0),
            v.monitor_size.map(|s| s.y).unwrap_or(1080.0),
        )
    });
    [((mw - w) * 0.5).max(0.0), ((mh - h) * 0.42).max(0.0)]
}

fn combo_matches(s: &str, key: egui::Key, mods: &egui::Modifiers) -> bool {
    KeyCombo::parse(s).is_some_and(|c| c.matches(key, mods))
}

fn is_plain_text_key(k: egui::Key) -> bool {
    use egui::Key as K;
    let n = crate::config::key_canonical_name(k);
    // 字母、数字、符号（规范名单个字符）以及导航/编辑键都不允许无修饰录制。
    n.chars().count() == 1
        || matches!(
            k,
            K::Space
                | K::Tab
                | K::Backspace
                | K::Delete
                | K::Insert
                | K::Home
                | K::End
                | K::PageUp
                | K::PageDown
                | K::ArrowUp
                | K::ArrowDown
                | K::ArrowLeft
                | K::ArrowRight
        )
}

pub struct DiaryApp {
    cfg: Config,
    mode: Mode,
    ui_state: UiState,
    ui_rx: mpsc::Receiver<UiCmd>,
    write_tx: mpsc::Sender<(String, bool)>,
    res_rx: mpsc::Receiver<WriteEvent>,
    draft: String,
    dir_edit: String,
    error: String,
    status: String,
    status_err: bool,
    recording: Option<RecTarget>,
    gui_visible: bool,
    focus_pending: bool,
    /// 等窗口位置/显隐命令都生效后的下一帧，再把系统焦点强制拉回来（Windows）。
    foreground_pending: bool,
    /// 启动时显示/隐藏热键注册失败：首帧自动打开设置页，让人看到红字原因。
    pending_settings_on_start: bool,
    hwnd: isize,
    quitting: bool,
    pending_writes: usize,
    ignore_pos_frames: u8,
    last_input_size: [f32; 2],
    sent_size: [f32; 2],
    level_sent: bool,
    hotkey: Option<HotkeyCtl>,
    double_tap_ready: bool,
    icon_tex: Option<egui::TextureHandle>,
    last_write: Option<LastWrite>,
    ime: ImeTracker,
    ime_blocked: bool,
    confirm_reset: bool,
    _tray: Arc<Mutex<Option<tray_icon::TrayIcon>>>,
}

impl DiaryApp {
    pub fn new(cfg: Config, cc: &eframe::CreationContext<'_>) -> Self {
        let ui_state = load_state();
        let ctx = cc.egui_ctx.clone();
        apply_style(&ctx);

        let (ui_tx, ui_rx) = mpsc::channel::<UiCmd>();
        let (write_tx, write_rx) = mpsc::channel::<(String, bool)>();
        let (res_tx, res_rx) = mpsc::channel::<WriteEvent>();
        let main_hwnd: Arc<Mutex<isize>> = Arc::new(Mutex::new(0));
        #[cfg(windows)]
        if let Ok(h) = cc.window_handle() {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                *main_hwnd.lock().unwrap() = w.hwnd.get();
            }
        }

        std::thread::spawn(move || {
            for (content, hide_after) in write_rx {
                let dir = Config::load().effective_diary_dir();
                let event = match diary::append_now(dir.as_deref(), &content) {
                    Ok(info) => WriteEvent::Ok {
                        hide_after,
                        info,
                        content,
                    },
                    Err(e) => WriteEvent::Err(e.to_string(), content),
                };
                let _ = res_tx.send(event);
            }
        });

        let ids = Arc::new(Mutex::new([0u32; 3]));
        let hotkey = HotkeyCtl::new(ids.clone());
        let dt_tx = ui_tx.clone();
        let dt_ctx = ctx.clone();
        let dt_hwnd = main_hwnd.clone();
        let double_tap_ready = crate::double_tap::install(Box::new(move || {
            let _ = dt_tx.send(UiCmd::Toggle);
            wake_thread(&dt_ctx, &dt_hwnd);
        }));
        {
            let rx_ids = ids.clone();
            let tx = ui_tx.clone();
            let ctx2 = ctx.clone();
            let hwnd = main_hwnd.clone();
            std::thread::spawn(move || {
                // 阻塞等待热键事件，按下即被唤醒，不再靠 60ms 轮询。
                let rx = GlobalHotKeyEvent::receiver();
                while let Ok(ev) = rx.recv() {
                    if ev.state != HotKeyState::Pressed {
                        continue;
                    }
                    let g = *rx_ids.lock().unwrap();
                    let cmd = if g[0] != 0 && ev.id == g[0] {
                        Some(UiCmd::Toggle)
                    } else if g[1] != 0 && ev.id == g[1] {
                        Some(UiCmd::OpenSettings)
                    } else if g[2] != 0 && ev.id == g[2] {
                        Some(UiCmd::ToggleTopmost)
                    } else {
                        None
                    };
                    if let Some(cmd) = cmd {
                        let _ = tx.send(cmd);
                        wake_thread(&ctx2, &hwnd);
                    }
                }
            });
        }

        let tray_holder: Arc<Mutex<Option<tray_icon::TrayIcon>>> = Arc::new(Mutex::new(None));
        if cfg.tray_icon {
            if let Some(tray_icon) = crate::icon::tray_icon() {
                use tray_icon::menu::{Menu, MenuEvent, MenuItem};
                let ui_tx = ui_tx.clone();
                let ctx = ctx.clone();
                let menu = Menu::new();
                let toggle_item = MenuItem::with_id("toggle", "呼出 / 隐藏", true, None);
                let settings_item = MenuItem::with_id("settings", "设置…", true, None);
                let quit_item = MenuItem::with_id("quit", "退出", true, None);
                let _ = menu.append(&toggle_item);
                let _ = menu.append(&settings_item);
                let _ = menu.append(&quit_item);

                let tray_events = tray_icon::TrayIconEvent::receiver();
                let click_tx = ui_tx.clone();
                let click_ctx = ctx.clone();
                let click_hwnd = main_hwnd.clone();
                std::thread::spawn(move || {
                    while let Ok(ev) = tray_events.recv() {
                        if let tray_icon::TrayIconEvent::Click {
                            button: tray_icon::MouseButton::Left,
                            button_state: tray_icon::MouseButtonState::Up,
                            ..
                        } = ev
                        {
                            let _ = click_tx.send(UiCmd::Toggle);
                            wake_thread(&click_ctx, &click_hwnd);
                        }
                    }
                });
                let menu_events = MenuEvent::receiver();
                let menu_tx = ui_tx.clone();
                let menu_ctx = ctx.clone();
                let menu_hwnd = main_hwnd.clone();
                std::thread::spawn(move || {
                    while let Ok(ev) = menu_events.recv() {
                        let cmd = match ev.id.0.as_str() {
                            "toggle" => UiCmd::Toggle,
                            "quit" => UiCmd::Quit,
                            "settings" => UiCmd::OpenSettings,
                            _ => continue,
                        };
                        let _ = menu_tx.send(cmd);
                        wake_thread(&menu_ctx, &menu_hwnd);
                    }
                });

                let tray = tray_icon::TrayIconBuilder::new()
                    .with_icon(tray_icon)
                    .with_tooltip("速记 · 时间线日记")
                    .with_menu(Box::new(menu))
                    .with_menu_on_left_click(false)
                    .build();
                if let Ok(t) = tray {
                    *tray_holder.lock().unwrap() = Some(t);
                }
            }
        }

        let icon_tex = {
            let img = crate::icon::render_icon(64);
            let ci = egui::ColorImage::from_rgba_unmultiplied(
                [img.width as usize, img.height as usize],
                &img.rgba,
            );
            Some(ctx.load_texture("app_icon", ci, egui::TextureOptions::LINEAR))
        };

        let initial_top = cfg.always_on_top;
        let mut app = Self {
            cfg,
            mode: Mode::Input,
            ui_state,
            ui_rx,
            write_tx,
            res_rx,
            draft: String::new(),
            dir_edit: String::new(),
            error: String::new(),
            status: String::new(),
            status_err: false,
            recording: None,
            gui_visible: false,
            focus_pending: false,
            foreground_pending: false,
            pending_settings_on_start: false,
            hwnd: *main_hwnd.lock().unwrap(),
            quitting: false,
            pending_writes: 0,
            ignore_pos_frames: 0,
            last_input_size: [MIN_WINDOW_W, MIN_WINDOW_H],
            sent_size: [MIN_WINDOW_W, MIN_WINDOW_H],
            level_sent: initial_top,
            hotkey,
            double_tap_ready,
            icon_tex,
            last_write: None,
            ime: ImeTracker::default(),
            ime_blocked: false,
            confirm_reset: false,
            _tray: tray_holder,
        };
        let (show_ok, _, _) = app.reapply_hotkeys(true);
        if show_ok == Some(false) {
            app.pending_settings_on_start = true;
        }
        app
    }

    // ---------- 配置读写 ----------

    fn field(&self, t: RecTarget) -> &str {
        match t {
            RecTarget::GlobalShow => &self.cfg.global_hotkey,
            RecTarget::GlobalSettings => &self.cfg.settings_hotkey,
            RecTarget::GlobalTopmost => &self.cfg.topmost_hotkey,
            RecTarget::Submit => &self.cfg.submit_key,
            RecTarget::SubmitKeep => &self.cfg.submit_keep_open_key,
            RecTarget::Newline => &self.cfg.newline_key,
            RecTarget::Clear => &self.cfg.clear_draft_key,
            RecTarget::Hide => &self.cfg.hide_key,
        }
    }

    fn field_mut(&mut self, t: RecTarget) -> &mut String {
        match t {
            RecTarget::GlobalShow => &mut self.cfg.global_hotkey,
            RecTarget::GlobalSettings => &mut self.cfg.settings_hotkey,
            RecTarget::GlobalTopmost => &mut self.cfg.topmost_hotkey,
            RecTarget::Submit => &mut self.cfg.submit_key,
            RecTarget::SubmitKeep => &mut self.cfg.submit_keep_open_key,
            RecTarget::Newline => &mut self.cfg.newline_key,
            RecTarget::Clear => &mut self.cfg.clear_draft_key,
            RecTarget::Hide => &mut self.cfg.hide_key,
        }
    }

    fn get_flag(&self, idx: u8) -> bool {
        match idx {
            0 => self.cfg.hide_on_submit,
            1 => self.cfg.always_on_top,
            _ => self.cfg.tray_icon,
        }
    }

    fn set_flag(&mut self, ctx: &egui::Context, idx: u8, v: bool) {
        match idx {
            0 => self.cfg.hide_on_submit = v,
            1 => self.apply_topmost(ctx, v),
            _ => self.cfg.tray_icon = v,
        }
    }

    fn apply_topmost(&mut self, ctx: &egui::Context, on: bool) {
        self.cfg.always_on_top = on;
        self.level_sent = on;
        let level = if on {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
    }

    fn toggle_topmost(&mut self, ctx: &egui::Context) {
        let on = !self.cfg.always_on_top;
        self.apply_topmost(ctx, on);
        self.save_config();
    }

    fn save_config(&mut self) {
        match self.cfg.save() {
            Ok(()) => {
                self.status = "已保存".to_string();
                self.status_err = false;
            }
            Err(e) => {
                self.status = format!("保存配置失败：{e}");
                self.status_err = true;
            }
        }
    }

    fn reapply_hotkeys(
        &mut self,
        report: bool,
    ) -> (Option<bool>, Option<bool>, Option<bool>) {
        let mut parse_err: Option<String> = None;
        let mut parse = |s: &str| match parse_global_key(s) {
            Ok(h) => h,
            Err(e) => {
                if parse_err.is_none() {
                    parse_err = Some(e);
                }
                None
            }
        };
        let show_key = parse(&self.cfg.global_hotkey);
        let settings_key = parse(&self.cfg.settings_hotkey);
        let top_key = parse(&self.cfg.topmost_hotkey);
        let show_double = matches!(show_key, Some(GlobalKey::DoubleCtrl));
        let combo_of = |k: Option<GlobalKey>| match k {
            Some(GlobalKey::Combo(hk)) => Some(hk),
            _ => None,
        };
        let show_combo = combo_of(show_key);
        let settings_combo = combo_of(settings_key);
        let top_combo = combo_of(top_key);
        let [mut show_raw, settings_raw, top_raw] = match self.hotkey.as_mut() {
            Some(ctl) => ctl.register_all([show_combo, settings_combo, top_combo]),
            None => [Some(false); 3],
        };
        crate::double_tap::set_enabled(show_double);
        if show_double {
            show_raw = Some(self.double_tap_ready);
        }
        let opt = |req: bool, raw: Option<bool>| {
            if req {
                Some(raw.unwrap_or(false))
            } else {
                None
            }
        };
        let show_ok = opt(!self.cfg.global_hotkey.trim().is_empty(), show_raw);
        let settings_ok = opt(!self.cfg.settings_hotkey.trim().is_empty(), settings_raw);
        let top_ok = opt(!self.cfg.topmost_hotkey.trim().is_empty(), top_raw);
        if report {
            if let Some(e) = parse_err {
                self.status = e;
                self.status_err = true;
            } else {
                let mut fails: Vec<String> = Vec::new();
                for (t, ok) in [
                    (RecTarget::GlobalShow, show_ok),
                    (RecTarget::GlobalSettings, settings_ok),
                    (RecTarget::GlobalTopmost, top_ok),
                ] {
                    if ok == Some(false) {
                        if t == RecTarget::GlobalShow && show_double {
                            let hint = if cfg!(target_os = "macos") {
                                "（macOS 请在 系统设置 → 隐私与安全性 → 辅助功能 中允许本程序后重启）"
                            } else {
                                "（可能被其他程序占用）"
                            };
                            fails.push(format!("双击 Ctrl 呼出注册失败{hint}"));
                            continue;
                        }
                        let label = shortcut_label(self.field(t), true)
                            .unwrap_or_else(|| self.field(t).to_string());
                        fails.push(format!(
                            "{} 注册失败（可能被其他程序占用{}）",
                            label,
                            if cfg!(windows) { "；Win+` 默认被 Windows Terminal 的 Quake 模式占用" } else { "" }
                        ));
                    }
                }
                if !fails.is_empty() {
                    self.status = fails.join("；");
                    self.status_err = true;
                }
            }
        }
        (show_ok, settings_ok, top_ok)
    }

    // ---------- 录制快捷键 ----------

    fn start_recording(&mut self, ctx: &egui::Context, target: RecTarget) {
        self.status.clear();
        self.status_err = false;
        self.recording = Some(target);
        ctx.memory_mut(|m| m.surrender_focus(egui::Id::new("diary_dir_edit")));
        if target.is_global() {
            if let Some(ctl) = self.hotkey.as_mut() {
                ctl.suspend();
            }
            crate::double_tap::set_enabled(false);
        }
    }

    fn cancel_recording(&mut self) {
        self.recording = None;
        self.status.clear();
        self.status_err = false;
        let _ = self.reapply_hotkeys(true);
    }

    fn handle_recording_input(&mut self, ctx: &egui::Context) {
        let pressed = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            })
        });
        let Some((key, mods)) = pressed else { return };
        // 录到的这一键不再交给任何输入框。
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                !matches!(e, egui::Event::Key { key: k, pressed: true, .. } if *k == key)
                    && !matches!(e, egui::Event::Text(_))
            })
        });
        let combo = KeyCombo {
            ctrl: mods.ctrl,
            shift: mods.shift,
            alt: mods.alt,
            super_key: mods.mac_cmd || (mods.command && !mods.ctrl),
            key,
        };
        if key == egui::Key::Escape && !combo.has_modifier() {
            self.cancel_recording();
            return;
        }
        let Some(target) = self.recording else { return };
        match self.apply_recording(target, combo) {
            Ok(()) => {
                self.recording = None;
            }
            Err(msg) => {
                self.status = msg;
                self.status_err = true;
            }
        }
    }

    fn apply_recording(&mut self, target: RecTarget, combo: KeyCombo) -> Result<(), String> {
        let canon = combo.canonical();
        if target.is_global() {
            if !(combo.ctrl || combo.alt || combo.super_key) {
                return Err("全局快捷键至少要包含 Ctrl、Alt 或 Super 之一".to_string());
            }
            if global_code(combo.key).is_none() {
                return Err("这个按键不支持设为全局快捷键，请换一个".to_string());
            }
            for (name, t) in GLOBAL_ROWS {
                if t != target
                    && KeyCombo::parse(self.field(t)).map(|c| c.canonical()) == Some(canon.clone())
                {
                    return Err(format!("与“{}”重复，换一个组合", name));
                }
            }
            let old = self.field(target).to_string();
            *self.field_mut(target) = canon;
            let (show_ok, settings_ok, top_ok) = self.reapply_hotkeys(false);
            let ok = match target {
                RecTarget::GlobalShow => show_ok,
                RecTarget::GlobalSettings => settings_ok,
                _ => top_ok,
            };
            if ok == Some(false) {
                *self.field_mut(target) = old;
                let _ = self.reapply_hotkeys(false);
                return Err(format!(
                    "{} 注册失败（可能被其他程序占用），已保留原快捷键",
                    combo.display()
                ));
            }
        } else {
            if combo.super_key && !cfg!(target_os = "macos") {
                return Err("本机窗口内快捷键不支持 Super/Win，请改用 Ctrl 或 Alt".to_string());
            }
            if !combo.has_modifier() && is_plain_text_key(combo.key) {
                return Err("窗口内快捷键不能只是普通字符键，请加上修饰键".to_string());
            }
            for (name, t) in INWINDOW_ROWS {
                if t != target
                    && KeyCombo::parse(self.field(t)).map(|c| c.canonical()) == Some(canon.clone())
                {
                    return Err(format!("与“{}”重复，换一个组合", name));
                }
            }
            *self.field_mut(target) = canon;
        }
        self.save_config();
        Ok(())
    }

    // ---------- 窗口显示/隐藏/切换 ----------

    fn show_input(&mut self, ctx: &egui::Context) {
        self.mode = Mode::Input;
        self.gui_visible = true;
        self.focus_pending = true;
        self.foreground_pending = true;
        self.ignore_pos_frames = 2;
        let (w, h) = (self.last_input_size[0], self.last_input_size[1]);
        if (w - self.sent_size[0]).abs() > 0.5 || (h - self.sent_size[1]).abs() > 0.5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
            self.sent_size = [w, h];
        }
        let pos = self
            .ui_state
            .pos
            .unwrap_or_else(|| center_on_screen(ctx, w, h));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
            pos[0], pos[1],
        )));
        if self.level_sent != self.cfg.always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                if self.cfg.always_on_top {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                },
            ));
            self.level_sent = self.cfg.always_on_top;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn hide(&mut self, ctx: &egui::Context) {
        if self.recording.is_some() {
            self.cancel_recording();
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
            HIDDEN_POS[0],
            HIDDEN_POS[1],
        )));
        self.ime.reset();
        self.ime_blocked = false;
        self.gui_visible = false;
        self.foreground_pending = false;
        self.ignore_pos_frames = 2;
        ctx.request_repaint();
    }

    /// 只有窗口真正在前台时才「再按即隐藏」；在后台或被挡住时按热键应当拉回前台，
    /// 不能因为逻辑上 gui_visible==true 就把窗口藏掉。
    fn toggle_window(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        if should_hide_on_toggle(self.gui_visible, focused) {
            self.hide(ctx);
        } else {
            self.show_input(ctx);
        }
    }

    fn settings_size(&self, ctx: &egui::Context) -> (f32, f32) {
        let mh = ctx
            .input(|i| i.viewport().monitor_size.map(|s| s.y))
            .unwrap_or(1080.0);
        let h = (mh - 90.0).clamp(420.0, SETTINGS_H);
        (SETTINGS_W, h)
    }

    fn open_settings(&mut self, ctx: &egui::Context) {
        if self.recording.is_some() {
            self.cancel_recording();
        }
        self.confirm_reset = false;
        self.dir_edit = self.cfg.diary_dir.clone();
        self.mode = Mode::Settings;
        self.gui_visible = true;
        self.foreground_pending = true;
        self.status.clear();
        self.status_err = false;
        self.ignore_pos_frames = 2;
        let (w, h) = self.settings_size(ctx);
        if (w - self.sent_size[0]).abs() > 0.5 || (h - self.sent_size[1]).abs() > 0.5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
            self.sent_size = [w, h];
        }
        let pos = self
            .ui_state
            .settings_pos
            .unwrap_or_else(|| center_on_screen(ctx, w, h));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
            pos[0], pos[1],
        )));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn close_settings(&mut self, ctx: &egui::Context) {
        if self.recording.is_some() {
            self.cancel_recording();
        }
        if !self.commit_dir_edit() {
            return;
        }
        self.confirm_reset = false;
        self.status.clear();
        self.status_err = false;
        self.show_input(ctx);
    }

    fn reset_defaults(&mut self, ctx: &egui::Context) {
        self.recording = None;
        let defaults = restored_defaults(&self.cfg);
        let tray_changed = defaults.tray_icon != self.cfg.tray_icon;
        self.cfg = defaults;
        self.dir_edit = self.cfg.diary_dir.clone();
        self.apply_topmost(ctx, self.cfg.always_on_top);
        self.confirm_reset = false;
        self.save_config();
        self.reapply_hotkeys(true);
        if !self.status_err {
            self.status = if tray_changed {
                "已恢复默认设置（托盘图标需重启生效）".to_string()
            } else {
                "已恢复默认设置".to_string()
            };
        }
    }

    /// 目录输入框只在失焦/按 Enter/关闭设置时校验并保存，不逐字落盘。
    fn commit_dir_edit(&mut self) -> bool {
        let s = self.dir_edit.trim().to_string();
        if s == self.cfg.diary_dir.trim() {
            self.cfg.diary_dir = s;
            return true;
        }
        if !s.is_empty() {
            let p = crate::config::expand_diary_dir(&s);
            if !p.is_dir() {
                self.status = if p.exists() {
                    format!("不是文件夹：{}", s)
                } else {
                    format!("目录不存在：{}", s)
                };
                self.status_err = true;
                return false;
            }
        }
        self.cfg.diary_dir = s;
        self.save_config();
        true
    }

    fn submit(&mut self, hide_after: bool) {
        let content = self.draft.clone();
        if content.trim().is_empty() {
            self.error = "内容为空，未写入".to_string();
            return;
        }
        self.draft.clear();
        self.error.clear();
        self.status.clear();
        self.pending_writes += 1;
        let _ = self.write_tx.send((content, hide_after));
    }

    // ---------- 命令处理 ----------

    fn process_commands(&mut self, ctx: &egui::Context) {
        while let Ok(cmd) = self.ui_rx.try_recv() {
            match cmd {
                UiCmd::Toggle => {
                    self.toggle_window(ctx);
                }
                UiCmd::OpenSettings => self.open_settings(ctx),
                UiCmd::ToggleTopmost => self.toggle_topmost(ctx),
                UiCmd::Quit => {
                    self.quitting = true;
                    self.shutdown();
                    return;
                }
            }
        }
        while let Ok(event) = self.res_rx.try_recv() {
            self.pending_writes = self.pending_writes.saturating_sub(1);
            match event {
                WriteEvent::Ok {
                    hide_after,
                    info,
                    content,
                } => {
                    self.error.clear();
                    self.status = "已写入日记".to_string();
                    self.status_err = false;
                    self.last_write = Some(LastWrite { info, content });
                    if hide_after {
                        self.hide(ctx);
                    }
                }
                WriteEvent::Err(msg, original) => {
                    self.error = msg;
                    if self.draft.trim().is_empty() {
                        self.draft = original;
                    } else {
                        self.draft = format!("{}\n{}", original, self.draft);
                    }
                    if !self.gui_visible || self.mode != Mode::Input {
                        self.show_input(ctx);
                    }
                    ctx.request_repaint();
                }
            }
        }
    }

    /// 托盘菜单的模态循环会吞掉 eframe 的 Close 帧刷新，退出不能等第二帧：
    /// 先把状态落盘、移走托盘图标、等在途写入完成后直接结束进程。
    fn shutdown(&mut self) {
        save_state(&self.ui_state);
        if let Some(tray) = self._tray.lock().unwrap().take() {
            drop(tray);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while self.pending_writes > 0 && std::time::Instant::now() < deadline {
            match self.res_rx.try_recv() {
                Ok(_) => self.pending_writes -= 1,
                Err(mpsc::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        std::process::exit(0);
    }

    fn track_position(&mut self, ctx: &egui::Context) {
        if self.ignore_pos_frames > 0 {
            self.ignore_pos_frames -= 1;
            return;
        }
        let Some(rect) = ctx.input(|i| i.viewport().outer_rect) else {
            return;
        };
        let cur = [rect.min.x, rect.min.y];
        if cur[0] < -1000.0 || cur[1] < -1000.0 {
            return;
        }
        let changed = match self.mode {
            Mode::Input => self
                .ui_state
                .pos
                .map_or(true, |p| (p[0] - cur[0]).abs() > 0.75 || (p[1] - cur[1]).abs() > 0.75),
            Mode::Settings => self.ui_state.settings_pos.map_or(true, |p| {
                (p[0] - cur[0]).abs() > 0.75 || (p[1] - cur[1]).abs() > 0.75
            }),
        };
        if changed {
            match self.mode {
                Mode::Input => self.ui_state.pos = Some(cur),
                Mode::Settings => self.ui_state.settings_pos = Some(cur),
            }
            save_state(&self.ui_state);
        }
    }

    // ---------- 输入模式 ----------

    fn handle_input_shortcuts(&mut self, ctx: &egui::Context) {
        if self.ime_blocked {
            return;
        }
        let newline_combo = KeyCombo::parse(&self.cfg.newline_key);
        let mut chosen: Option<(egui::Key, u8)> = None;
        ctx.input(|i| {
            for e in &i.events {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers: mods,
                    ..
                } = e
                else {
                    continue;
                };
                if newline_combo.is_some_and(|c| c.matches(*key, mods)) {
                    continue; // 交给 TextEdit 的 return_key 插入换行
                }
                if combo_matches(&self.cfg.clear_draft_key, *key, mods) {
                    chosen = Some((*key, 3));
                    break;
                }
                if combo_matches(&self.cfg.hide_key, *key, mods) {
                    chosen = Some((*key, 2));
                    break;
                }
                if combo_matches(&self.cfg.submit_keep_open_key, *key, mods) {
                    chosen = Some((*key, 1));
                    break;
                }
                if combo_matches(&self.cfg.submit_key, *key, mods) {
                    chosen = Some((*key, 0));
                    break;
                }
            }
        });
        let Some((key, code)) = chosen else { return };
        ctx.input_mut(|i| {
            i.events
                .retain(|e| !matches!(e, egui::Event::Key { key: k, pressed: true, .. } if *k == key))
        });
        match code {
            0 => {
                let hide = self.cfg.hide_on_submit;
                self.submit(hide);
            }
            1 => self.submit(false),
            2 => self.hide(ctx),
            3 => {
                self.draft.clear();
                self.error.clear();
                self.status.clear();
                self.focus_pending = true;
            }
            _ => {}
        }
    }

    fn undo_last(&mut self, ctx: &egui::Context) {
        if self.pending_writes > 0 {
            return;
        }
        if !self.draft.trim().is_empty() {
            self.error = "输入框里已有草稿，先清空或提交后再撤回上一条".to_string();
            self.status.clear();
            return;
        }
        let Some(lw) = self.last_write.as_ref() else {
            return;
        };
        match diary::undo_now(&lw.info.path, lw.info.offset, &lw.info.written) {
            Ok(()) => {
                let lw = self.last_write.take().unwrap();
                self.draft = lw.content;
                self.error.clear();
                self.status = "已撤回上一条，修改后可重新提交".to_string();
                self.status_err = false;
                self.focus_pending = true;
                ctx.request_repaint();
            }
            Err(e) => {
                self.error = e.to_string();
                self.status.clear();
                ctx.request_repaint();
            }
        }
    }

    fn input_ui(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let font = egui::FontId::proportional(FONT_SIZE);
        let row_h = ctx.fonts(|f| f.row_height(&font));
        let max_text_w = MAX_BOX_W - 2.0 * PAD_X;
        let measure_text = if self.draft.is_empty() {
            "记点什么…".to_string()
        } else {
            self.draft.clone()
        };
        // 只排一次版：按最大宽度折行后的 galley 直接给出宽度与行数。
        // 文本未达最大宽度时折行宽就是自身宽度，所以一次排版与原先的两次等价。
        let galley = ctx.fonts(|f| f.layout(measure_text, font.clone(), colors::TEXT, max_text_w));
        let step1_w = galley.size().x;
        let win_w = (step1_w + 2.0 * PAD_X).clamp(MIN_BOX_W, MAX_BOX_W).ceil();
        let rows = ((galley.size().y / row_h).ceil().max(1.0) as usize).clamp(1, MAX_ROWS);
        let box_h = PAD_Y * 2.0 + rows as f32 * row_h;
        // macOS 不要底部常驻提示栏：只保留顶部窄条（图标/图钉/可拖动）与输入区。
        // 出错或可撤回时，借用顶部窄条的中段临时显示，不再多占一行高度。
        let bottom_bar = !cfg!(target_os = "macos");
        let win_h = DRAG_H + box_h + if bottom_bar { HINT_H } else { 0.0 } + 3.0;
        if (win_w - self.last_input_size[0]).abs() > 0.5
            || (win_h - self.last_input_size[1]).abs() > 0.5
        {
            self.last_input_size = [win_w, win_h];
            self.sent_size = [win_w, win_h];
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(win_w, win_h)));
            ctx.request_repaint();
        }

        let panel = egui::Rect::from_min_size(full.min, egui::vec2(win_w, win_h));
        let p = ui.painter().clone();
        let edit_id = egui::Id::new("draft");
        let focused = ctx.memory(|m| m.has_focus(edit_id));
        let border = if !self.error.is_empty() {
            colors::ERROR
        } else if focused {
            colors::ACCENT_LIGHT
        } else {
            colors::BG_BORDER
        };
        p.rect_filled(panel, egui::CornerRadius::same(16), colors::BG);
        p.rect_stroke(
            panel.shrink(0.5),
            egui::CornerRadius::same(16),
            egui::Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        if let Some(tex) = &self.icon_tex {
            p.image(
                tex.id(),
                egui::Rect::from_min_size(
                    egui::pos2(panel.left() + 14.0, panel.top() + 4.0),
                    egui::vec2(16.0, 16.0),
                ),
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }

        // 顶部窄条：按住可拖动窗口（右侧留给置顶图钉）
        let drag_rect =
            egui::Rect::from_min_size(panel.min, egui::vec2(panel.width() - 32.0, DRAG_H));
        let drag_resp =
            ui.interact(drag_rect, egui::Id::new("input_drag"), egui::Sense::click_and_drag());
        if drag_resp.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag_resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }

        // 顶部右侧：置顶图钉（蓝=已置顶，点击切换）
        let pin_rect = egui::Rect::from_min_size(
            egui::pos2(panel.right() - 32.0, panel.top() + 2.0),
            egui::vec2(24.0, DRAG_H - 4.0),
        );
        let pin_resp = ui
            .interact(pin_rect, egui::Id::new("pin_toggle"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if self.cfg.always_on_top {
                "已总在最前，点击取消"
            } else {
                "点击让窗口总在最前"
            });
        {
            let c = pin_rect.center();
            let col = if self.cfg.always_on_top {
                colors::ACCENT
            } else if pin_resp.hovered() {
                colors::TEXT
            } else {
                colors::FAINT
            };
            p.circle_filled(c + egui::vec2(0.0, -2.8), 2.0, col);
            p.line_segment(
                [c + egui::vec2(-3.2, -0.8), c + egui::vec2(3.2, -0.8)],
                egui::Stroke::new(1.5, col),
            );
            p.line_segment(
                [c + egui::vec2(0.0, -0.8), c + egui::vec2(0.0, 3.6)],
                egui::Stroke::new(1.3, col),
            );
        }
        if pin_resp.clicked() {
            self.toggle_topmost(ctx);
        }

        // 编辑区：直接铺在卡片上，去掉嵌套边框
        let box_rect = egui::Rect::from_min_size(
            egui::pos2(panel.left() + PAD_X, panel.top() + DRAG_H),
            egui::vec2(panel.width() - 2.0 * PAD_X, box_h),
        );
        let inner_rect = box_rect.shrink2(egui::vec2(0.0, PAD_Y));
        if self.focus_pending {
            ui.memory_mut(|m| m.request_focus(edit_id));
            self.focus_pending = false;
        }
        let return_key = KeyCombo::parse(&self.cfg.newline_key).map(|c| c.to_shortcut());
        let draft = &mut self.draft;
        let mut changed = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner_rect), |ui| {
            let editor = egui::TextEdit::multiline(draft)
                .id(edit_id)
                .frame(false)
                .hint_text(egui::RichText::new("记点什么…").color(colors::FAINT).font(font.clone()))
                .text_color(colors::TEXT)
                .font(font.clone())
                .desired_width(inner_rect.width())
                .desired_rows(rows)
                .margin(egui::Margin::ZERO)
                .return_key(return_key.clone());
            let resp = ui.add_sized(inner_rect.size(), editor);
            changed = resp.changed();
        });
        if changed {
            self.error.clear();
            self.status.clear();
            ctx.request_repaint();
        }

        // 底部一行（Windows）：左侧状态/错误，右侧快捷键提示
        let can_undo = self.last_write.is_some()
            && self.pending_writes == 0
            && self.draft.trim().is_empty();
        let mut undo_clicked = false;
        if bottom_bar {
            let hint_rect = egui::Rect::from_min_size(
                egui::pos2(panel.left() + PAD_X + 2.0, box_rect.bottom() + 2.0),
                egui::vec2(panel.width() - 2.0 * PAD_X - 4.0, HINT_H),
            );
            if !self.error.is_empty() {
                p.with_clip_rect(hint_rect).text(
                    hint_rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    &self.error,
                    egui::FontId::proportional(11.5),
                    colors::ERROR,
                );
            } else if can_undo {
                let label = "撤回上一条";
                let text_font = egui::FontId::proportional(11.5);
                let text_w = ctx.fonts(|f| {
                    f.layout_no_wrap(label.to_string(), text_font.clone(), colors::TEXT)
                        .size()
                        .x
                });
                let pill_rect = egui::Rect::from_min_size(
                    egui::pos2(hint_rect.left(), hint_rect.center().y - 10.0),
                    egui::vec2(text_w + 18.0, 20.0),
                );
                let resp = ui
                    .interact(pill_rect, egui::Id::new("undo_last"), egui::Sense::click())
                    .on_hover_text("删除刚写入的这一条，把内容放回输入框修改");
                let fill = if resp.hovered() {
                    colors::ACCENT
                } else {
                    colors::ACCENT_LIGHT
                };
                p.rect_filled(pill_rect, egui::CornerRadius::same(10), fill);
                p.text(
                    pill_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    text_font,
                    egui::Color32::WHITE,
                );
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                undo_clicked = resp.clicked();
            } else if !self.status.is_empty() {
                let col = if self.status_err { colors::ERROR } else { colors::OK };
                p.with_clip_rect(hint_rect).text(
                    hint_rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    &self.status,
                    egui::FontId::proportional(11.5),
                    col,
                );
            }
            let submit_txt = KeyCombo::parse(&self.cfg.submit_key).map(|c| c.display());
            let newline_txt = KeyCombo::parse(&self.cfg.newline_key).map(|c| c.display());
            let keep_txt = KeyCombo::parse(&self.cfg.submit_keep_open_key).map(|c| c.display());
            let mut parts: Vec<String> = Vec::new();
            if let Some(s) = submit_txt {
                parts.push(format!("{} 提交", s));
            }
            if let Some(s) = newline_txt {
                parts.push(format!("{} 换行", s));
            }
            if let Some(s) = keep_txt {
                parts.push(format!("{} 继续写", s));
            }
            if !parts.is_empty()
                && self.error.is_empty()
                && self.status.is_empty()
                && !can_undo
            {
                p.with_clip_rect(hint_rect).text(
                    hint_rect.right_center(),
                    egui::Align2::RIGHT_CENTER,
                    parts.join(" · "),
                    egui::FontId::proportional(10.5),
                    colors::FAINT,
                );
            }
        } else {
            // macOS：没有底部控制栏；错误与「撤回上一条」临时占用顶部窄条中段。
            let strip_rect = egui::Rect::from_min_size(
                egui::pos2(panel.left() + 38.0, panel.top() + 3.0),
                egui::vec2((panel.width() - 76.0).max(0.0), DRAG_H - 6.0),
            );
            if !self.error.is_empty() {
                p.with_clip_rect(strip_rect).text(
                    strip_rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    &self.error,
                    egui::FontId::proportional(11.0),
                    colors::ERROR,
                );
            } else if self.status_err && !self.status.is_empty() {
                p.with_clip_rect(strip_rect).text(
                    strip_rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    &self.status,
                    egui::FontId::proportional(11.0),
                    colors::ERROR,
                );
            } else if can_undo {
                let label = "撤回上一条";
                let text_font = egui::FontId::proportional(11.0);
                let text_w = ctx.fonts(|f| {
                    f.layout_no_wrap(label.to_string(), text_font.clone(), colors::TEXT)
                        .size()
                        .x
                });
                let pill_rect = egui::Rect::from_min_size(
                    egui::pos2(strip_rect.left(), strip_rect.center().y - 9.0),
                    egui::vec2(text_w + 16.0, 18.0),
                );
                let resp = ui
                    .interact(pill_rect, egui::Id::new("undo_last_mac"), egui::Sense::click())
                    .on_hover_text("删除刚写入的这一条，把内容放回输入框修改");
                let fill = if resp.hovered() {
                    colors::ACCENT
                } else {
                    colors::ACCENT_LIGHT
                };
                p.rect_filled(pill_rect, egui::CornerRadius::same(9), fill);
                p.text(
                    pill_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    text_font,
                    egui::Color32::WHITE,
                );
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                undo_clicked = resp.clicked();
            }
        }
        if undo_clicked {
            self.undo_last(ctx);
        }
    }

    // ---------- 设置模式 ----------

    fn settings_ui(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let full = ui.max_rect();
        let painter = ui.painter().clone();
        painter.rect_filled(full, egui::CornerRadius::same(16), colors::PAGE);
        painter.rect_stroke(
            full.shrink(0.5),
            egui::CornerRadius::same(16),
            egui::Stroke::new(1.0, colors::BG_BORDER),
            egui::StrokeKind::Inside,
        );

        // 标题栏
        let title_rect = egui::Rect::from_min_size(full.min, egui::vec2(full.width(), SETTINGS_TITLE_H));
        if let Some(tex) = &self.icon_tex {
            painter.image(
                tex.id(),
                egui::Rect::from_min_size(
                    egui::pos2(full.left() + 20.0, full.top() + 16.0),
                    egui::vec2(22.0, 22.0),
                ),
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        let title_y = full.top() + SETTINGS_TITLE_H / 2.0;
        let title_galley = painter.layout_no_wrap(
            "速记".to_string(),
            egui::FontId::proportional(17.0),
            colors::TEXT,
        );
        let title_w = title_galley.size().x;
        painter.galley(
            egui::pos2(full.left() + 54.0, title_y - title_galley.size().y / 2.0),
            title_galley,
            colors::TEXT,
        );
        painter.text(
            egui::pos2(full.left() + 54.0 + title_w + 8.0, title_y),
            egui::Align2::LEFT_CENTER,
            "偏好设置",
            egui::FontId::proportional(12.5),
            colors::MUTED,
        );
        let close_rect = egui::Rect::from_center_size(
            egui::pos2(full.right() - 28.0, title_y),
            egui::vec2(28.0, 28.0),
        );
        let close_resp = ui
            .interact(close_rect, egui::Id::new("settings_close"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if close_resp.hovered() {
            painter.rect_filled(
                close_rect,
                egui::CornerRadius::same(7),
                egui::Color32::from_rgb(232, 235, 241),
            );
        }
        {
            let c = close_rect.center();
            let s = 4.5;
            let col = if close_resp.hovered() { colors::TEXT } else { colors::MUTED };
            painter.line_segment(
                [c + egui::vec2(-s, -s), c + egui::vec2(s, s)],
                egui::Stroke::new(1.6, col),
            );
            painter.line_segment(
                [c + egui::vec2(-s, s), c + egui::vec2(s, -s)],
                egui::Stroke::new(1.6, col),
            );
        }
        let drag_rect = egui::Rect::from_min_max(
            title_rect.min,
            egui::pos2(title_rect.right() - 50.0, title_rect.bottom()),
        );
        let drag_resp =
            ui.interact(drag_rect, egui::Id::new("settings_drag"), egui::Sense::click_and_drag());
        if drag_resp.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag_resp.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        if close_resp.clicked() {
            self.close_settings(ctx);
            return;
        }

        // 内容区
        let content_rect = egui::Rect::from_min_max(
            egui::pos2(full.left() + 20.0, full.top() + SETTINGS_TITLE_H),
            egui::pos2(full.right() - 20.0, full.bottom() - SETTINGS_STATUS_H),
        );
        let recording_now = self.recording;
        let mut action = SettingsAction::None;
        let mut changed_any = false;
        let mut global_toggled = false;

        ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("settings_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());

                    section_caption(ui, "全局快捷键");
                    card(ui, |ui| {
                        for (i, (label, target)) in GLOBAL_ROWS.iter().enumerate() {
                            let value = self.field(*target).to_string();
                            let shown = shortcut_label(&value, true);
                            let rec = recording_now == Some(*target);
                            let (toggled, clicked) =
                                shortcut_row(ui, label, shown.as_deref(), rec, *target, i + 1 == GLOBAL_ROWS.len());
                            if toggled {
                                *self.field_mut(*target) = if shown.is_some() {
                                    String::new()
                                } else {
                                    default_value(*target).to_string()
                                };
                                changed_any = true;
                                global_toggled = true;
                            }
                            if clicked {
                                action = SettingsAction::StartRecording(*target);
                            }
                        }
                    });
                    if cfg!(target_os = "macos")
                        && self.cfg.global_hotkey.eq_ignore_ascii_case("DoubleCtrl")
                    {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(
                                    "macOS 首次使用需在 系统设置 → 隐私与安全性 → 辅助功能 中允许本程序，再重新打开。",
                                )
                                .size(11.0)
                                .color(colors::FAINT),
                            );
                        });
                    }

                    section_caption(ui, "窗口内快捷键");
                    card(ui, |ui| {
                        for (i, (label, target)) in INWINDOW_ROWS.iter().enumerate() {
                            let value = self.field(*target).to_string();
                            let shown = shortcut_label(&value, false);
                            let rec = recording_now == Some(*target);
                            let (toggled, clicked) =
                                shortcut_row(ui, label, shown.as_deref(), rec, *target, i + 1 == INWINDOW_ROWS.len());
                            if toggled {
                                *self.field_mut(*target) = if shown.is_some() {
                                    String::new()
                                } else {
                                    default_value(*target).to_string()
                                };
                                changed_any = true;
                            }
                            if clicked {
                                action = SettingsAction::StartRecording(*target);
                            }
                        }
                    });

                    section_caption(ui, "偏好");
                    card(ui, |ui| {
                        for (i, (label, idx)) in PREF_ROWS.iter().enumerate() {
                            let v = self.get_flag(*idx);
                            if toggle_row(ui, label, v, i + 1 == PREF_ROWS.len()) {
                                self.set_flag(ctx, *idx, !v);
                                changed_any = true;
                            }
                        }
                    });

                    section_caption(ui, "日记目录");
                    card(ui, |ui| {
                        ui.add_space(5.0);
                        ui.label(
                            egui::RichText::new("Obsidian Daily 文件夹的绝对路径")
                                .size(11.5)
                                .color(colors::FAINT),
                        );
                        ui.add_space(4.0);
                        let edit_id = egui::Id::new("diary_dir_edit");
                        let edit_focused = ui.memory(|m| m.has_focus(edit_id));
                        let edit_resp = egui::Frame::new()
                            .fill(colors::INPUT_BG)
                            .corner_radius(egui::CornerRadius::same(8))
                            .stroke(egui::Stroke::new(
                                1.0,
                                if edit_focused {
                                    colors::ACCENT_LIGHT
                                } else {
                                    colors::INPUT_BORDER
                                },
                            ))
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.dir_edit)
                                        .id(edit_id)
                                        .frame(false)
                                        .font(egui::FontId::proportional(13.0))
                                        .text_color(colors::TEXT)
                                        .hint_text(
                                            egui::RichText::new("例如 ~/Documents/Obsidian/Daily")
                                                .color(colors::FAINT),
                                        )
                                        .desired_width(f32::INFINITY)
                                        .margin(egui::Margin::ZERO),
                                )
                            })
                            .inner;
                        if edit_resp.lost_focus()
                            || (edit_resp.has_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            let _ = self.commit_dir_edit();
                        }
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("若设置了环境变量 DIARY_DIR，则以环境变量为准。")
                                .size(11.0)
                                .color(colors::FAINT),
                        );
                        ui.add_space(4.0);
                    });

                    section_caption(ui, "其他");
                    card(ui, |ui| {
                        ui.add_space(4.0);
                        if !self.confirm_reset {
                            ui.horizontal(|ui| {
                                ui.add_space(4.0);
                                if settings_button(ui, "恢复默认设置", false).clicked() {
                                    self.confirm_reset = true;
                                }
                                ui.label(
                                    egui::RichText::new("重置快捷键与偏好，保留日记目录")
                                        .size(11.0)
                                        .color(colors::FAINT),
                                );
                            });
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new("将重置快捷键与偏好，日记目录保留。")
                                        .size(12.0)
                                        .color(colors::TEXT),
                                );
                                if settings_button(ui, "确认恢复", true).clicked() {
                                    action = SettingsAction::ResetDefaults;
                                    self.confirm_reset = false;
                                }
                                if settings_button(ui, "取消", false).clicked() {
                                    self.confirm_reset = false;
                                }
                            });
                        }
                        ui.add_space(4.0);
                    });
                    ui.add_space(10.0);
                });
        });

        if changed_any {
            self.save_config();
        }
        if global_toggled {
            let results = self.reapply_hotkeys(false);
            let checks = [
                (RecTarget::GlobalShow, results.0),
                (RecTarget::GlobalSettings, results.1),
                (RecTarget::GlobalTopmost, results.2),
            ];
            let mut messages: Vec<String> = Vec::new();
            for (target, ok) in checks {
                if !self.field(target).trim().is_empty() && ok == Some(false) {
                    messages.push(format!(
                        "{} 注册失败（可能被其他程序占用），已停用该快捷键",
                        self.field(target)
                    ));
                    *self.field_mut(target) = String::new();
                }
            }
            if !messages.is_empty() {
                self.status = messages.join("；");
                self.status_err = true;
                let _ = self.reapply_hotkeys(false);
                let _ = self.cfg.save();
            }
        }

        // 底部状态栏
        let status_rect = egui::Rect::from_min_max(
            egui::pos2(full.left() + 20.0, full.bottom() - SETTINGS_STATUS_H),
            egui::pos2(full.right() - 20.0, full.bottom() - 4.0),
        );
        let p = ui.painter().clone();
        if self.recording.is_some() {
            p.text(
                status_rect.left_center(),
                egui::Align2::LEFT_CENTER,
                "● 正在录制：按下新的组合键，按 Esc 取消",
                egui::FontId::proportional(12.0),
                colors::ACCENT_LIGHT,
            );
        } else if !self.status.is_empty() {
            let col = if self.status_err { colors::ERROR } else { colors::OK };
            p.with_clip_rect(status_rect).text(
                status_rect.left_center(),
                egui::Align2::LEFT_CENTER,
                &self.status,
                egui::FontId::proportional(12.0),
                col,
            );
        } else {
            p.text(
                status_rect.right_center(),
                egui::Align2::RIGHT_CENTER,
                "改动即时保存",
                egui::FontId::proportional(11.0),
                colors::FAINT,
            );
        }

        match action {
            SettingsAction::StartRecording(target) => {
                if self.recording.is_some() {
                    self.cancel_recording();
                }
                self.start_recording(ctx, target);
            }
            SettingsAction::ResetDefaults => self.reset_defaults(ctx),
            SettingsAction::None => {}
        }
    }
}

fn section_caption(ui: &mut egui::Ui, text: &str) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.add_space(2.0);
        ui.label(egui::RichText::new(text).size(12.0).color(colors::MUTED));
    });
    ui.add_space(6.0);
}

fn card<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(colors::CARD)
        .corner_radius(egui::CornerRadius::same(12))
        .stroke(egui::Stroke::new(1.0, colors::CARD_BORDER))
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

fn settings_button(ui: &mut egui::Ui, text: &str, accent: bool) -> egui::Response {
    let text_color = if accent { egui::Color32::WHITE } else { colors::TEXT };
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        egui::FontId::proportional(12.5),
        text_color,
    );
    let size = egui::vec2(galley.size().x + 20.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if accent {
        if resp.hovered() { colors::ACCENT_LIGHT } else { colors::ACCENT }
    } else if resp.hovered() {
        colors::PILL_BG_HOVER
    } else {
        colors::CARD
    };
    let stroke = if accent {
        egui::Stroke::NONE
    } else {
        egui::Stroke::new(1.0, colors::CARD_BORDER)
    };
    let painter = ui.painter();
    painter.rect(rect, egui::CornerRadius::same(8), fill, stroke, egui::StrokeKind::Inside);
    painter.galley(
        egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        text_color,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 返回 (开关被点击, 快捷键按钮被点击)。`shown` 为 None 表示未设置。
fn shortcut_row(
    ui: &mut egui::Ui,
    label: &str,
    shown: Option<&str>,
    recording: bool,
    target: RecTarget,
    last: bool,
) -> (bool, bool) {
    let full_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(full_w, ROW_H), egui::Sense::hover());
    let enabled = shown.is_some();

    let switch_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 21.0, rect.center().y),
        egui::vec2(34.0, 19.0),
    );
    let switch_resp = ui.interact(
        switch_rect.expand(4.0),
        ui.make_persistent_id(("sw", target as u8)),
        egui::Sense::click(),
    );

    let pill_text = if recording {
        "按下新按键…".to_string()
    } else if let Some(s) = shown {
        s.to_string()
    } else {
        "未设置".to_string()
    };
    let text_w = ui
        .painter()
        .layout_no_wrap(
            pill_text.clone(),
            egui::FontId::proportional(12.0),
            colors::TEXT,
        )
        .size()
        .x;
    let pill_w = (text_w + 22.0).max(72.0);
    let pill_rect = egui::Rect::from_min_size(
        egui::pos2(switch_rect.left() - 10.0 - pill_w, rect.center().y - 13.0),
        egui::vec2(pill_w, 26.0),
    );
    let pill_resp = ui.interact(
        pill_rect,
        ui.make_persistent_id(("pill", target as u8)),
        egui::Sense::click(),
    );

    let painter = ui.painter();
    let switch_fill = if enabled {
        colors::ACCENT
    } else if switch_resp.hovered() {
        egui::Color32::from_rgb(198, 204, 214)
    } else {
        colors::SWITCH_OFF_BG
    };
    painter.rect_filled(
        switch_rect,
        egui::CornerRadius::same(10),
        switch_fill,
    );
    let knob_x = if enabled {
        switch_rect.right() - 9.5
    } else {
        switch_rect.left() + 9.5
    };
    painter.circle_filled(
        egui::pos2(knob_x, switch_rect.center().y),
        7.5,
        egui::Color32::WHITE,
    );

    let label_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 4.0, rect.top()),
        egui::pos2(pill_rect.left() - 8.0, rect.bottom()),
    );
    painter.with_clip_rect(label_rect).text(
        egui::pos2(rect.left() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.5),
        if enabled { colors::TEXT } else { colors::MUTED },
    );

    let (fill, stroke, txt_col) = if recording {
        (colors::ACCENT, colors::ACCENT, egui::Color32::WHITE)
    } else if pill_resp.hovered() {
        (colors::PILL_BG_HOVER, colors::ACCENT_LIGHT, colors::TEXT)
    } else if enabled {
        (
            colors::PILL_BG,
            colors::PILL_BORDER,
            egui::Color32::from_rgb(58, 64, 76),
        )
    } else {
        (colors::PILL_BG, colors::DIVIDER, colors::FAINT)
    };
    painter.rect(
        pill_rect,
        egui::CornerRadius::same(7),
        fill,
        egui::Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    painter.text(
        pill_rect.center(),
        egui::Align2::CENTER_CENTER,
        &pill_text,
        egui::FontId::proportional(12.0),
        txt_col,
    );
    if !last {
        painter.line_segment(
            [
                egui::pos2(rect.left() + 4.0, rect.bottom() - 0.5),
                egui::pos2(rect.right() - 4.0, rect.bottom() - 0.5),
            ],
            egui::Stroke::new(1.0, colors::DIVIDER),
        );
    }
    if switch_resp.hovered() || pill_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (switch_resp.clicked(), pill_resp.clicked())
}

fn toggle_row(ui: &mut egui::Ui, label: &str, value: bool, last: bool) -> bool {
    let full_w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(full_w, ROW_H), egui::Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter();
    painter.text(
        egui::pos2(rect.left() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.5),
        colors::TEXT,
    );
    let switch_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 21.0, rect.center().y),
        egui::vec2(34.0, 19.0),
    );
    let fill = if value {
        colors::ACCENT
    } else if hovered {
        egui::Color32::from_rgb(198, 204, 214)
    } else {
        colors::SWITCH_OFF_BG
    };
    painter.rect_filled(switch_rect, egui::CornerRadius::same(10), fill);
    let knob_x = if value {
        switch_rect.right() - 9.5
    } else {
        switch_rect.left() + 9.5
    };
    painter.circle_filled(
        egui::pos2(knob_x, switch_rect.center().y),
        7.5,
        egui::Color32::WHITE,
    );
    if !last {
        painter.line_segment(
            [
                egui::pos2(rect.left() + 4.0, rect.bottom() - 0.5),
                egui::pos2(rect.right() - 4.0, rect.bottom() - 0.5),
            ],
            egui::Stroke::new(1.0, colors::DIVIDER),
        );
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

impl eframe::App for DiaryApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 每帧观察 IME 事件（包括隐藏时收到的 Disabled），跨帧维护组字状态。
        self.ime_blocked = ctx.input(|i| self.ime.should_block(&i.events, Instant::now()));
        self.process_commands(ctx);
        if self.pending_settings_on_start {
            self.pending_settings_on_start = false;
            self.open_settings(ctx);
            // open_settings 会清掉旧状态，这里重新跑一次以保留注册失败的说明。
            let _ = self.reapply_hotkeys(true);
        }
        if self.foreground_pending {
            self.foreground_pending = false;
            #[cfg(windows)]
            force_foreground(self.hwnd);
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            if self.quitting {
                return;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide(ctx);
            return;
        }
        if self.quitting || !self.gui_visible {
            return;
        }

        self.track_position(ctx);

        let was_recording = self.recording.is_some();
        if was_recording {
            self.handle_recording_input(ctx);
        } else if self.mode == Mode::Input {
            self.handle_input_shortcuts(ctx);
        } else if self.mode == Mode::Settings && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.close_settings(ctx);
        }
        if !self.gui_visible {
            return;
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::TRANSPARENT)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| match self.mode {
                Mode::Input => self.input_ui(ctx, ui),
                Mode::Settings => self.settings_ui(ctx, ui),
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse_and_roundtrip() {
        for target in [
            RecTarget::GlobalShow,
            RecTarget::GlobalSettings,
            RecTarget::GlobalTopmost,
            RecTarget::Submit,
            RecTarget::SubmitKeep,
            RecTarget::Newline,
            RecTarget::Clear,
            RecTarget::Hide,
        ] {
            let raw = default_value(target);
            if target.is_global() {
                assert!(
                    parse_global_key(raw).unwrap().is_some(),
                    "default {raw} must parse as global key"
                );
                continue;
            }
            let combo = KeyCombo::parse(raw).unwrap_or_else(|| panic!("default {raw} must parse"));
            let again = KeyCombo::parse(&combo.display()).unwrap_or_else(|| panic!("display {} must reparse", combo.display()));
            assert_eq!(combo.canonical(), again.canonical(), "roundtrip {raw}");
        }
        assert!(matches!(
            parse_global_key("DoubleCtrl").unwrap(),
            Some(GlobalKey::DoubleCtrl)
        ));
        assert_eq!(shortcut_label("DoubleCtrl", true).as_deref(), Some("双击 Ctrl"));
    }

    #[test]
    fn hotkey_toggle_hides_only_when_focused() {
        assert!(!should_hide_on_toggle(false, false));
        assert!(!should_hide_on_toggle(false, true));
        assert!(!should_hide_on_toggle(true, false));
        assert!(should_hide_on_toggle(true, true));
    }

    #[test]
    fn global_hotkeys_need_modifier_and_supported_key() {
        assert!(parse_global_hotkey("").unwrap().is_none());
        assert!(parse_global_hotkey("Ctrl+Alt+D").unwrap().is_some());
        assert!(parse_global_hotkey("Super+Alt+D").unwrap().is_some());
        assert!(parse_global_hotkey("Enter").is_err());
        assert!(parse_global_hotkey("Shift+D").is_err());
        assert!(parse_global_hotkey("Ctrl+Alt+Enter").unwrap().is_some());
        assert!(parse_global_hotkey("Ctrl+Alt+F2").unwrap().is_some());
        assert!(parse_global_hotkey("Ctrl+Alt+不存在的键").is_err());
    }

    #[test]
    fn inwindow_combo_matching_is_exact() {
        let enter = KeyCombo::parse("Enter").unwrap();
        let plain = egui::Modifiers::NONE;
        let shifted = egui::Modifiers::SHIFT;
        assert!(enter.matches(egui::Key::Enter, &plain));
        assert!(!enter.matches(egui::Key::Enter, &shifted));
        let newline = KeyCombo::parse("Shift+Enter").unwrap();
        assert!(newline.matches(egui::Key::Enter, &shifted));
        assert!(!newline.matches(egui::Key::Enter, &plain));
    }

    #[test]
    fn ime_composition_blocks_enter_across_frames() {
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut plain = ImeTracker::default();
        let t0 = Instant::now();
        assert!(!plain.should_block(std::slice::from_ref(&enter), t0), "无输入法时回车照常提交");

        // 组字（Preedit）发生在上一帧，本帧只有回车 —— 必须继续屏蔽。
        let preedit = vec![egui::Event::Ime(egui::ImeEvent::Preedit("ai".into()))];
        assert!(plain.should_block(&preedit, t0));
        assert!(
            plain.should_block(std::slice::from_ref(&enter), t0 + Duration::from_millis(50)),
            "组字期间的回车不能提交"
        );
        let commit = vec![
            egui::Event::Ime(egui::ImeEvent::Commit("ai".into())),
            egui::Event::Ime(egui::ImeEvent::Disabled),
        ];
        assert!(plain.should_block(&commit, t0 + Duration::from_millis(100)));
        assert!(
            plain.should_block(&[], t0 + Duration::from_millis(180)),
            "上屏后 150ms 内的惯性回车要吞掉"
        );
        assert!(
            !plain.should_block(&[], t0 + Duration::from_millis(300)),
            "冷却结束后恢复正常提交"
        );
        // 新一次组字取消后恢复。
        let preedit2 = vec![egui::Event::Ime(egui::ImeEvent::Preedit("ni".into()))];
        assert!(plain.should_block(&preedit2, t0 + Duration::from_millis(400)));
        let cancel = vec![egui::Event::Ime(egui::ImeEvent::Preedit(String::new()))];
        assert!(plain.should_block(&cancel, t0 + Duration::from_millis(450)));
        assert!(!plain.should_block(&[], t0 + Duration::from_millis(460)));
    }

    #[test]
    fn global_defaults_are_distinct_and_topmost_falls_back() {
        let mut seen: Vec<u32> = Vec::new();
        for (_, t) in GLOBAL_ROWS {
            let canon = match parse_global_key(default_value(t)).expect("global default must parse") {
                Some(GlobalKey::DoubleCtrl) => u32::MAX,
                Some(GlobalKey::Combo(c)) => c.id(),
                None => panic!("global default must be enabled"),
            };
            assert!(!seen.contains(&canon), "duplicate default {canon}");
            seen.push(canon);
        }
        let cfg = Config::default();
        assert!(KeyCombo::parse(&cfg.topmost_hotkey).is_some());
        let fallback: Config = serde_json::from_str("{\"global_hotkey\":\"Ctrl+Alt+D\"}").unwrap();
        assert_eq!(fallback.topmost_hotkey, cfg.topmost_hotkey);
        let migrated: Config =
            serde_json::from_str("{\"toggle_topmost_key\":\"Ctrl+Alt+Shift+X\"}").unwrap();
        assert_eq!(migrated.topmost_hotkey, "Ctrl+Alt+Shift+X");
    }

    #[test]
    fn shortcut_defaults_match_config_defaults() {
        let cfg = Config::default();
        for (_, target) in GLOBAL_ROWS.iter().chain(INWINDOW_ROWS.iter()) {
            let configured = match target {
                RecTarget::GlobalShow => cfg.global_hotkey.as_str(),
                RecTarget::GlobalSettings => cfg.settings_hotkey.as_str(),
                RecTarget::GlobalTopmost => cfg.topmost_hotkey.as_str(),
                RecTarget::Submit => cfg.submit_key.as_str(),
                RecTarget::SubmitKeep => cfg.submit_keep_open_key.as_str(),
                RecTarget::Newline => cfg.newline_key.as_str(),
                RecTarget::Clear => cfg.clear_draft_key.as_str(),
                RecTarget::Hide => cfg.hide_key.as_str(),
            };
            assert_eq!(default_value(*target), configured);
        }
    }

    #[test]
    fn restored_defaults_resets_everything_except_diary_dir() {
        let defaults = Config::default();
        let mut current = defaults.clone();
        current.diary_dir = r"D:\日记\Daily".to_string();
        current.global_hotkey = "Ctrl+Alt+D".to_string();
        current.settings_hotkey = "Ctrl+Alt+Shift+S".to_string();
        current.topmost_hotkey = "Ctrl+Alt+Shift+T".to_string();
        current.submit_key = "Ctrl+Enter".to_string();
        current.submit_keep_open_key = "Shift+Enter".to_string();
        current.newline_key = "Enter".to_string();
        current.clear_draft_key = "Esc".to_string();
        current.hide_key = "F2".to_string();
        current.always_on_top = !defaults.always_on_top;
        current.hide_on_submit = !defaults.hide_on_submit;
        current.tray_icon = !defaults.tray_icon;
        current.window_width = 999.0;
        current.window_height = 888.0;

        let restored = restored_defaults(&current);
        assert_eq!(restored.diary_dir, r"D:\日记\Daily");
        assert_eq!(restored.global_hotkey, defaults.global_hotkey);
        assert_eq!(restored.settings_hotkey, defaults.settings_hotkey);
        assert_eq!(restored.topmost_hotkey, defaults.topmost_hotkey);
        assert_eq!(restored.submit_key, defaults.submit_key);
        assert_eq!(restored.submit_keep_open_key, defaults.submit_keep_open_key);
        assert_eq!(restored.newline_key, defaults.newline_key);
        assert_eq!(restored.clear_draft_key, defaults.clear_draft_key);
        assert_eq!(restored.hide_key, defaults.hide_key);
        assert_eq!(restored.always_on_top, defaults.always_on_top);
        assert_eq!(restored.hide_on_submit, defaults.hide_on_submit);
        assert_eq!(restored.tray_icon, defaults.tray_icon);
        assert_eq!(restored.window_width, defaults.window_width);
        assert_eq!(restored.window_height, defaults.window_height);

    }

    #[test]
    fn restored_defaults_is_idempotent_and_handles_empty_dir() {
        let mut current = Config::default();
        current.diary_dir = String::new();
        current.hide_on_submit = false;
        let once = restored_defaults(&current);
        let twice = restored_defaults(&once);
        assert_eq!(once.diary_dir, "");
        assert_eq!(serde_json::to_value(&once).unwrap(), serde_json::to_value(&twice).unwrap());
    }

    #[test]
    #[ignore = "占用真实全局快捷键，需单独手动跑"]
    fn hotkey_triple_registers_and_suspends() {
        let ids = Arc::new(Mutex::new([0u32; 3]));
        let mut ctl = HotkeyCtl::new(ids.clone()).expect("manager");
        let show = parse_global_hotkey("Ctrl+Alt+D").unwrap().unwrap();
        let settings = parse_global_hotkey("Ctrl+Alt+S").unwrap().unwrap();
        let top = parse_global_hotkey(default_value(RecTarget::GlobalTopmost)).unwrap().unwrap();
        let r = ctl.register_all([Some(show), Some(settings), Some(top)]);
        assert_eq!(r, [Some(true), Some(true), Some(true)]);
        {
            let g = ids.lock().unwrap();
            assert_ne!(g[0], 0);
            assert_ne!(g[1], 0);
            assert_ne!(g[2], 0);
            assert_ne!(g[0], g[1]);
            assert_ne!(g[1], g[2]);
            assert_ne!(g[0], g[2]);
        }
        ctl.suspend();
        assert_eq!(*ids.lock().unwrap(), [0, 0, 0]);
    }
    #[test]
    fn plain_character_keys_are_not_allowed_in_window() {
        assert!(is_plain_text_key(egui::Key::A));
        assert!(is_plain_text_key(egui::Key::Num5));
        assert!(is_plain_text_key(egui::Key::Space));
        assert!(is_plain_text_key(egui::Key::Minus));
        assert!(is_plain_text_key(egui::Key::ArrowUp));
        assert!(is_plain_text_key(egui::Key::Home));
        assert!(is_plain_text_key(egui::Key::Tab));
        assert!(!is_plain_text_key(egui::Key::Enter));
        assert!(!is_plain_text_key(egui::Key::Escape));
        assert!(!is_plain_text_key(egui::Key::F2));
    }
}
