//! 大纲增量缓存（模块拆分：自 [`outline`](../outline.rs) 逐字外移）。
//!
//! roadmap ⑦a：[`load_cached`] 跨调用复用**未变化文件的扫描结果**（按内容指纹 [`fingerprint`]），
//! 并缓存打开标签的实时缓冲（支持前端只上报**变更过**的缓冲）。`OutlineCache` 为 GUI 常驻 state /
//! headless `Session` 各持一份，**不跨项目复用**；`root` 变即整体作废。

use crate::project::FileSystem;
use crate::types::OutlineNode;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tracing::debug;

use super::paths::normalize_path;
use super::{build_tree, walk_file, OutlineItem, Walk};

// ---------------------------------------------------------------- 增量（⑦a：不再每次全量重扫）

/// 内容指纹（FNV-1a 64）：只用于「同一文件的内容是否变了」的判定，**不做安全用途**。
pub(super) fn fingerprint(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 单文件扫描事件（顺序 = 文档顺序；缓存复用的最小单位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanEvent {
    /// 本文件内的一条结构项（file/line 已填好）
    Item(OutlineItem),
    /// 一次文件引用：**已解析出的候选绝对路径**（按优先级，递归时逐个尝试）
    Include(Vec<String>),
}

/// 单文件扫描结果：内容指纹 + 事件序列。
pub(super) struct FileScan {
    pub(super) fingerprint: u64,
    pub(super) events: Vec<ScanEvent>,
}

/// 大纲增量缓存（GUI 常驻 state / headless `Session` 各持一份；**不跨项目复用**）。
///
/// 语义要点：
/// - `files`：按内容指纹复用**扫描结果**（`strip_tex_comment` + 正则逐行扫描）——内容变了才重扫；
/// - `buffers`：上次调用时打开标签的**实时内容**（未落盘的也要反映）。当前端只上报「变更过的缓冲」
///   时，未变更的打开文件仍从这里取；`open_paths` 里没有的键即淘汰（标签已关 → 回到读盘）；
/// - `root` 变了即整体作废（切项目/重开项目）。
#[derive(Default)]
pub struct OutlineCache {
    root: Option<String>,
    pub(super) files: HashMap<String, FileScan>,
    pub(super) buffers: HashMap<String, String>,
    pub(super) last_scans: usize,
    pub(super) last_reused: usize,
}

impl OutlineCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 整体作废（切项目、外部改了项目根等）。
    pub fn clear(&mut self) {
        self.root = None;
        self.files.clear();
        self.buffers.clear();
        self.last_scans = 0;
        self.last_reused = 0;
    }

    /// 已缓存的**文件扫描**条数（诊断/测试用）。
    pub fn cached_files(&self) -> usize {
        self.files.len()
    }

    /// 上一次 [`load_cached`] 真正重扫的文件数 / 命中复用的文件数。
    pub fn last_stats(&self) -> (usize, usize) {
        (self.last_scans, self.last_reused)
    }
}

/// [`load_cached`] 的输入（语义与 [`OutlineContext`] 一致，另加增量信息）。
pub struct OutlineInput<'a> {
    pub root: &'a Path,
    pub root_file: Option<&'a Path>,
    /// 本次**新增/变更**的缓冲（键可未归一化；未列出的沿用缓存里上次的内容）
    pub changed_buffers: &'a HashMap<String, String>,
    /// 当前打开的标签路径；`Some` → 缓存中不在其中的缓冲被淘汰；`None` → 不淘汰（一次性语义）
    pub open_paths: Option<&'a [String]>,
    /// 无根文件时的兜底文件列表（语义同 [`OutlineContext::fallback_files`]）
    pub fallback_files: Option<&'a [PathBuf]>,
}

/// 构建大纲（带增量缓存）：跨调用复用未变化文件的扫描结果。
///
/// 与 [`load`] 的**行为等价性**：同一份输入（磁盘 + 缓冲）下结果逐项相同——缓存只影响"是否重新扫描"，
/// 内容每次都会重新取（缓冲优先，否则读盘），故磁盘上的外部改动不会被缓存钉住。
pub async fn load_cached(
    input: &OutlineInput<'_>,
    cache: &mut OutlineCache,
    fs: &dyn FileSystem,
) -> Vec<OutlineNode> {
    let root_str = input.root.to_string_lossy().to_string();
    let root_norm = normalize_path(&root_str.replace('\\', "/"));
    if cache.root.as_deref() != Some(root_norm.as_str()) {
        cache.clear();
        cache.root = Some(root_norm);
    }
    // 缓冲缓存：先淘汰已关闭的标签，再合并本次变更
    if let Some(open) = input.open_paths {
        let open_set: HashSet<String> = open.iter().map(|p| normalize_path(p)).collect();
        cache.buffers.retain(|k, _| open_set.contains(k));
    }
    for (p, c) in input.changed_buffers {
        let key = normalize_path(p);
        if let Some(prev) = cache.buffers.get(&key) {
            if prev == c {
                continue;
            }
        }
        cache.buffers.insert(key, c.clone());
    }

    cache.last_scans = 0;
    cache.last_reused = 0;
    // 项目根按正斜杠归一，作为磁盘读集的词法前缀（D8）
    let root_prefix = format!("{}/", root_str.replace('\\', "/"));
    // 入口路径先归一（`types.rs` 的 `OutlineNode.file` 契约是"已归一化，与前端存储键一致"）：
    // 否则同一文件在 `root_file`（后端给的 Windows 反斜杠路径）与 include 候选（正斜杠）两种拼写下
    // 会成为两个不同的 key —— 既重复扫描，也让 visited 去重失效（同一文件被解析两遍 → 大纲出现重复项）。
    // 注意 `normalize_path` 本身**不转换反斜杠**（旧前端语义），故此处先换成正斜杠再归一。
    fn entry_key(p: &Path) -> String {
        normalize_path(&p.to_string_lossy().replace('\\', "/"))
    }
    let mut walk = Walk::default();
    if let Some(root_file) = input.root_file {
        let entry = entry_key(root_file);
        walk_file(input, &root_str, &root_prefix, cache, &mut walk, fs, &entry).await;
    } else if let Some(files) = input.fallback_files {
        for p in files {
            let entry = entry_key(p);
            walk_file(input, &root_str, &root_prefix, cache, &mut walk, fs, &entry).await;
        }
    } else if let Ok(files) = crate::project::collect_tex_files(fs, input.root).await {
        // CLI/MCP 复用路径：与 open_project 同源的收集规则（tmp/ 与隐藏项排除）
        for p in files {
            let entry = entry_key(&p);
            walk_file(input, &root_str, &root_prefix, cache, &mut walk, fs, &entry).await;
        }
    }
    let (scans, reused) = cache.last_stats();
    debug!(scans, reused, files = cache.cached_files(), "大纲增量扫描");
    // 只保留本轮访问过的文件：删除 / 取消引用的文件即淘汰（缓存不随时间膨胀）
    let visited = std::mem::take(&mut walk.visited);
    cache.files.retain(|k, _| visited.contains(k));
    build_tree(&walk.flat)
}
