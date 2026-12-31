//! 错误诊断规则（模块拆分：自 diagnosis.rs 逐字外移——16 条「日志文本 → 诊断」规则）。
//!
//! [`super::diagnose`] 按固定优先级依次调用（顺序即优先级，注释里不可重排）；
//! 规则是私有的文本匹配函数，只用父模块的构造器（d/d_missing/d_no_hint）与
//! 文本提取助手（capture_* 等），故均为 `pub(super)`。

use crate::log_parser::model::{LogMessage, MessageKind};
use super::{
    base_name, capture_command_after_line_marker, capture_double_quoted,
    capture_option_clash_package, capture_package_name, capture_quoted, d, d_missing,
    d_no_hint, unsupported_tool, Diagnosis, DiagnosisKind,
};

/// 规则 1：源文件编码（先判：它的报错文本里也含 "Unicode"/"byte"，避免被后面的规则抢走）。
pub(super) fn non_utf8_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("Invalid UTF-8 byte") {
        return None;
    }
    Some(d(
        DiagnosisKind::NonUtf8Source,
        "源文件含非法 UTF-8 字节——常见于 GBK 编码的旧文件",
        "把该 .tex 另存为 UTF-8（Latteset 只支持 UTF-8 源码；GBK 旧文件请先转码）",
    ))
}

/// 规则 2：需要外部工具的文档（ADR-0015 第 4 条）：biber / makeindex / glossaries。
///
/// 事实口径（阶段② T9 真机实测）：引擎已统一为**内嵌 Tectonic**，它**不运行外部工具**
/// （没有上游子进程驱动的 `external_tool_pass`）⇒ biber 在 PATH 上也不会被调用、不产 `.bbl`，
/// 引用/参考文献很可能未解析；makeindex / glossaries 同样只是跳过那一步。
/// 检出即给可行动出路，不静默降级、也不建议"切回别的工具链再试一遍"当作无事发生。
pub(super) fn unsupported_tool_diagnosis(text: &str) -> Option<Diagnosis> {
    let tool = unsupported_tool(text)?;
    let cause = if tool == "biber" {
        "该文档的参考文献需要外部 biber：Latteset 内嵌引擎不运行外部工具（不会调用 biber、不会生成 .bbl）\
         ⇒ 引用/参考文献很可能是未解析的"
            .to_string()
    } else {
        format!(
            "该文档的构建步骤需要外部工具 {tool}：Latteset 内嵌引擎不会自动运行它，只跳过那一步"
        )
    };
    Some(d(
        DiagnosisKind::UnsupportedTool,
        cause,
        "两条可行动出路：① 参考文献改用内建 bibtex——biblatex 写 \\usepackage[backend=bibtex]{biblatex}，\
         或改用传统的 \\bibliography{...} + \\bibliographystyle{...}（引擎会跑内建 bibtex，正常生成 .bbl）；\
         ② 索引/术语表暂时去掉 \\makeindex / \\printindex 或 \\makeglossaries / \\printglossaries——\
         这两类 Latteset 内嵌引擎不会自动跑，静默跳过只会得到缺索引/术语表的 PDF，需要时先在命令行跑一次 \
         makeindex / makeglossaries 再编译。留在 biber 上：先在本机命令行用 biber 生成 .bbl 再编译\
         （引擎会读项目里的 .bbl；本机 biber 的版本要与文档用的 biblatex 匹配），或改用支持外部工具的\
         其它构建流程",
    ))
}

/// 规则 3：ctex 字体集取值错（学位论文模板常见：fontset=windowsnew 之类）。
pub(super) fn fontset_diagnosis(text: &str) -> Option<Diagnosis> {
    if !(text.contains("fontset") && text.contains("could not be found")) {
        return None;
    }
    let name = capture_quoted(text).unwrap_or_else(|| "（未知）".into());
    Some(d(
        DiagnosisKind::MissingFontset,
        format!("ctex 字体集 {name} 不存在"),
        "改用可用取值：fontset=windows（Windows 自带中易字体）或 fontset=fandol（TeX Live 自带，无需系统字体）",
    ))
}

