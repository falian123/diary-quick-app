//! 双击 Ctrl 触发器：Windows 低层键盘钩子 / macOS CGEventTap（需辅助功能权限）。
//!
//! 规则：每次 Ctrl 按下到松开不超过 350ms，且按住期间没有按其它键；
//! 两次这样的“干净轻点”相隔不超过 450ms 触发一次。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_HOLD: Duration = Duration::from_millis(350);
const DOUBLE_WINDOW: Duration = Duration::from_millis(450);

static ENABLED: AtomicBool = AtomicBool::new(false);
static CALLBACK: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyKind {
    CtrlDown,
    CtrlUp,
    OtherDown(u32),
    OtherUp(u32),
}

#[derive(Default)]
struct DoubleTapDetector {
    ctrl_down: bool,
    down_at: Option<Instant>,
    other_during: bool,
    last_tap: Option<Instant>,
    held_others: Vec<u32>,
}

impl DoubleTapDetector {
    const fn new() -> Self {
        Self {
            ctrl_down: false,
            down_at: None,
            other_during: false,
            last_tap: None,
            held_others: Vec::new(),
        }
    }

    fn on_event(&mut self, kind: KeyKind, now: Instant) -> bool {
        match kind {
            KeyKind::OtherDown(id) => {
                if !self.held_others.contains(&id) {
                    self.held_others.push(id);
                    if self.ctrl_down {
                        self.other_during = true;
                    }
                    self.last_tap = None;
                }
                false
            }
            KeyKind::OtherUp(id) => {
                self.held_others.retain(|&x| x != id);
                false
            }
            KeyKind::CtrlDown => {
                if !self.ctrl_down {
                    self.ctrl_down = true;
                    self.down_at = Some(now);
                    self.other_during = !self.held_others.is_empty();
                }
                false
            }
            KeyKind::CtrlUp => {
                if !self.ctrl_down {
                    return false;
                }
                self.ctrl_down = false;
                let clean = !self.other_during
                    && self
                        .down_at
                        .is_some_and(|d| now.saturating_duration_since(d) <= MAX_HOLD);
                self.down_at = None;
                if !clean {
                    return false;
                }
                if let Some(last) = self.last_tap.take() {
                    if now.saturating_duration_since(last) <= DOUBLE_WINDOW {
                        return true;
                    }
                }
                self.last_tap = Some(now);
                false
            }
        }
    }
}

static DETECTOR: Mutex<DoubleTapDetector> = Mutex::new(DoubleTapDetector::new());

pub fn set_enabled(on: bool) {
    if on && !ENABLED.load(Ordering::SeqCst) {
        if let Ok(mut d) = DETECTOR.lock() {
            *d = DoubleTapDetector::new();
        }
    }
    ENABLED.store(on, Ordering::SeqCst);
}

fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// 安装一次监听。返回是否可用（Windows 钩子安装成功 / macOS 已授权且 tap 创建成功）。
pub fn install(cb: Box<dyn Fn() + Send + Sync>) -> bool {
    let _ = CALLBACK.set(cb);
    platform::install()
}

fn handle_event(kind: KeyKind, now: Instant) -> bool {
    if !enabled() {
        return false;
    }
    let fire = match DETECTOR.lock() {
        Ok(mut d) => d.on_event(kind, now),
        Err(_) => false,
    };
    if fire {
        if let Some(cb) = CALLBACK.get() {
            cb();
        }
    }
    fire
}

#[cfg(windows)]
mod platform {
    use super::*;
    use core::ffi::c_void;

    const WH_KEYBOARD_LL: i32 = 13;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const WM_SYSKEYDOWN: u32 = 0x0104;
    const WM_SYSKEYUP: u32 = 0x0105;
    const LLKHF_INJECTED: u32 = 0x10;

    #[repr(C)]
    struct KbdLlHookStruct {
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        l_private: u32,
    }

