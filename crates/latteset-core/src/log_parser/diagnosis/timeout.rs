//! 超时诊断（模块拆分：自 diagnosis.rs 逐字外移——证据结构 + 超时建议 + 超时诊断分档）。
//!
//! 由 latteset-tectonic 的编译 runner 在超时路径调用（经 log_parser 根 re-export）；
//! 证据全部来自可观察事实（超时上限/是否首编/页输出/致命错误），不做猜测。

use super::{diagnose, Diagnosis, DiagnosisKind};
use crate::log_parser::model::MessageKind;

/// 超时诊断的证据（全部来自**可观察事实**，不做猜测）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeoutEvidence {
    /// 本次生效的超时上限（秒）。
    pub timeout_secs: u32,
    /// 本次是否为**首次编译**（开始时无 `tmp/<stem>.aux`）——首编最慢（要建 aux/toc 并多趟收敛）。
    pub first_build: bool,
    /// 项目内 `.tex` 源文件数（扫描失败 = None）。
    pub tex_files: Option<usize>,
}

/// 建议的下一个超时值：阶梯 `300 → 900 → 1800`（与设置上限一致），首编直接跳到 900。
///
/// 为什么首编跳档：首编要建 `.aux`/`.toc` 并跑收敛趟，③⑦ 的实测都显示它显著慢于增量；
/// 让用户在"注定不够"的 300s 上再失败一次（真实论文档是分钟级等待）代价太高。
/// 这只是**起点不是预测**——不够时可以继续点（上限 1800s）。
pub fn suggest_timeout_secs(current: u32, first_build: bool) -> u32 {
    const LADDER: [u32; 3] = [300, 900, 1800];
    let next = LADDER
        .iter()
        .copied()
        .find(|&v| v > current)
        .unwrap_or(1800);
    if first_build {
        next.max(900)
    } else {
        next
    }
}

/// 超时诊断（roadmap ㉕）：把"编译超时了"翻译成"为什么 + 怎么办"。
///
/// `evidence` 是**证据文本**：`.log` 与**已捕获的引擎输出**（stdout/stderr）都可以，或两者合并。
/// 这一区分是实测必需的（review E4）：Tectonic 的 `.log` 收尾才落盘，超时树杀时它常常是空的，
/// 而此时页标记 `[N]` 已经在 stdout 里——只认日志就会把"在推进"误判成"没有页输出"。
///
/// **判据优先级**（从强到弱）：
/// 1. **证据里已经有致命错误** → 超时只是症状：进程报错后没退出（实测 `latexmk` 会挂在
///    文件错误上零 CPU 干等），真正要修的是那条错误，**提高超时救不了它**——此时不给
///    "一键提高超时"（`suggested_timeout_secs = None`），直接把那条错误的诊断摆出来；
/// 2. 证据里有页输出 → 在推进，只是比上限慢（[`DiagnosisKind::CompileTimeout`]）；
/// 3. 两者都无 → **不武断说"卡住"**（大文档首编可能整段时间都在加载字体/展开宏包），
///    给出两种可能并让用户先排除死循环（[`DiagnosisKind::CompileTimeoutStalled`]）。
pub fn diagnose_timeout(evidence: &str, ev: &TimeoutEvidence) -> Diagnosis {
    // 1) 证据自有致命错误优先（实测触发者：hithesis 的 `I can't write on file ...aux`）
    if let Some(fatal) = crate::log_parser::parse_log(evidence)
        .iter()
        .find(|m| m.kind == MessageKind::Error)
        .and_then(diagnose)
    {
        return Diagnosis {
            kind: fatal.kind,
            cause: format!(
                "本次编译在 {} 秒内没跑完、已被终止；但引擎输出显示它其实早已失败——真正要修的是这条：{}",
                ev.timeout_secs, fatal.cause
            ),
            hint: fatal.hint.map(|h| format!("{h}（注意：这种情况提高编译超时救不了）")),
            // 提高超时救不了已有致命错误的运行 → 不给一键按钮
            suggested_timeout_secs: None,
            // 保留原诊断的"缺失文件名"：调用方还要用它找源码版模板线索（㉗）
            missing_file: fatal.missing_file,
        };
    }

    // 2) / 3) 按推进证据判断"慢"还是"疑似卡住"
    let suggested = suggest_timeout_secs(ev.timeout_secs, ev.first_build);
    let scale = match ev.tex_files {
        Some(n) => format!("共 {n} 个 .tex 源文件"),
        None => "源文件规模未知".to_string(),
    };
    let first = if ev.first_build { "首次编译" } else { "增量编译" };

    match crate::log_parser::pages_typeset(evidence) {
        Some(pages) => Diagnosis {
            kind: DiagnosisKind::CompileTimeout,
            cause: format!(
                "编译在 {} 秒内没有跑完，但引擎输出显示已经排版到第 {pages} 页——是在推进，只是比上限慢（{first}，{scale}）",
                ev.timeout_secs
            ),
            hint: Some(format!(
                "把编译超时提高到 {suggested} 秒后重试（问题面板里的「提高到 {suggested} 秒并重试」按钮）；大文档首编常需数分钟，仍不够可继续调大（上限 1800 秒）"
            )),
            suggested_timeout_secs: Some(suggested),
            missing_file: None,
        },
        None => Diagnosis {
            kind: DiagnosisKind::CompileTimeoutStalled,
            cause: format!(
                "编译在 {} 秒内没有跑完，且引擎输出里还没出现任何页面输出（{first}，{scale}）——可能仍在做前置处理（加载字体、展开宏包），也可能真的卡住了",
                ev.timeout_secs
            ),
            hint: Some(format!(
                "先排除死循环（\\loop / \\foreach / \\whileloop）与等待终端输入（如 \\read）；若确认只是慢，把超时提高到 {suggested} 秒后重试（问题面板里的「提高到 {suggested} 秒并重试」按钮）"
            )),
            suggested_timeout_secs: Some(suggested),
            missing_file: None,
        },
    }
}
