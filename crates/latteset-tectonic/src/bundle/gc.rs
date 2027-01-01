//! 缓存 GC 子模块（T16 / ADR-0016 决策 5）。
//!
//! 自 [`super`]（`bundle.rs`）**逐字**外移：保留当前正在用的 digest + 最近 N 份、按 mtime
//! 判新旧的保守清理。公共项（`CACHE_KEEP_ENV` / `cache_keep_from_env` / `CacheGcReport` /
//! `gc_cache`）经 `bundle.rs` 根 `pub use` 再导出，`crate::bundle::<item>` 与
//! `latteset_tectonic` 的再导出路径保持不变。

use std::path::{Path, PathBuf};

// ===================== 缓存 GC（T16 / ADR-0016 决策 5） =====================
//
// 缓存目录结构（`latteset-tectonic` 产品缓存，`<cache>` = 设置的 cache_dir / 宿主 app_cache_dir）：
// - `formats/<digest>-latex-{serial}.fmt`：每份 ≈24.45 MB（V-02：文件名带 bundle digest）；
// - `data/<digest>/` + `data/<digest>.index`：网络 bundle 按需取到的文件与索引（在线 bundle 才有）；
// - `hashes/<url 编码的地址>`：网络 bundle 的"地址 → digest / 校验时间"记录。
//
// 清理口径（任务书 T16 第 5 条 / T22 B3）：**保留当前正在用的 digest + 最近 N 份**，按 mtime 判新旧。
//
// "当前 digest"**不再从"最新 format 的 mtime"推断**（换 bundle 后可能把目标 bundle 的旧缓存清掉），
// 而是由调用方经 [`current_bundle_digest`]（同一 bundle 解析器：随包/显式/在线各自的 digest）显式给出；
// **解析不出时整体不动**（不得猜）。其余保守边界：缓存里没有任何 format ⇒ 不动（避免误删首次取到的
// data/）；认不出命名规则的条目一律不动。GC 只在**应用启动、还没有编译在跑**时调用（src-tauri）。
//
// 上限可配：环境变量 `LATTESET_CACHE_KEEP`（=当前之外再保留几份历史，默认 3，夹在 1..=50）。

/// 缓存保留份数的环境变量（高级配置；默认 3）。
pub const CACHE_KEEP_ENV: &str = "LATTESET_CACHE_KEEP";

/// 读保留份数：默认 3，非法值回落默认，夹在 `1..=50`。
pub fn cache_keep_from_env() -> usize {
    std::env::var(CACHE_KEEP_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(3)
        .clamp(1, 50)
}

/// 一次 GC 的结果（可断言/可日志；`freed_bytes` 为删除文件的字节数合计）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CacheGcReport {
    /// 判定为"当前 + 最近 N"而保留的 digest（按新旧降序）。
    pub kept_digests: Vec<String>,
    pub kept_formats: usize,
    pub deleted_formats: usize,
    pub deleted_data: usize,
    pub deleted_hashes: usize,
    pub freed_bytes: u64,
}

/// 64 位小写/大写 hex digest（bundle digest 的形态；文件名里出现的前缀）。
fn parse_digest_prefix(name: &str) -> Option<String> {
    let first = name.split(['-', '.']).next()?;
    (first.len() == 64 && first.chars().all(|c| c.is_ascii_hexdigit())).then(|| first.to_ascii_lowercase())
}

fn collect_entries(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.filter_map(|e| e.ok()).filter_map(|e| {
        let path = e.path();
        let meta = e.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        Some((path, meta.modified().unwrap_or(std::time::UNIX_EPOCH)))
    })
    .collect()
}

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    std::fs::read_dir(path)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| dir_size(&e.path())).sum())
        .unwrap_or(0)
}

fn remove_entry(path: &Path, freed: &mut u64) -> bool {
    let size = dir_size(path);
    let ok = if path.is_dir() {
        std::fs::remove_dir_all(path).is_ok()
    } else {
        std::fs::remove_file(path).is_ok()
    };
    if ok {
        *freed += size;
    }
    ok
}

