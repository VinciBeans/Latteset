//! 捕获表读取助手（自 runner.rs 逐字外移）。
//!
//! 职责：从内存捕获表读取某输出的字节 / 文本 / 已完成页数。

use crate::io::SharedCapture;

/// 捕获表里某个输出的字节（页哈希要用**原始字节**，不能走文本解码）。
pub(crate) fn capture_bytes(shared: &SharedCapture, name: &str) -> Option<Vec<u8>> {
    shared.lock().unwrap_or_else(|e| e.into_inner()).files.get(name).cloned()
}

/// 捕获表里某个输出的文本（有损解码：`.blg`/`.log` 不保证合法 UTF-8）。
pub(crate) fn capture_text(shared: &SharedCapture, name: &str) -> String {
    let c = shared.lock().unwrap_or_else(|e| e.into_inner());
    c.files.get(name).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

/// 捕获表里 XDV 的**已完成页数**（页进度事件的产端，D3③）。
///
/// 内嵌形态没有子进程 stdout 可扫 `[N]`（那是子进程形态的页标记通道），但捕获表里的
/// `<stem>.xdv` 就是**权威页表**：`core::xdv::complete_pages` 直接在字节流上切完整页。
/// 每趟排版收尾调一次（O(XDV 字节)，与一次页哈希同量级），数值变大才发事件。
pub(crate) fn captured_pages(shared: &SharedCapture, xdv_name: &str) -> u32 {
    let bytes = capture_bytes(shared, xdv_name).unwrap_or_default();
    latteset_core::xdv::complete_pages(&bytes).len().try_into().unwrap_or(u32::MAX)
}
