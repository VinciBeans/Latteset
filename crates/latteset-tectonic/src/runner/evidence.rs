//! 超时证据与源码版模板提示（自 runner.rs 逐字外移）。
//!
//! 职责：超时诊断证据文本 / 输出去噪 / ANSI 清理 / 超时错误条目，与"缺 .cls"源码版模板提示。

use std::path::Path;
use std::time::Duration;

use latteset_core::log_parser::{DiagnosisKind, TimeoutEvidence, diagnose_timeout, pages_typeset, source_release_hint};
use latteset_core::types::{ErrorEntry, ErrorKind};
use tracing::debug;

// ---------------------------------------------------------------- 超时证据（D3②）

/// 超时诊断的证据文本（阶段① `timeout_evidence_text` 的口径，按内嵌形态重写）。
///
/// 证据两路：① 捕获表里的 `<stem>.log`（有内容就有用，内嵌形态日志是**边写边在内存里**的，
/// 不像子进程形态要等收尾落盘）；② 引擎状态环尾部（流式输出的最后一段，含 `Note`/`Error`）。
/// 再用 `observed_pages`（本趟已上报的最大页）兜住"状态环的尾部窗口没记到 `[N]`"的情况 ——
/// 既然引擎确实排到过这一页，就把它补成一行 `[N]` 交回同一套解析（不新造判据）。
///
/// **不得**据此猜测因果：`diagnose_timeout` 只按"证据里有没有致命错误 / 有没有页输出"分档。
pub(crate) fn timeout_evidence_text(log: &str, status_tail: &str, observed_pages: Option<u32>) -> String {
    let tail = denoise_output_tail(status_tail);
    let mut text = if log.trim().is_empty() {
        tail
    } else if tail.is_empty() {
        log.to_owned()
    } else {
        let mut text = String::with_capacity(log.len() + tail.len() + 1);
        text.push_str(log);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&tail);
        text
    };
    if let Some(observed) = observed_pages {
        let in_text = pages_typeset(&text);
        if in_text.map_or(true, |p| observed > p) {
            text.push_str(&format!("[{observed}]\n"));
        }
    }
    text
}

/// 输出尾部的轻量去噪：去 ANSI 序列与 `\r`（Tectonic 的进度行会用回车原地刷新），丢掉纯空白行。
/// **不动** `[N]` 页标记与错误文本 —— 它们正是证据本身。
fn denoise_output_tail(output: &str) -> String {
    let mut out = String::with_capacity(output.len());
    for line in output.lines() {
        let cleaned = strip_ansi(line).replace('\r', "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push_str(trimmed);
        out.push('\n');
    }
    out
}

/// 去掉 CSI/OSC 转义序列（`ESC [ … m` 之类）。只处理尾部证据用的最小集合（阶段①同一实现）。
fn strip_ansi(line: &str) -> String {
    if !line.contains('\u{1b}') {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            // CSI：ESC [ … 终止于 0x40..=0x7e
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            // OSC：ESC ] … 终止于 BEL 或 ESC \
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// 超时错误条目（D3②）：**证据化诊断**，文案点明"内嵌形态无子树可杀、已置协作式取消"。
///
/// 证据：`.log` + 状态环尾部 + 已上报页（见 [`timeout_evidence_text`]）→ `core::log_parser::diagnose_timeout`
/// 给"慢 vs 卡住 vs 早就出错"的人话原因与一键提高超时的建议。`settled` = 取消后引擎是否已在
/// 下一个 I/O 回调处停下（决定文案用"已中止"还是"仍在收尾"——不虚报）。
pub(crate) fn timeout_entry(
    timeout: Duration,
    had_aux: bool,
    tex_files: Option<usize>,
    evidence_text: &str,
    settled: bool,
) -> ErrorEntry {
    let timeout_secs = u32::try_from(timeout.as_secs()).unwrap_or(u32::MAX);
    let pages = pages_typeset(evidence_text);
    let evidence = TimeoutEvidence { timeout_secs, first_build: !had_aux, tex_files };
    let diagnosis = diagnose_timeout(evidence_text, &evidence);

    let mut facts = vec![if had_aux { "增量编译".to_string() } else { "首次编译".to_string() }];
    if let Some(n) = tex_files {
        facts.push(format!("{n} 个 .tex 源文件"));
    }
    if let Some(p) = pages {
        facts.push(format!("已排版到第 {p} 页"));
    } else {
        facts.push("日志与输出均无页输出".to_string());
    }
    let stop = if settled {
        "引擎已在下一个 I/O 回调处中止"
    } else {
        "引擎仍在收尾（下一个 I/O 回调处中止；中止延迟上界 = 一次输出写/输入打开回调的间隔）"
    };
    ErrorEntry {
        message: format!(
            "Latteset 内嵌引擎编译超过 {timeout_secs} 秒上限，已请求中止（引擎随应用进程运行、无法强制结束）：\
             {stop}。证据（引擎输出）：{}",
            facts.join("，")
        ),
        file: None,
        line: None,
        kind: ErrorKind::Timeout,
        diagnosis: Some(diagnosis),
    }
}

// ---------------------------------------------------------------- 源码版模板提示（D7）

/// 源码版模板提示（阶段① `enrich_source_release_hints` 的语义，搬进本 crate 的失败路径）。
///
/// 编译报"缺 `.cls`"时，看看项目根里是不是只有 `.ins`/`.dtx`（源码版模板的发布形态）。
/// 判据是**看得见的事实**：根目录有哪些文件；"该编哪个文件"由 core 的
/// [`latteset_core::log_parser::source_release_hint`] 决定（同名优先、单一候选次之、拿不准就不给）。
pub(crate) fn enrich_with_candidates(mut errors: Vec<ErrorEntry>, candidates: &[String]) -> Vec<ErrorEntry> {
    for entry in &mut errors {
        let Some(diag) = entry.diagnosis.as_mut() else { continue };
        if diag.kind != DiagnosisKind::MissingClass {
            continue;
        }
        let Some(missing) = diag.missing_file.clone() else { continue };
        if let Some(hint) = source_release_hint(&missing, candidates) {
            diag.hint = Some(hint);
        }
    }
    errors
}

/// 见 [`enrich_with_candidates`]：只有确实出现"缺 `.cls`"时才读项目根（其余失败路径零成本）。
pub(crate) fn enrich_source_release_hints(errors: Vec<ErrorEntry>, project_root: &Path) -> Vec<ErrorEntry> {
    let needs_lookup = errors.iter().any(|e| {
        e.diagnosis.as_ref().is_some_and(|d| {
            d.kind == DiagnosisKind::MissingClass && d.missing_file.is_some()
        })
    });
    if !needs_lookup {
        return errors;
    }
    let candidates: Vec<String> = match std::fs::read_dir(project_root) {
        Ok(entries) => entries
            .flatten()
            .filter(|e| !e.file_type().map(|t| t.is_dir()).unwrap_or(true))
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .collect(),
        Err(e) => {
            debug!(root = %project_root.display(), "读项目根失败，跳过源码版模板识别：{e}");
            return errors;
        }
    };
    enrich_with_candidates(errors, &candidates)
}