/// 按"**当前 digest** + 最近 N"清理缓存。纯文件系统操作，返回可断言的报告。
///
/// - `current`：当前实际使用的 bundle digest（由 [`crate::bundle::current_bundle_digest`] 给出）。
///   **`None` ⇒ 整体不动**（解析不出目标 bundle 时不得猜、不得删）。
/// - `keep_recent`：**当前之外**再保留几份最近的历史（0 = 只留当前）。
/// - 没有任何 format 时整体不动（见上面的口径说明）。
pub fn gc_cache(cache_dir: &Path, keep_recent: usize, current: Option<&str>) -> CacheGcReport {
    let mut report = CacheGcReport::default();
    // 解析不出当前 bundle ⇒ 保守不动（T22 B3：不知道目标 digest 就不删任何东西）。
    let Some(current) = current.map(str::to_ascii_lowercase) else {
        return report;
    };
    let formats_dir = cache_dir.join("formats");
    let format_entries = collect_entries(&formats_dir);

    // 1) 按 digest 聚合并按"该 digest 最新一次使用时间"降序
    let mut by_digest: std::collections::BTreeMap<String, (std::time::SystemTime, Vec<PathBuf>)> =
        std::collections::BTreeMap::new();
    for (path, mtime) in &format_entries {
        let Some(digest) = path.file_name().and_then(|n| n.to_str()).and_then(parse_digest_prefix) else {
            continue; // 认不出的文件（不属于本口径）不动
        };
        let e = by_digest.entry(digest).or_insert((*mtime, Vec::new()));
        if *mtime > e.0 {
            e.0 = *mtime;
        }
        e.1.push(path.clone());
    }
    if by_digest.is_empty() {
        // 没编过：不动，避免误删首次联网取到的 data/
        return report;
    }
    let mut groups: Vec<(String, std::time::SystemTime, Vec<PathBuf>)> = by_digest
        .into_iter()
        .map(|(d, (t, files))| (d, t, files))
        .collect();
    groups.sort_by(|a, b| b.1.cmp(&a.1));
    // 2) 保留顺序 = **当前 digest 优先**，余下的按"最近使用"取 `keep_recent` 份。
    //    ⚠ current 可能没有 format（换 bundle 后只下载了 data/），但仍必须保护它的 data/hashes。
    report.kept_digests.push(current.clone());
    for (digest, _t, _files) in &groups {
        if digest != &current && report.kept_digests.len() < 1 + keep_recent {
            report.kept_digests.push(digest.clone());
        }
    }
    let kept: std::collections::HashSet<String> = report.kept_digests.iter().cloned().collect();

    // 2) formats：删掉非保留 digest 的 .fmt
    for (digest, _t, files) in &groups {
        if kept.contains(digest) {
            report.kept_formats += files.len();
            continue;
        }
        for f in files {
            if remove_entry(f, &mut report.freed_bytes) {
                report.deleted_formats += 1;
            }
        }
    }

    // 3) data/：<digest>/ 目录与 <digest>.index 成对，按同一 digest 判定；认不出的条目（.prefetch/.lock 等）不动
    let data_dir = cache_dir.join("data");
    if let Ok(rd) = std::fs::read_dir(&data_dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(digest) = parse_digest_prefix(&name) else {
                continue;
            };
            if kept.contains(&digest) {
                continue;
            }
            if remove_entry(&e.path(), &mut report.freed_bytes) {
                report.deleted_data += 1;
            }
        }
    }

    // 4) hashes/：文件内容是"地址 → digest 记录"，第一行/前 64 字符就是 digest；只删指向非保留 digest 的
    let hashes_dir = cache_dir.join("hashes");
    if let Ok(rd) = std::fs::read_dir(&hashes_dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let path = e.path();
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Some(first) = text.split_whitespace().next() else {
                continue;
            };
            let Some(digest) = parse_digest_prefix(first) else {
                continue;
            };
            if kept.contains(&digest) {
                continue;
            }
            if remove_entry(&path, &mut report.freed_bytes) {
                report.deleted_hashes += 1;
            }
        }
    }

    report
}