/// 规则 4：系统缺字体（fontspec）——字体名是**双引号**，不是反引号。
pub(super) fn missing_font_diagnosis(text: &str) -> Option<Diagnosis> {
    if !(text.contains("cannot be found") || text.contains("cannot be loaded")) {
        return None;
    }
    let name = capture_double_quoted(text).unwrap_or_else(|| "（未知）".into());
    Some(d(
        DiagnosisKind::MissingFont,
        format!("系统里找不到字体 \"{name}\""),
        "安装该字体，或改用随包字体（中文用 ctex 的 fontset=fandol，无需系统字体；也可换成 SimSun 等已装字体）；\
         若该字体文件来自宏包集，可在「设置 → 引擎 → 宏包集来源」切到「在线完整宏包集」后重编",
    ))
}

/// 规则 5：缺文件：`.sty` / `.cls` / 其他。
pub(super) fn missing_file_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("not found") {
        return None;
    }
    let n = capture_quoted(text)?;
    let lower = n.to_ascii_lowercase();
    if lower.ends_with(".sty") {
        let pkg = base_name(&n).trim_end_matches(".sty").to_string();
        return Some(d_missing(
            DiagnosisKind::MissingPackage,
            format!("缺少宏包文件 {n}"),
            format!(
                "Latteset 随包的是内置精简宏包集（覆盖常用文档，不是完整 TeX Live）⇒ 在「设置 → 引擎 → \
                 宏包集来源」切到「在线完整宏包集」（需联网）后重新编译，或把 {pkg} 补进本地目录 \
                 宏包集；若模板自带该文件（{n}），确认「打开项目」选的是模板根目录"
            ),
            n,
        ));
    }
    if lower.ends_with(".cls") {
        return Some(d_missing(
            DiagnosisKind::MissingClass,
            format!("缺少文档类文件 {n}"),
            format!(
                "Latteset 随包的是内置精简宏包集（不是完整 TeX Live）⇒ 在「设置 → 引擎 → 宏包集来源」\
                 切到「在线完整宏包集」（需联网）后重新编译，或把 {n} 补进本地目录宏包集；\
                 学位论文模板常自带 .cls（确认项目根目录是否正确），GitHub 源码版可能需先编译 \
                 .ins 生成 .cls"
            ),
            n,
        ));
    }
    Some(d_missing(
        DiagnosisKind::MissingFile,
        format!("找不到文件 {n}"),
        "确认该文件确实在项目内，且路径/大小写与 \\input、\\includegraphics 里写的一致；\
         若它来自宏包集（如模板 logo），在「设置 → 引擎 → 宏包集来源」切到「在线完整宏包集」后重编",
        n,
    ))
}

/// 规则 6：宏包选项冲突（句式不带引号）。
pub(super) fn option_clash_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("Option clash for package") {
        return None;
    }
    let name = capture_option_clash_package(text).unwrap_or_else(|| "（未知）".into());
    Some(d(
        DiagnosisKind::OptionClash,
        format!("宏包 {name} 被以不同选项加载了两次"),
        "统一两处的选项，或在文档最前面用 \\PassOptionsToPackage{选项}{宏包名} 提前声明",
    ))
}

/// 规则 7：未定义控制序列。
pub(super) fn undefined_control_sequence_diagnosis(text: &str, message: &str) -> Option<Diagnosis> {
    if !text.contains("Undefined control sequence") {
        return None;
    }
    let cmd = capture_command_after_line_marker(message);
    Some(match cmd {
        Some(c) => d(
            DiagnosisKind::UndefinedControlSequence,
            format!("命令 {c} 未定义"),
            "多为拼写错误；若拼写无误，通常是缺少提供该命令的宏包（\\usepackage{...}）",
        ),
        None => d(
            DiagnosisKind::UndefinedControlSequence,
            "存在未定义的控制序列",
            "多为拼写错误；若拼写无误，通常是缺少提供该命令的宏包",
        ),
    })
}

/// 规则 8：组未闭合。
pub(super) fn unclosed_group_diagnosis(text: &str, message: &str) -> Option<Diagnosis> {
    if !text.contains("File ended while scanning use of") {
        return None;
    }
    let cmd = capture_command_after_line_marker(message)
        .or_else(|| {
            let re = regex::Regex::new(r"scanning use of \\?([A-Za-z@]+)").ok()?;
            re.captures(text).map(|c| format!("\\{}", &c[1]))
        })
        .unwrap_or_else(|| "（某命令）".into());
    Some(d(
        DiagnosisKind::UnclosedGroup,
        format!("{cmd} 的参数没有闭合（缺少右花括号 }}）"),
        "检查该命令的 { } 是否配对；宏定义或环境体里漏掉 } 也会报这条",
    ))
}