    type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowsHookExW(idhook: i32, lpfn: Option<HookProc>, hmod: *mut c_void, thread_id: u32) -> *mut c_void;
        fn CallNextHookEx(hhk: *mut c_void, code: i32, wparam: usize, lparam: isize) -> isize;
        fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }

    pub(super) fn install() -> bool {
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let spawned = std::thread::Builder::new()
            .name("double-ctrl".into())
            .spawn(move || unsafe {
                let hmod = GetModuleHandleW(std::ptr::null());
                let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hmod, 0);
                if hook.is_null() {
                    let _ = tx.send(false);
                    return;
                }
                let _ = tx.send(true);
                let mut msg: Msg = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
                UnhookWindowsHookEx(hook);
            })
            .is_ok();
        spawned && rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: usize, lparam: isize) -> isize {
        if code >= 0 && enabled() {
            let info = &*(lparam as *const KbdLlHookStruct);
            if info.flags & LLKHF_INJECTED == 0 {
                let msg = wparam as u32;
                let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
                let up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
                if down || up {
                    let ctrl = matches!(info.vk_code, 0x11 | 0xA2 | 0xA3);
                    let kind = match (ctrl, down) {
                        (true, true) => Some(KeyKind::CtrlDown),
                        (true, false) => Some(KeyKind::CtrlUp),
                        (false, true) => Some(KeyKind::OtherDown(info.vk_code)),
                        (false, false) => Some(KeyKind::OtherUp(info.vk_code)),
                    };
                    if let Some(kind) = kind {
                        let _ = handle_event(kind, Instant::now());
                    }
                }
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use core::ffi::c_void;
    use std::sync::atomic::{AtomicPtr, Ordering as AOrdering};

    const CG_KEY_DOWN: u32 = 10;
    const CG_KEY_UP: u32 = 11;
    const CG_FLAGS_CHANGED: u32 = 12;
    const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
    const FIELD_KEYCODE: u32 = 9;
    const FLAG_CONTROL: u64 = 0x0004_0000;
    const KEY_LEFT_CONTROL: i64 = 59;
    const KEY_RIGHT_CONTROL: i64 = 62;

    static TAP_PORT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: unsafe extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void,
            user_info: *mut c_void,
        ) -> *mut c_void;
        fn CGEventTapEnable(port: *mut c_void, enable: bool);
        fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
        fn CGEventGetFlags(event: *mut c_void) -> u64;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFMachPortCreateRunLoopSource(alloc: *mut c_void, port: *mut c_void, order: isize) -> *mut c_void;
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRun();
        static kCFRunLoopCommonModes: *const c_void;
    }

    fn mod_bit(keycode: i64) -> u64 {
        match keycode {
            56 | 60 => 0x0002_0000, // shift
            58 | 61 => 0x0008_0000, // option
            55 | 54 => 0x0010_0000, // command
            57 => 0x0001_0000,      // caps lock
            _ => 0,
        }
    }

    pub(super) fn install() -> bool {
        if unsafe { AXIsProcessTrusted() } == 0 {
            return false;
        }
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let spawned = std::thread::Builder::new()
            .name("double-ctrl".into())
            .spawn(move || unsafe {
                let mask: u64 = (1 << CG_KEY_DOWN) | (1 << CG_KEY_UP) | (1 << CG_FLAGS_CHANGED);
                // kCGSessionEventTap = 1, kCGHeadInsertEventTap = 0, kCGEventTapOptionListenOnly = 1
                let port = CGEventTapCreate(1, 0, 1, mask, tap_cb, std::ptr::null_mut());
                if port.is_null() {
                    let _ = tx.send(false);
                    return;
                }
                TAP_PORT.store(port, AOrdering::SeqCst);
                let source = CFMachPortCreateRunLoopSource(std::ptr::null_mut(), port, 0);
                if source.is_null() {
                    let _ = tx.send(false);
                    return;
                }
                let rl = CFRunLoopGetCurrent();
                CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
                CGEventTapEnable(port, true);
                let _ = tx.send(true);
                CFRunLoopRun();
            })
            .is_ok();
        spawned && rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
    }

    unsafe extern "C" fn tap_cb(
        _proxy: *mut c_void,
        etype: u32,
        event: *mut c_void,
        _user: *mut c_void,
    ) -> *mut c_void {
        if etype == TAP_DISABLED_BY_TIMEOUT || etype == TAP_DISABLED_BY_USER {
            let port = TAP_PORT.load(AOrdering::SeqCst);
            if !port.is_null() {
                CGEventTapEnable(port, true);
            }
            return event;
        }
        if enabled() {
            let keycode = CGEventGetIntegerValueField(event, FIELD_KEYCODE);
            let kind = match etype {
                CG_KEY_DOWN if keycode != KEY_LEFT_CONTROL && keycode != KEY_RIGHT_CONTROL => {
                    Some(KeyKind::OtherDown(keycode as u32))
                }
                CG_KEY_UP if keycode != KEY_LEFT_CONTROL && keycode != KEY_RIGHT_CONTROL => {
                    Some(KeyKind::OtherUp(keycode as u32))
                }
                CG_FLAGS_CHANGED if keycode == KEY_LEFT_CONTROL || keycode == KEY_RIGHT_CONTROL => {
                    let flags = CGEventGetFlags(event);
                    Some(if flags & FLAG_CONTROL != 0 {
                        KeyKind::CtrlDown
                    } else {
                        KeyKind::CtrlUp
                    })
                }
                CG_FLAGS_CHANGED => {
                    let bit = mod_bit(keycode);
                    if bit != 0 {
                        let flags = CGEventGetFlags(event);
                        Some(if flags & bit != 0 {
                            KeyKind::OtherDown(keycode as u32)
                        } else {
                            KeyKind::OtherUp(keycode as u32)
                        })
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(kind) = kind {
                let _ = handle_event(kind, Instant::now());
            }
        }
        event
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub(super) fn install() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(d: &mut DoubleTapDetector, t: Instant) -> bool {
        d.on_event(KeyKind::CtrlDown, t);
        d.on_event(KeyKind::CtrlUp, t + Duration::from_millis(80))
    }

    #[test]
    fn double_clean_tap_triggers_once() {
        let mut d = DoubleTapDetector::new();
        let t = Instant::now();
        assert!(!tap(&mut d, t));
        assert!(tap(&mut d, t + Duration::from_millis(300)));
        // 第三次轻点重新计数，不连续触发
        assert!(!tap(&mut d, t + Duration::from_millis(520)));
        assert!(tap(&mut d, t + Duration::from_millis(700)));
    }

    #[test]
    fn slow_or_long_press_does_not_count() {
        let mut d = DoubleTapDetector::new();
        let t = Instant::now();
        d.on_event(KeyKind::CtrlDown, t);
        d.on_event(KeyKind::CtrlUp, t + Duration::from_millis(500));
        assert!(!tap(&mut d, t + Duration::from_millis(600)));
        // 与第一次轻点间隔过长，不触发
        assert!(!tap(&mut d, t + Duration::from_millis(1400)));
    }

    #[test]
    fn other_key_during_hold_or_between_taps_cancels() {
        let mut d = DoubleTapDetector::new();
        let t = Instant::now();
        d.on_event(KeyKind::CtrlDown, t);
        d.on_event(KeyKind::OtherDown(67), t + Duration::from_millis(20));
        d.on_event(KeyKind::OtherUp(67), t + Duration::from_millis(60));
        d.on_event(KeyKind::CtrlUp, t + Duration::from_millis(80));
        assert!(!tap(&mut d, t + Duration::from_millis(200)));

        // 第一次轻点后按了其它键，之前的轻点作废
        let mut d = DoubleTapDetector::new();
        assert!(!tap(&mut d, t));
        d.on_event(KeyKind::OtherDown(65), t + Duration::from_millis(200));
        d.on_event(KeyKind::OtherUp(65), t + Duration::from_millis(230));
        assert!(!tap(&mut d, t + Duration::from_millis(320)));
        assert!(tap(&mut d, t + Duration::from_millis(500)));
    }

    #[test]
    fn other_key_held_when_ctrl_pressed_invalidates() {
        let mut d = DoubleTapDetector::new();
        let t = Instant::now();
        d.on_event(KeyKind::OtherDown(65), t);
        d.on_event(KeyKind::CtrlDown, t + Duration::from_millis(10));
        d.on_event(KeyKind::CtrlUp, t + Duration::from_millis(60));
        d.on_event(KeyKind::OtherUp(65), t + Duration::from_millis(70));
        assert!(!tap(&mut d, t + Duration::from_millis(120)));
    }

    #[test]
    fn stray_ctrl_up_is_ignored() {
        let mut d = DoubleTapDetector::new();
        let t = Instant::now();
        assert!(!d.on_event(KeyKind::CtrlUp, t));
        assert!(!tap(&mut d, t));
    }
}
