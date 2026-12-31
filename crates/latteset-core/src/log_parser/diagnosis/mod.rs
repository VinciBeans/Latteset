//! 错误诊断（roadmap ④）：把 `.log` 里的原始报错翻译成「原因 + 怎么改」。
//!
//! 设计要点：
//! - **纯函数**：输入 [`LogMessage`]（`.log` 已聚合的消息），输出 [`Diagnosis`]；无 IO、无状态，全量可单测。
//! - **只在有把握时给建议**：匹配不到就返回 `None`，由前端降级为「原文 + 行号」——宁可不说，也不要瞎说。
//! - **规则全部由真实报错驱动**：语料见 [`crate::log_parser::real_error_corpus`]（20 例，来自 ⑲ 模板编译
//!   矩阵的真实失败 + 故意写错的最小文档），期望值在 `diagnosis_tests.rs` 手写，避免自证循环。
//!
//! 为什么值得做：调研里"错误信息不可读"是全行业最高频痛点（`errors` 标签 5,516 题、
//! TeXstudio 只显示 `Process exited with error(s)`）。而 ⑲ 调研又证明**引擎自动推断没有必要**
//! ——正确的替代是：**不猜，但猜错时明确告诉用户怎么改**。引擎统一为 Tectonic（ADR-0015）之后，
//! 这一类诊断只剩"这份文档的构建需要外部工具"（[`DiagnosisKind::UnsupportedTool`]）：
//! 内嵌引擎**不运行外部工具** ⇒ biber 不会被调用、不产 `.bbl`；makeindex/glossaries 也不会被自动运行。

use super::model::{LogMessage, MessageKind};
use serde::{Deserialize, Serialize};
use specta::Type;

mod rules;
use rules::{
    aux_write_failed_diagnosis, double_script_diagnosis, emergency_stop_diagnosis,
    extra_brace_diagnosis, fallback_diagnosis, fontset_diagnosis,
    missing_begin_document_diagnosis, missing_file_diagnosis, missing_font_diagnosis,
    missing_math_mode_diagnosis, non_utf8_diagnosis, option_clash_diagnosis,
    misplaced_alignment_diagnosis, unclosed_group_diagnosis,
    undefined_control_sequence_diagnosis, unsupported_tool_diagnosis,
};

/// 诊断类别（前端据此选图标/分组；测试据此断言）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosisKind {
    /// 缺宏包（`.sty`）。
    MissingPackage,
    /// 缺文档类（`.cls`）。
    MissingClass,
    /// 缺其他文件（图片、`\input` 的子文件等，无 `.sty`/`.cls` 扩展名）。
    MissingFile,
    /// 系统缺字体（fontspec）。
    MissingFont,
    /// ctex 字体集不存在（`fontset=` 取值错）。
    MissingFontset,
    /// **构建需要外部工具**：biber / makeindex / glossaries（ADR-0015 第 4 条）。
    ///
    /// 三者的实际形态不同（阶段② T9 真机实测）：**biber 是外部程序，而内嵌引擎不运行外部工具**
    /// （不会调用 biber、不生成 `.bbl`）⇒ 引用/参考文献很可能未解析；makeindex/glossaries 同样
    /// **不会被自动运行**。检出即如实说明并给出可行动出路，**不静默降级、不自动切回别的工作流**。
    UnsupportedTool,
    /// 未定义控制序列。
    UndefinedControlSequence,
    /// 组未闭合（`File ended while scanning use of ...`）。
    UnclosedGroup,
    /// 数学模式外的 `_`/`^`。
    MissingMathMode,
    /// 多余的 `}`。
    ExtraBrace,
    /// 缺少 `\begin{document}`。
    MissingBeginDocument,
    /// 重复上下标。
    DoubleScript,
    /// 表格/对齐环境之外的 `&`。
    MisplacedAlignment,
    /// `Emergency stop`（多为连锁反应）。
    EmergencyStop,
    /// 宏包选项冲突。
    OptionClash,
    /// 源文件含非法 UTF-8（常见于 GBK 旧文件）。
    NonUtf8Source,
    /// **编译超时但在推进**（日志里有页输出）：文档比上限大，不是卡住（roadmap ㉕）。
    CompileTimeout,
    /// **编译超时且无推进证据**（日志里没有任何页输出）：可能仍在做前置处理，也可能真卡住（roadmap ㉕）。
    CompileTimeoutStalled,
    /// **写不出中间文件**：`\include{子目录/文件}` 需要 `tmp/子目录/` 存在，而它不存在（roadmap ㉖ 的首个实测证据）。
    AuxWriteFailed,
    /// 其他宏包报错（兜底，至少点出宏包名）。
    PackageError,
    /// 其他 LaTeX 报错（兜底）。
    LatexError,
}

