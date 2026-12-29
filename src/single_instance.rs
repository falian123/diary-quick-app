//! 单实例：Windows 用命名互斥量；macOS 用配置目录下的 flock 锁文件。

pub struct InstanceGuard {
    #[cfg(windows)]
    _handle: *mut core::ffi::c_void,
    #[cfg(unix)]
    _file: Option<std::fs::File>,
}

/// 返回 None 表示已有实例在运行。
pub fn acquire() -> Option<InstanceGuard> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name: Vec<u16> = "Local\\diary-quick-single-instance"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            // 无法创建互斥量时不阻断启动（宁可多开也不要打不开）。
            return Some(InstanceGuard { _handle: handle });
        }
        if unsafe { GetLastError() } == 183 {
            // ERROR_ALREADY_EXISTS
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(InstanceGuard { _handle: handle })
    }

    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;

        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        let path = crate::config::Config::config_path().with_file_name("diary-quick.lock");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(&path)
            .ok();
        match file {
            Some(f) => {
                // LOCK_EX | LOCK_NB
                if unsafe { flock(f.as_raw_fd(), 2 | 4) } != 0 {
                    return None;
                }
                Some(InstanceGuard { _file: Some(f) })
            }
            None => Some(InstanceGuard { _file: None }),
        }
    }
}
