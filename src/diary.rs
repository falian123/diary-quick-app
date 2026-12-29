use chrono::{Local, NaiveDateTime};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

const LOCK_STALE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const TAIL_BYTES: u64 = 8192;

#[derive(Debug)]
pub enum DiaryError {
    NoDir,
    Empty,
    Timeout(String),
    Io(String),
    Verify(String),
    Undo(String),
}

impl fmt::Display for DiaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiaryError::NoDir => write!(
                f,
                "未配置日记目录：请在程序同目录的 diary-config.json 填 diary_dir，或设置 DIARY_DIR 环境变量"
            ),
            DiaryError::Empty => write!(f, "内容为空，未写入"),
            DiaryError::Timeout(msg) => write!(f, "写盘超时或被占用：{}", msg),
            DiaryError::Io(msg) => write!(f, "写入失败：{}", msg),
            DiaryError::Verify(msg) => write!(f, "写后校验未通过，请手工检查：{}", msg),
            DiaryError::Undo(msg) => write!(f, "撤回失败：{}", msg),
        }
    }
}

#[allow(dead_code)]
#[derive(Debug)]
pub struct AppendInfo {
    pub path: PathBuf,
    pub count: usize,
    /// 本次追加开始处的文件字节偏移。
    pub offset: u64,
    /// 本次实际追加的原始字节（含分隔空行与换行符转换后的内容）。
    pub written: Vec<u8>,
}

pub fn normalize(content: &str) -> String {
    content.replace("\r\n", "\n").replace('\r', "\n").trim_matches('\n').to_string()
}

fn build_entry(content: &str, now: NaiveDateTime) -> String {
    let mut out = String::new();
    for (i, line) in content.split('\n').enumerate() {
        if i == 0 {
            out.push_str(&format!("- {} {}\n", now.format("%H:%M:%S"), line));
        } else {
            out.push('\t');
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn read_tail(path: &Path) -> io::Result<Vec<u8>> {
    let mut f = fs::File::open(path)?;
    let size = f.metadata()?.len();
    f.seek(SeekFrom::Start(size.saturating_sub(TAIL_BYTES)))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    Ok(buf)
}

fn prefix_and_newline(path: &Path) -> (String, &'static str) {
    let raw = match read_tail(path) {
        Ok(v) => v,
        Err(_) => return (String::new(), "\n"),
    };
    if raw.is_empty() {
        return (String::new(), "\n");
    }
    let newline = if raw.windows(2).any(|w| w == b"\r\n") { "\r\n" } else { "\n" };
    let text = String::from_utf8_lossy(&raw).replace("\r\n", "\n").replace('\r', "\n");
    let mut prefix = String::new();
    if !text.ends_with('\n') {
        prefix.push('\n');
    }
    if !text.ends_with("\n\n") {
        prefix.push('\n');
    }
    (prefix, newline)
}

fn acquire_lock(lock_path: &Path, timeout: Duration) -> Result<(), DiaryError> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match OpenOptions::new().write(true).create_new(true).open(lock_path) {
            Ok(mut f) => {
                let _ = f.write_all(format!("{}\n", std::process::id()).as_bytes());
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if let Ok(meta) = fs::metadata(lock_path) {
                    if let Ok(modified) = meta.modified() {
                        if SystemTime::now()
                            .duration_since(modified)
                            .unwrap_or(Duration::ZERO)
                            > LOCK_STALE
                        {
                            let _ = fs::remove_file(lock_path);
                            continue;
                        }
                    }
                }
                if std::time::Instant::now() >= deadline {
                    return Err(DiaryError::Timeout(format!(
                        "等待写入锁超过 {:.0}s：{}",
                        timeout.as_secs_f32(),
                        lock_path.display()
                    )));
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(e) => return Err(DiaryError::Io(e.to_string())),
        }
    }
}

fn count_entries(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let rest = line.strip_prefix("- ").unwrap_or("");
            let bytes = rest.as_bytes();
            bytes.len() >= 5
                && bytes[0].is_ascii_digit()
                && bytes[1].is_ascii_digit()
                && bytes[2] == b':'
                && bytes[3].is_ascii_digit()
                && bytes[4].is_ascii_digit()
                && bytes.get(5) == Some(&b' ')
                || (bytes.len() >= 8
                    && bytes[0].is_ascii_digit()
                    && bytes[1].is_ascii_digit()
                    && bytes[2] == b':'
                    && bytes[3].is_ascii_digit()
                    && bytes[4].is_ascii_digit()
                    && bytes[5] == b':'
                    && bytes[6].is_ascii_digit()
                    && bytes[7].is_ascii_digit()
                    && bytes.get(8) == Some(&b' '))
        })
        .count()
}

pub fn append_entry(
    diary_dir: Option<&Path>,
    content: &str,
    timeout: Duration,
    now: NaiveDateTime,
) -> Result<AppendInfo, DiaryError> {
    let dir = diary_dir.ok_or(DiaryError::NoDir)?;
    let content = normalize(content);
    if content.trim().is_empty() {
        return Err(DiaryError::Empty);
    }

    if !dir.is_dir() {
        return Err(DiaryError::Io(format!(
            "日记目录不存在或不是文件夹：{}",
            dir.display()
        )));
    }
    let path = dir.join(format!("{}.md", now.format("%Y-%m-%d")));
    let lock_path = dir.join(format!(".{}.md.lock", now.format("%Y-%m-%d")));
    let entry = build_entry(&content, now);

    acquire_lock(&lock_path, timeout)?;
    let result = (|| {
        let offset = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let (prefix, newline) = prefix_and_newline(&path);
        let payload = format!("{}{}", prefix, entry).replace('\n', newline).into_bytes();
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| DiaryError::Io(e.to_string()))?;
        f.write_all(&payload).map_err(|e| DiaryError::Io(e.to_string()))?;
        f.flush().map_err(|e| DiaryError::Io(e.to_string()))?;
        f.sync_all().map_err(|e| DiaryError::Io(e.to_string()))?;
        drop(f);

        let data = fs::read(&path).map_err(|e| DiaryError::Io(e.to_string()))?;
        if data.len() < payload.len() || &data[data.len() - payload.len()..] != payload.as_slice() {
            return Err(DiaryError::Verify(format!("文件末尾与预期不一致：{}", path.display())));
        }
        let text = String::from_utf8_lossy(&data).trim_start_matches('\u{feff}').to_string();
        Ok(AppendInfo {
            path: path.clone(),
            count: count_entries(&text),
            offset,
            written: payload,
        })
    })();
    let _ = fs::remove_file(&lock_path);
    result
}

