//! 文档大纲（源结构树）——2026-09-03 从前端 `src/stores/outline.ts` + `src/texParse.ts` 下沉
//! （docs/archive/cli-mcp-plan.md P1-4；docs/dev/modules.md §3.5「文档大纲」）。
//!
//! 目标：**与前端旧实现行为等价**（等价的判据 = 此处单测全部对拍旧实现用例），
//! 前端 `get_outline` 命令只做传参（实时缓冲 + 兜底文件列表）与结果呈现。
//!
//! 语义（均照搬旧实现，单测锁定）：
//! - 跟随根文件（root_file）的 `\include`/`\input` 图，逐文件解析
//!   `\part/\chapter/.../\subparagraph`（含 `\section*`/`[short]`），按**文档顺序**生成嵌套标题树；
//! - 缓冲优先：打开标签的实时缓冲命中则用缓冲（未落盘也反映），否则读盘；读失败跳过；
//! - 解析前先做**行级剥离**（等效 `src/texParse.ts::stripTexComment`）：剥 `\verb` 跨度
//!   + 真注释截断（`%` 前为奇数个连续反斜杠 = 转义字面 `%`，偶数 = 注释）；
//! - `\begin{verbatim}`…`\end{verbatim}` 环境内的行跳过（其中的结构命令是字面量）；
//! - 防环 visited；`\input` 相对**项目根**解析优先、回退当前文件目录；
//! - 读集安全（D8 词法版）：磁盘读取须落在项目根内（与前端 `read_file` 命令
//!   canonicalize 校验的行为差异仅剩「符号链接目标解析」，见 docs/dev/modules.md §12）。
//!
//! 增量（roadmap ⑦a，2026-09 实测后落地）：[`load_cached`] 跨调用复用**未变化文件的扫描结果**
//! （按内容指纹），并缓存打开标签的实时缓冲（支持前端只上报**变更过**的缓冲）。
//! 实测：未变化文件不再重扫；每次编译成功后的大纲刷新在"无编辑"时退化为读盘 + 指纹比对。

use crate::project::FileSystem;
use crate::types::OutlineNode;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tracing::debug;

mod paths;
pub use paths::{join_path, normalize_path, resolve_include};
mod parse;
use parse::{begin_verbatim_re, end_verbatim_re, include_re, level_of, section_re};
pub use parse::strip_tex_comment;

// ---------------------------------------------------------------- 遍历与建树

/// 扁平大纲项（内部类型；DTO 为 [`OutlineNode`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    pub level: u32,
    pub title: String,
    pub file: String,
    pub line: u32,
}

/// 大纲构建输入（语义与旧实现 `refresh()` 一致）。
pub struct OutlineContext<'a> {
    /// 项目根（后端 `ProjectState.root`）。
    pub root: &'a Path,
    /// 根文件（存在则走 include 图；None 用兜底列表/全量扫描）。
    pub root_file: Option<&'a Path>,
    /// 打开标签的实时缓冲（键 = 归一化路径；**缓冲优先**，未落盘也反映）。
    pub buffers: &'a HashMap<String, String>,
    /// 无根文件时的兜底文件列表（前端文件树已排序，保持其语义；None 则自动扫描）。
    pub fallback_files: Option<&'a [PathBuf]>,
}

#[derive(Default)]
struct Walk {
    flat: Vec<OutlineItem>,
    visited: HashSet<String>,
}

/// 构建大纲（等效前端 `refresh` + `parseFile` + `buildTree` 全链路）。
///
/// **无缓存**语义（每次全新扫描）——保留给一次性调用方与既有测试；
/// 需要跨调用复用扫描结果的调用方用 [`load_cached`]（GUI 常驻 state / headless `Session`）。
pub async fn load(ctx: &OutlineContext<'_>, fs: &dyn FileSystem) -> Vec<OutlineNode> {
    let mut cache = OutlineCache::new();
    load_cached(
        &OutlineInput {
            root: ctx.root,
            root_file: ctx.root_file,
            changed_buffers: ctx.buffers,
            open_paths: None,
            fallback_files: ctx.fallback_files,
        },
        &mut cache,
        fs,
    )
    .await
}

// ---------------------------------------------------------------- 增量（⑦a：不再每次全量重扫）