/// 一条诊断：原因 + 可操作建议。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Diagnosis {
    pub kind: DiagnosisKind,
    /// 人话原因（一句话）。
    pub cause: String,
    /// 怎么改（可操作步骤）。无法给出时为空。
    pub hint: Option<String>,
    /// **一键操作的机器可读参数**（roadmap ㉕）：目前只有超时诊断会给——
    /// "把 `compile.timeout_secs` 提到这个值再重试一次"。前端据此渲染按钮，
    /// 避免把"该调到多少"这条规则在前后端各写一遍。
    pub suggested_timeout_secs: Option<u32>,
    /// **缺失的文件名**（roadmap ㉗）：仅"缺文件/缺宏包/缺文档类"三类会给（如 `thuthesis.cls`）。
    /// 调用方据此去项目里找线索（例如同名的 `.ins`/`.dtx` → 源码版模板需先编译生成 `.cls`）。
    pub missing_file: Option<String>,
}

fn d(kind: DiagnosisKind, cause: impl Into<String>, hint: impl Into<String>) -> Diagnosis {
    Diagnosis {
        kind,
        cause: cause.into(),
        hint: Some(hint.into()),
        suggested_timeout_secs: None,
        missing_file: None,
    }
}

/// 带"缺失文件名"的诊断（缺宏包/缺文档类/缺文件三类用，roadmap ㉗）。
fn d_missing(
    kind: DiagnosisKind,
    cause: impl Into<String>,
    hint: impl Into<String>,
    missing_file: impl Into<String>,
) -> Diagnosis {
    Diagnosis {
        kind,
        cause: cause.into(),
        hint: Some(hint.into()),
        suggested_timeout_secs: None,
        missing_file: Some(missing_file.into()),
    }
}

/// 源码版模板提示（roadmap ㉗）：项目里确实有 `.ins`/`.dtx` 时，把"可能需先编 .ins"换成**具体命令**。
///
/// 为什么值得单独判：⑲ 实测三个真实模板（thuthesis / BUCTthesis / hithesis）的 GitHub **源码版**
/// 只带 `.ins`/`.dtx`，直接编译必然报 `File 'X.cls' not found`。泛泛的"可能需先编译 .ins"用户
/// 看不懂下一步做什么；点名文件 + 给出命令才是可执行的。
///
/// 优先级（实测教训：两者同名时会按目录序选中 `.dtx`，而 `.dtx` 是**文档源码**、不是安装脚本，
/// 直接 `xelatex X.dtx` 只会排版出文档而不是生成 `.cls`）：
/// 1. 同名 `.ins` → 给具体命令；
/// 2. 项目里唯一的 `.ins` → 给具体命令；
/// 3. 只有同名 `.dtx`（没有 `.ins`）→ 说明是源码版并指向模板 README（不瞎给命令）；
/// 4. 其余 → `None`（保留原来的泛化建议）。
pub fn source_release_hint(missing_file: &str, candidates: &[String]) -> Option<String> {
    let stem = std::path::Path::new(missing_file)
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())?;
    let lower = |n: &String| n.to_lowercase();
    let same_stem = |n: &String, ext: &str| lower(n).starts_with(&stem) && lower(n).ends_with(ext);
    let ins_files: Vec<&String> = candidates.iter().filter(|n| lower(n).ends_with(".ins")).collect();

    let picked = candidates
        .iter()
        .find(|n| same_stem(n, ".ins"))
        .or_else(|| if ins_files.len() == 1 { ins_files.first().copied() } else { None });
    if let Some(picked) = picked {
        return Some(format!(
            "项目里有源码版模板文件 {picked}：需要先在本机装有 TeX 发行版的命令行里，在项目目录执行 xelatex {picked} 生成缺失的 {missing_file}，再重新编译（这类模板只发布 .ins/.dtx，不直接带 .cls）"
        ));
    }

    // 只有 .dtx：它是文档源码，不能直接生成 .cls——给出方向但不编造命令
    if let Some(dtx) = candidates.iter().find(|n| same_stem(n, ".dtx")) {
        return Some(format!(
            "项目里有模板源码 {dtx}（没有 .cls）：需要先跑模板自带的安装脚本生成 {missing_file}（通常命令是 xelatex {stem}.ins，但项目里没找到 .ins）——请按模板 README 的安装说明操作"
        ));
    }
    None
}