pub fn append_now(diary_dir: Option<&Path>, content: &str) -> Result<AppendInfo, DiaryError> {
    append_entry(diary_dir, content, Duration::from_secs(15), Local::now().naive_local())
}

/// 撤回一次刚完成的追加：仅当文件仍精确以该次写入的字节结尾时才截断回去。
pub fn undo_entry(
    path: &Path,
    offset: u64,
    written: &[u8],
    timeout: Duration,
) -> Result<(), DiaryError> {
    if written.is_empty() {
        return Err(DiaryError::Undo("记录内容为空，无法撤回".into()));
    }
    if path.file_name().and_then(|s| s.to_str()).is_none() {
        return Err(DiaryError::Undo(format!("无效文件路径：{}", path.display())));
    }
    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap().to_string();
    let lock_path = path.with_file_name(format!(".{}.lock", file_name));
    acquire_lock(&lock_path, timeout)?;
    let result = (|| {
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| DiaryError::Undo(format!("打不开日记文件：{}", e)))?;
        let len = f.metadata().map_err(|e| DiaryError::Undo(e.to_string()))?.len();
        let expected = offset
            .checked_add(written.len() as u64)
            .ok_or_else(|| DiaryError::Undo("偏移量溢出".into()))?;
        if len != expected {
            return Err(DiaryError::Undo(
                "这条写入之后文件又发生了变化（可能被追加或编辑），已取消撤回".into(),
            ));
        }
        let mut tail = vec![0u8; written.len()];
        f.seek(SeekFrom::Start(offset))
            .map_err(|e| DiaryError::Undo(e.to_string()))?;
        f.read_exact(&mut tail).map_err(|e| DiaryError::Undo(e.to_string()))?;
        if tail != written {
            return Err(DiaryError::Undo(
                "文件末尾内容与刚写入的不一致，已取消撤回".into(),
            ));
        }
        f.set_len(offset).map_err(|e| DiaryError::Undo(e.to_string()))?;
        f.sync_all().map_err(|e| DiaryError::Undo(e.to_string()))?;
        let actual = fs::metadata(path)
            .map_err(|e| DiaryError::Undo(e.to_string()))?
            .len();
        if actual != offset {
            return Err(DiaryError::Undo("撤回后文件长度异常，请手工检查".into()));
        }
        Ok(())
    })();
    let _ = fs::remove_file(&lock_path);
    result
}