/// 内容指纹（FNV-1a 64）：只用于「同一文件的内容是否变了」的判定，**不做安全用途**。
fn fingerprint(s: &str) -> u64 {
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
struct FileScan {
    fingerprint: u64,
    events: Vec<ScanEvent>,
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
    files: HashMap<String, FileScan>,
    buffers: HashMap<String, String>,
    last_scans: usize,
    last_reused: usize,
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

/// 扫描单文件内容 → 事件序列（纯函数，无 IO；`key` 为归一化路径，`root` 为项目根）。
fn scan_content(key: &str, content: &str, root: &str) -> Vec<ScanEvent> {
    let mut events = Vec::new();
    let mut in_verbatim = false;
    for (i, line) in content.split('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = strip_tex_comment(line);
        let trimmed = trimmed.trim_start();
        if trimmed.is_empty() {
            continue; // 空行 / 行首注释
        }
        // 跳过 verbatim 环境：其中的 \section/\include 是字面量
        if begin_verbatim_re().is_match(trimmed) {
            in_verbatim = true;
            continue;
        }
        if end_verbatim_re().is_match(trimmed) {
            in_verbatim = false;
            continue;
        }
        if in_verbatim {
            continue;
        }
        if let Some(cap) = include_re().captures(trimmed) {
            let arg = cap.get(3).map(|m| m.as_str()).unwrap_or("");
            events.push(ScanEvent::Include(resolve_include(arg, key, root)));
            continue;
        }
        if let Some(cap) = section_re().captures(trimmed) {
            let name = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let title = cap.get(4).map(|m| m.as_str().trim()).unwrap_or("");
            events.push(ScanEvent::Item(OutlineItem {
                level: level_of(name),
                title: title.to_string(),
                file: key.to_string(),
                line: (i + 1) as u32,
            }));
        }
    }
    events
}

/// 递归遍历单文件（内容每次重取，**扫描**结果按指纹复用）。递归 async fn 需 boxing（E0733）。
fn walk_file<'a>(
    input: &'a OutlineInput<'a>,
    root: &'a str,
    root_prefix: &'a str,
    cache: &'a mut OutlineCache,
    walk: &'a mut Walk,
    fs: &'a dyn FileSystem,
    raw: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let key = normalize_path(raw);
        if !walk.visited.insert(key.clone()) {
            return; // 防环 / 重复包含
        }
        let content = match cache.buffers.get(&key) {
            Some(c) => c.clone(),
            None => {
                // 读集安全（D8 词法版）：仅读项目根内路径；读失败（不存在/不可读）→ 跳过
                if !key.replace('\\', "/").starts_with(root_prefix) {
                    return;
                }
                match fs.read_to_string(Path::new(&key)).await {
                    Ok(c) => c,
                    Err(_) => return,
                }
            }
        };
        let fp = fingerprint(&content);
        let events = match cache.files.get(&key) {
            Some(scan) if scan.fingerprint == fp => {
                cache.last_reused += 1;
                scan.events.clone()
            }
            _ => {
                cache.last_scans += 1;
                let events = scan_content(&key, &content, root);
                cache.files.insert(
                    key.clone(),
                    FileScan {
                        fingerprint: fp,
                        events: events.clone(),
                    },
                );
                events
            }
        };
        for ev in events {
            match ev {
                ScanEvent::Item(item) => walk.flat.push(item),
                ScanEvent::Include(cands) => {
                    for cand in cands {
                        walk_file(input, root, root_prefix, &mut *cache, &mut *walk, fs, &cand).await;
                    }
                }
            }
        }
    })
}

/// 扁平列表 → 按层级嵌套的树（等效 `buildTree`：栈式；空标题跳过；fileBase = 最后一段）。
pub fn build_tree(flat: &[OutlineItem]) -> Vec<OutlineNode> {
    struct Raw {
        node: OutlineNode,
        children: Vec<usize>,
    }
    let mut all: Vec<Option<Raw>> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for f in flat {
        if f.title.is_empty() {
            continue;
        }
        let file_base = f.file.rsplit('/').next().unwrap_or(&f.file).to_string();
        let idx = all.len();
        all.push(Some(Raw {
            node: OutlineNode {
                title: f.title.clone(),
                level: f.level,
                file: f.file.clone(),
                line: f.line,
                file_base,
                children: Vec::new(),
            },
            children: Vec::new(),
        }));
        while let Some(&top) = stack.last() {
            if all[top].as_ref().unwrap().node.level >= f.level {
                stack.pop();
            } else {
                break;
            }
        }
        match stack.last().copied() {
            Some(parent) => all[parent].as_mut().unwrap().children.push(idx),
            None => roots.push(idx),
        }
        stack.push(idx);
    }
    fn assemble(all: &mut [Option<Raw>], idx: usize) -> OutlineNode {
        let mut raw = all[idx].take().expect("大纲树节点只取一次");
        raw.node.children = raw
            .children
            .into_iter()
            .map(|c| assemble(all, c))
            .collect();
        raw.node
    }
    roots.into_iter().map(|r| assemble(&mut all, r)).collect()
}

#[cfg(test)]
mod tests;