fn d_no_hint(kind: DiagnosisKind, cause: impl Into<String>) -> Diagnosis {
    Diagnosis {
        kind,
        cause: cause.into(),
        hint: None,
        suggested_timeout_secs: None,
        missing_file: None,
    }
}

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
    if let Some(fatal) = super::parse_log(evidence)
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

    match super::pages_typeset(evidence) {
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

/// 从 `` `name' `` / `` `name `` 形态里取名字（TeX 报错的引号形式不统一）。
fn capture_quoted(text: &str) -> Option<String> {
    let re = regex::Regex::new(r"`([^'`\s]+)'?").expect("quoted regex");
    re.captures(text).map(|c| c[1].to_string())
}

/// 从 `"name"` 形态里取名字（fontspec 的字体名用双引号，不是反引号）。
fn capture_double_quoted(text: &str) -> Option<String> {
    let re = regex::Regex::new(r#""([^"]+)""#).expect("double quoted regex");
    re.captures(text).map(|c| c[1].to_string())
}

/// `Option clash for package X` 里的 X（该句式**不带引号**，用 `capture_quoted` 取不到）。
fn capture_option_clash_package(text: &str) -> Option<String> {
    let re = regex::Regex::new(r"Option clash for package\s+([A-Za-z0-9@_-]+)").expect("clash regex");
    re.captures(text).map(|c| c[1].to_string())
}

/// 取文件名（去掉 `../foo/bar.sty` 这类路径前缀，用于拼补包建议）。
fn base_name(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// 取 `l.<n> \cmd` 里的命令名（去掉可能的参数残留）。
fn capture_command_after_line_marker(message: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?m)^l\.\d+\s+\\([A-Za-z@]+)").expect("cmd regex");
    re.captures(message).map(|c| format!("\\{}", &c[1]))
}

/// 取 `Package X Error` / `Class X Error` 里的名字。
fn capture_package_name(message: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?:Package|Class)\s+([A-Za-z0-9@_-]+)\s+Error").expect("pkg regex");
    re.captures(message).map(|c| c[1].to_string())
}

/// 识别"这份文档的构建需要外部工具"的三类标记（返回工具名）。
///
/// 标记取自这些工具/宏包的**真实输出原文**，且刻意收窄以免抢走普通报错：
/// - **biber**：biblatex 的 `Please (re)run Biber on the file:`；或 `biber` 与
///   `bibliograph*` / `backend` 同时出现（只有 `biblatex` 单词不算——那可能只是普通的 biblatex
///   语法错误）；
/// - **makeindex**：`makeindex` 字面量；
/// - **glossaries**：`makeglossaries` 字面量（不匹配裸 `glossaries`，否则会抢走该宏包自身的错误）。
fn unsupported_tool(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("run biber")
        || (lower.contains("biber") && (lower.contains("bibliograph") || lower.contains("backend")))
    {
        return Some("biber");
    }
    if lower.contains("makeindex") {
        return Some("makeindex");
    }
    if lower.contains("makeglossaries") {
        return Some("glossaries");
    }
    None
}

/// 折叠空白用于短语匹配：**先剥掉续行的 `(包名)` 前缀**，再合并空白。
///
/// 为什么必须先剥前缀：TeX 的宏包报错续行形如
/// ```text
/// ! Package fontspec Error:
/// (fontspec)                The font "X" cannot be
/// (fontspec)                found; ...
/// ```
/// 前缀 `(fontspec)` 正好卡在 `cannot be` 与 `found;` 之间——不剥就永远匹配不到
/// "cannot be found"（这是 ⑲ 实测样本 `missing-font-source-han` 暴露的问题）。
fn normalize_for_match(text: &str) -> String {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^\s*\([A-Za-z0-9@_.-]+\)\s*").expect("prefix regex")
    });
    let stripped: Vec<String> = text.lines().map(|l| RE.replace(l, "").into_owned()).collect();
    stripped
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// 诊断一条日志消息；无法判断时返回 `None`（前端降级为原文 + 行号）。
pub fn diagnose(m: &LogMessage) -> Option<Diagnosis> {
    // TeX 的报错常**跨行折断**且带续行前缀，逐字匹配会漏——所有"短语匹配"跑在规范化副本上；
    // 而"取 `l.N \cmd`"必须用原文（依赖行首锚点）。
    let normalized = normalize_for_match(&m.message);
    let text = normalized.as_str();

    // 顺序即优先级，不要重排（14「写不出文件」必须排在 15 Emergency stop 之前）。
    non_utf8_diagnosis(text)
        .or_else(|| unsupported_tool_diagnosis(text))
        .or_else(|| fontset_diagnosis(text))
        .or_else(|| missing_font_diagnosis(text))
        .or_else(|| missing_file_diagnosis(text))
        .or_else(|| option_clash_diagnosis(text))
        .or_else(|| undefined_control_sequence_diagnosis(text, &m.message))
        .or_else(|| unclosed_group_diagnosis(text, &m.message))
        .or_else(|| missing_math_mode_diagnosis(text))
        .or_else(|| extra_brace_diagnosis(text))
        .or_else(|| missing_begin_document_diagnosis(text))
        .or_else(|| double_script_diagnosis(text))
        .or_else(|| misplaced_alignment_diagnosis(text))
        .or_else(|| aux_write_failed_diagnosis(text))
        .or_else(|| emergency_stop_diagnosis(text))
        .or_else(|| fallback_diagnosis(text, m))
}