//! 页哈希缓存：变化比较 + 缓存文件的路径/解析/生成（模块拆分：自 [`xdv`](../xdv.rs) 逐字外移）。
//!
//! [`changed_pages`] 比较两轮页哈希给出变化页号；其余围绕 `<stem>.<engine>.pages` 缓存文件：
//! 首行口径标记 [`PAGES_CACHE_VERSION`]、路径 [`pages_cache_path`]、解析 [`parse_pages_cache`]、
//! 生成 [`format_pages_cache`]。自包含（仅依赖 [`ENGINE_ID`] 与 std），不依赖 xdv.rs 其余部分。

use std::path::{Path, PathBuf};

use crate::types::ENGINE_ID;

/// 比较两轮的页哈希，给出**变化页号**（1-based）。
///
/// 语义（调用方依赖这三条，别改）：
/// - `prev` 为 `None` 或与 `cur` 页数不同 → 视为**全部变化**（含"首次编译"与"页数变了"）；
/// - `cur` 为空 → 表示**无法判定**（XDV 缺失/损坏）：这里返回空表，调用方应以 `pages == 0`
///   作为"未知"信号让前端全量刷新（**不要**在这里伪造页号——伪造会把"未知"和"零页变化"混淆）；
/// - 其余情况逐页比对，返回内容变了的下标 +1。
pub fn changed_pages(prev: Option<&[u64]>, cur: &[u64]) -> Vec<u32> {
    match prev {
        Some(p) if !cur.is_empty() && p.len() == cur.len() => cur
            .iter()
            .enumerate()
            .filter(|(i, h)| p.get(*i) != Some(*h))
            .map(|(i, _)| i as u32 + 1)
            .collect(),
        _ => (1..=cur.len() as u32).collect(),
    }
}

/// 页哈希缓存的**口径版本**（写进文件首行；读侧不匹配即当"无法判定"）。
///
/// 2026-09 页哈希口径改为 **V1**（`bop` 头去掉 4 B `prev`，见
/// `docs/archive/research/page-hash-prev-quant.md` 与 `docs/dev/modules.md` 已知债 #26）：老缓存里存的是 raw
/// 口径哈希，与新口径逐页都不相等。这里用**首行标记**把两者一次性区分开——老文件首行是 16 进制
/// 哈希，读侧取不到 `v1` ⇒ `None` ⇒ 只退化**一轮**（该轮多转换一次 + 视窗全量重绘，随后写回新格式
/// 即自愈），**不会**被误判成"逐页相同"。反向（回滚老二进制读新文件）同样只退化一轮。
///
/// **口径只此一处定义**（2026-09 从 `latteset-infra` 提到 core）：唯一 runner
/// `latteset-tectonic` 用它（按 ADR-0012 **不依赖 infra**）。
/// 漏写标记的代价是"永远首轮"，A 面每轮白跑 0.65–0.94 s，所以不允许两处各写一份。
pub const PAGES_CACHE_VERSION: &str = "v1";

/// 页哈希缓存文件路径：`<tmp>/<stem>.tectonic.pages`。
///
/// 引擎段取自 [`ENGINE_ID`]（ADR-0015 之后恒为 `tectonic`）。**文件名不改**：库内嵌形态的 A 闸门
/// 基线就落在这个路径上，改名会让已有用户的基线全部失效（首轮退化成全量重绘 + 一次多余转换）。
pub fn pages_cache_path(tmp_dir: &Path, stem: &str) -> PathBuf {
    tmp_dir.join(format!("{stem}.{ENGINE_ID}.pages"))
}

/// 解析页哈希缓存文本。
///
/// **首行必须是** [`PAGES_CACHE_VERSION`]；老格式（首行直接是 16 进制哈希）与任何截断/损坏都当
/// `None` = **无法判定** → 不做任何"跳过"优化（保守，只多转换一轮）。
pub fn parse_pages_cache(text: &str) -> Option<Vec<u64>> {
    let mut lines = text.lines();
    if lines.next()?.trim() != PAGES_CACHE_VERSION {
        return None;
    }
    let mut out = Vec::new();
    for line in lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        out.push(u64::from_str_radix(t, 16).ok()?);
    }
    (!out.is_empty()).then_some(out)
}

/// 生成页哈希缓存文本（首行口径标记，其后每页一行 `{h:016x}`）。
///
/// 空表 ⇒ `None`：**不写缓存**，免得把"无法判定"当成"零页"带给下一轮。
pub fn format_pages_cache(hashes: &[u64]) -> Option<String> {
    if hashes.is_empty() {
        return None;
    }
    let mut body = String::with_capacity(PAGES_CACHE_VERSION.len() + 1 + hashes.len() * 17);
    body.push_str(PAGES_CACHE_VERSION);
    body.push('\n');
    for h in hashes {
        body.push_str(&format!("{h:016x}\n"));
    }
    Some(body)
}