/// 规则 9：数学模式。
pub(super) fn missing_math_mode_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("Missing $ inserted") {
        return None;
    }
    Some(d(
        DiagnosisKind::MissingMathMode,
        "在数学模式之外用了上下标（_ 或 ^）等数学符号",
        "把该片段放进 $...$ 或 \\(...\\)；表格/正文里的下标尤其容易漏",
    ))
}

/// 规则 10：多余右花括号。
pub(super) fn extra_brace_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("Too many }'s") {
        return None;
    }
    Some(d(
        DiagnosisKind::ExtraBrace,
        "多了一个右花括号 }",
        "检查该行附近的 { } 配对（常见于宏定义结尾多打一个 }）",
    ))
}

/// 规则 11：缺 `\begin{document}`。
pub(super) fn missing_begin_document_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("Missing \\begin{document}") {
        return None;
    }
    Some(d(
        DiagnosisKind::MissingBeginDocument,
        "缺少 \\begin{document}",
        "正文内容必须写在 \\begin{document} 与 \\end{document} 之间；也可能是把 \\documentclass 写漏了",
    ))
}

/// 规则 12：重复上下标。
pub(super) fn double_script_diagnosis(text: &str) -> Option<Diagnosis> {
    if !(text.contains("Double subscript") || text.contains("Double superscript")) {
        return None;
    }
    Some(d(
        DiagnosisKind::DoubleScript,
        "同一个位置重复使用了上下标",
        "用花括号分组，例如 x_{a_b} 或 x^{2}_{i}",
    ))
}

/// 规则 13：表格外的 `&`。
pub(super) fn misplaced_alignment_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("Misplaced alignment tab character") {
        return None;
    }
    Some(d(
        DiagnosisKind::MisplacedAlignment,
        "在表格/对齐环境之外出现了 &",
        "& 只能用在 tabular、array、align 等环境里；正文里的 & 要写成 \\&",
    ))
}

/// 规则 14：写不出中间文件（roadmap ㉖ 的首个实测证据：2026-09 冷跑 hithesis 复现）。
///
/// **必须排在 Emergency stop 之前**：这段日志里两条常常落在同一条聚合消息里，而
/// "写不出文件"才是根因、也才有可操作修法；Emergency stop 只是它的收尾。
pub(super) fn aux_write_failed_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("I can't write on file") {
        return None;
    }
    let file = capture_quoted(text).unwrap_or_else(|| "（未知文件）".into());
    Some(d(
        DiagnosisKind::AuxWriteFailed,
        format!("写不出中间文件 {file}——\\include{{子目录/文件}} 要在中间文件目录里写同名 .aux，而那个子目录不存在"),
        "把根文件里的 \\include{子目录/文件} 改成 \\input{子目录/文件}（\\input 不写子文件 .aux，可绕开）",
    ))
}

/// 规则 15：Emergency stop（连锁反应的收尾，通常不是根因）。
pub(super) fn emergency_stop_diagnosis(text: &str) -> Option<Diagnosis> {
    if !text.contains("Emergency stop") {
        return None;
    }
    Some(d(
        DiagnosisKind::EmergencyStop,
        "编译被紧急中止（Emergency stop）——这通常是「前面某条错误」的连锁反应",
        "先修列表里第一条错误再重新编译；只看这一条会找不到根因",
    ))
}

/// 规则 16：兜底：至少点出是哪个宏包/文档类报的错，或至少给一条 LaTeX 报错。
pub(super) fn fallback_diagnosis(text: &str, m: &LogMessage) -> Option<Diagnosis> {
    if let Some(pkg) = capture_package_name(text) {
        let first = m.message.lines().next().unwrap_or("").trim();
        return Some(d_no_hint(
            DiagnosisKind::PackageError,
            format!("宏包 {pkg} 报错：{first}"),
        ));
    }
    if text.contains("LaTeX Error") || (m.kind == MessageKind::Error && text.starts_with('!')) {
        let first = m.message.lines().next().unwrap_or("").trim();
        return Some(d_no_hint(
            DiagnosisKind::LatexError,
            format!("LaTeX 报错：{first}"),
        ));
    }
    None
}
