//! PDF 产物身份判定（自 runner.rs 逐字外移）。
//!
//! 职责：PDF `(len, mtime_ns)` 身份的记录 / 解析 / 比对与 Full 复用判据。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// PDF 产物身份（大小 + mtime 纳秒）：证明"磁盘上的 `<stem>.pdf` 仍是我们上次写出的那一份"。
///
/// 为什么需要它（D-L4b）：A 闸门原来只对 Quick 生效，Full 一定重跑转换（"完整刷新一遍"）。
/// 产品已批准 Full 在**页哈希全同**时也跳过转换；但"页哈希相同"只证明排版结果没变，**不证明**
/// 项目根那个 PDF 还是我们产出的 —— 用户可能手改/替换过它。所以再加一道磁盘身份判据：
/// 上次转换成功后把 PDF 的 `(len, mtime)` 记进 `tmp/<stem>.tectonic.pdfid`；下次只有当磁盘
/// PDF 的身份与记录一致（未被手改/替换/删除）才复用。缺记录（老项目/清过 tmp）⇒ 保守转换一次。
///
/// **已知限制（T22 B4，已接受）**：判据是 `(len, mtime_ns)`，不哈希 PDF 内容。若有人手工改 PDF
/// 且**同时**伪造出完全相同长度与 mtime（常规编辑/复制/另存都会改 mtime），则检测不到、会错误复用。
/// 这是需要刻意伪造的低风险场景；不引入整份 PDF 哈希是为了不给每次 Full 复用加一次 O(PDF) 读 + 哈希。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PdfIdentity {
    len: u64,
    mtime_ns: u128,
}

/// 取磁盘文件的产物身份；文件不存在/不是文件/时间戳不可读 ⇒ `None`（= 不能证明可复用）。
pub(crate) fn pdf_identity(path: &Path) -> Option<PdfIdentity> {
    let md = std::fs::metadata(path).ok()?;
    if !md.is_file() {
        return None;
    }
    let mtime_ns = md.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos();
    Some(PdfIdentity { len: md.len(), mtime_ns })
}

/// PDF 身份记录的落点：`<tmp>/<stem>.tectonic.pdfid`（与页哈希缓存同目录；不进 `tmp/` 以外的任何地方）。
pub(crate) fn pdf_identity_cache_path(tmp_dir: &Path, stem: &str) -> PathBuf {
    tmp_dir.join(format!("{stem}.{}.pdfid", latteset_core::types::ENGINE_ID))
}

/// 身份记录的口径版本（与页哈希缓存一样带首行标记；不认识就当"没有记录"⇒ 保守转换）。
const PDF_IDENTITY_VERSION: &str = "v1";

pub(crate) fn format_pdf_identity(id: &PdfIdentity) -> String {
    format!("{PDF_IDENTITY_VERSION}\n{}\t{}\n", id.len, id.mtime_ns)
}

pub(crate) fn parse_pdf_identity(text: &str) -> Option<PdfIdentity> {
    let mut lines = text.lines();
    if lines.next()?.trim() != PDF_IDENTITY_VERSION {
        return None;
    }
    let line = lines.find(|l| !l.trim().is_empty())?;
    let (len, mtime) = line.trim().split_once('\t')?;
    Some(PdfIdentity { len: len.parse().ok()?, mtime_ns: mtime.parse().ok()? })
}

/// A 闸门的第三条件：磁盘 PDF 与上次记录的产物身份一致（未被手工改/替换/删除）。
pub(crate) fn pdf_unchanged_since_we_wrote_it(pdf: &Path, identity_cache: &Path) -> bool {
    let cached = std::fs::read_to_string(identity_cache)
        .ok()
        .and_then(|t| parse_pdf_identity(&t));
    cached.zip(pdf_identity(pdf)).is_some_and(|(recorded, on_disk)| recorded == on_disk)
}

/// 功能点 **A** 的判据（D-L4b：Quick/Full 共用）：页逐页相同 **且** 磁盘 PDF 仍是上次产出的那一份。
///
/// 反例全部挡住：`prev` 为 `None`（首轮/口径不符）或页数/页序不同（`prev == Some(hashes)`）、
/// 空表（"无法判定"，不是"零页"）、PDF 被手工改/替换/删除（身份不一致）。
pub(crate) fn should_reuse_pdf(hashes: &[u64], prev: Option<&[u64]>, pdf_identity_ok: bool) -> bool {
    !hashes.is_empty() && prev == Some(hashes) && pdf_identity_ok
}

/// `LATTESET_A_FULL=0|false|off|no` 可关掉"Full 也复用"（A/B 复核用；默认开 = 产品已批准行为）。
pub(crate) fn full_reuse_enabled() -> bool {
    match std::env::var("LATTESET_A_FULL") {
        Ok(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"),
        Err(_) => true,
    }
}