pub fn undo_now(path: &Path, offset: u64, written: &[u8]) -> Result<(), DiaryError> {
    undo_entry(path, offset, written, Duration::from_secs(15))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "diary_quick_test_{}_{}_{}",
            tag,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn t11_missing_dir_is_error_and_not_created() {
        let missing = std::env::temp_dir().join(format!(
            "diary_quick_missing_{}_{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let err = append_entry(Some(&missing), "内容", Duration::from_secs(5), fixed()).unwrap_err();
        assert!(err.to_string().contains("日记目录不存在"));
        assert!(!missing.exists(), "不存在的目录不应被悄悄创建");
    }

    fn fixed() -> NaiveDateTime {
        NaiveDateTime::parse_from_str("2026-01-02 03:04:05", "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn t01_basic_write() {
        let dir = temp_dir("t01");
        let info = append_entry(Some(&dir), "今天跑了5公里", Duration::from_secs(5), fixed()).unwrap();
        assert_eq!(info.path.file_name().unwrap(), "2026-01-02.md");
        assert_eq!(fs::read_to_string(&info.path).unwrap(), "- 03:04:05 今天跑了5公里\n");
        assert_eq!(info.count, 1);
    }

    #[test]
    fn t02_blank_line_separator() {
        let dir = temp_dir("t02");
        append_entry(Some(&dir), "今天跑了5公里", Duration::from_secs(5), fixed()).unwrap();
        let info = append_entry(Some(&dir), "第二条", Duration::from_secs(5), fixed()).unwrap();
        assert_eq!(
            fs::read_to_string(&info.path).unwrap(),
            "- 03:04:05 今天跑了5公里\n\n- 03:04:05 第二条\n"
        );
        assert_eq!(info.count, 2);
    }

    #[test]
    fn t03_multiline_tab_indent() {
        let dir = temp_dir("t03");
        let info =
            append_entry(Some(&dir), "标题行\n第二行\n第三行", Duration::from_secs(5), fixed()).unwrap();
        let text = fs::read_to_string(&info.path).unwrap();
        assert_eq!(text, "- 03:04:05 标题行\n\t第二行\n\t第三行\n");
        assert_eq!(info.count, 1);
    }

    #[test]
    fn t04_preserve_spaces() {
        let dir = temp_dir("t04");
        let info = append_entry(Some(&dir), "  前后空格  ", Duration::from_secs(5), fixed()).unwrap();
        assert_eq!(fs::read_to_string(&info.path).unwrap(), "- 03:04:05   前后空格  \n");
    }

    #[test]
    fn t05_reject_empty() {
        let dir = temp_dir("t05");
        let err = append_entry(Some(&dir), "  \n  ", Duration::from_secs(5), fixed()).unwrap_err();
        assert!(matches!(err, DiaryError::Empty));
        assert!(!dir.join("2026-01-02.md").exists());
    }

    #[test]
    fn t06_no_trailing_newline() {
        let dir = temp_dir("t06");
        fs::write(dir.join("2026-01-02.md"), "旧内容没有换行").unwrap();
        let info = append_entry(Some(&dir), "新增", Duration::from_secs(5), fixed()).unwrap();
        assert_eq!(
            fs::read_to_string(&info.path).unwrap(),
            "旧内容没有换行\n\n- 03:04:05 新增\n"
        );
    }

    #[test]
    fn t07_crlf_follow() {
        let dir = temp_dir("t07");
        fs::write(dir.join("2026-01-02.md"), b"- 01:00:00 old\r\n").unwrap();
        let info = append_entry(Some(&dir), "新增", Duration::from_secs(5), fixed()).unwrap();
        assert_eq!(
            fs::read(&info.path).unwrap(),
            "- 01:00:00 old\r\n\r\n- 03:04:05 新增\r\n".as_bytes()
        );
    }

    #[test]
    fn t08_legacy_count() {
        let dir = temp_dir("t08");
        fs::write(dir.join("2026-01-02.md"), "- 08:00 旧格式条目\n").unwrap();
        let info = append_entry(Some(&dir), "新增", Duration::from_secs(5), fixed()).unwrap();
        assert_eq!(info.count, 2);
    }

    #[test]
    fn t09_stale_lock_cleanup() {
        let dir = temp_dir("t09");
        let lock = dir.join(".2026-01-02.md.lock");
        fs::write(&lock, "99999").unwrap();
        let old = SystemTime::now() - LOCK_STALE - Duration::from_secs(5);
        fs::OpenOptions::new()
            .write(true)
            .open(&lock)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let info = append_entry(Some(&dir), "锁清理", Duration::from_secs(5), fixed()).unwrap();
        assert_eq!(info.count, 1);
        assert!(!lock.exists());
    }

    #[test]
    fn t10_no_dir_configured() {
        let err = append_entry(None, "测试", Duration::from_secs(5), fixed()).unwrap_err();
        assert!(matches!(err, DiaryError::NoDir));
    }

    #[test]
    fn t12_undo_restores_exact_previous_bytes() {
        let dir = temp_dir("t12");
        let path = dir.join("2026-01-02.md");
        fs::write(&path, "旧内容没有换行").unwrap();
        let before = fs::read(&path).unwrap();
        let info = append_entry(Some(&dir), "写错了\n第二行", Duration::from_secs(5), fixed()).unwrap();
        assert_ne!(fs::read(&path).unwrap(), before);
        undo_entry(&info.path, info.offset, &info.written, Duration::from_secs(5)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!dir.join(".2026-01-02.md.lock").exists());
    }

    #[test]
    fn t13_undo_first_entry_leaves_empty_file() {
        let dir = temp_dir("t13");
        let info = append_entry(Some(&dir), "第一条", Duration::from_secs(5), fixed()).unwrap();
        undo_entry(&info.path, info.offset, &info.written, Duration::from_secs(5)).unwrap();
        assert_eq!(info.offset, 0);
        assert_eq!(fs::read_to_string(&info.path).unwrap(), "");
    }

    #[test]
    fn t14_undo_refuses_when_file_changed_after_write() {
        let dir = temp_dir("t14");
        let info = append_entry(Some(&dir), "第一条", Duration::from_secs(5), fixed()).unwrap();
        let mut f = OpenOptions::new().append(true).open(&info.path).unwrap();
        f.write_all("- 09:00:00 外部追加\n".as_bytes()).unwrap();
        let snapshot = fs::read(&info.path).unwrap();
        let err = undo_entry(&info.path, info.offset, &info.written, Duration::from_secs(5)).unwrap_err();
        assert!(matches!(err, DiaryError::Undo(_)), "got {err:?}");
        assert_eq!(fs::read(&info.path).unwrap(), snapshot);
    }

    #[test]
    fn t15_undo_requires_exact_tail_bytes() {
        let dir = temp_dir("t15");
        let info = append_entry(Some(&dir), "第一条", Duration::from_secs(5), fixed()).unwrap();
        let mut wrong = info.written.clone();
        let last = wrong.len() - 1;
        wrong[last] = b'X';
        let len_before = fs::metadata(&info.path).unwrap().len();
        let err = undo_entry(&info.path, info.offset, &wrong, Duration::from_secs(5)).unwrap_err();
        assert!(matches!(err, DiaryError::Undo(_)), "got {err:?}");
        assert_eq!(fs::metadata(&info.path).unwrap().len(), len_before);
    }
}
