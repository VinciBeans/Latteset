//! 根文件命名与日志/错误条目助手（自 runner.rs 逐字外移）。
//!
//! 职责：根文件名 / 词干、`.log` 文本 → 错误条目、引擎状态环尾部。

use std::path::Path;
use std::sync::{Arc, Mutex};

use latteset_core::log_parser::{diagnose, parse_log, MessageKind};
use latteset_core::types::{ErrorEntry, ErrorKind};

/// 根文件相对项目根的名字（posix 分隔）。
pub(crate) fn input_name(root_file: &Path, project_root: &Path) -> String {
    root_file
        .strip_prefix(project_root)
        .unwrap_or(root_file)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn root_stem(root_file: &Path) -> String {
    root_file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "main".to_owned())
}

/// `.log` 文本 → 错误条目（终态含警告，诊断走 core 的 `diagnose`）。
/// 库形态的日志来自**我们 I/O 层捕获的 `<stem>.log`**。
pub(crate) fn entries_from_log(text: &str, warnings: bool) -> Vec<ErrorEntry> {
    parse_log(text)
        .into_iter()
        .filter(|m| warnings || m.kind == MessageKind::Error)
        .map(|m| ErrorEntry {
            message: m.message.clone(),
            file: m.file.clone(),
            line: m.line,
            kind: ErrorKind::ContentError,
            diagnosis: diagnose(&m),
        })
        .collect()
}

/// 引擎状态环的尾部（失败时补一行证据，与 IoError 分支同口径）。
pub(crate) fn log_tail(log_ring: &Arc<Mutex<Vec<String>>>) -> String {
    let ring = log_ring.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let tail: Vec<String> = ring.iter().rev().take(5).cloned().collect();
    if tail.is_empty() {
        String::new()
    } else {
        format!("；引擎状态尾部：{}", tail.join(" | "))
    }
}
