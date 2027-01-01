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
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

mod paths;
pub use paths::{join_path, normalize_path, resolve_include};
mod parse;
use parse::{begin_verbatim_re, end_verbatim_re, include_re, level_of, section_re};
pub use parse::strip_tex_comment;
mod cache;
pub use cache::{load_cached, OutlineCache, OutlineInput, ScanEvent};
use cache::{fingerprint, FileScan};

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
pub(super) struct Walk {
    pub(super) flat: Vec<OutlineItem>,
    pub(super) visited: HashSet<String>,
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
pub(super) fn walk_file<'a>(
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