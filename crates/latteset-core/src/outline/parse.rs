//! TeX 内容解析助手（模块拆分：自 [`outline`](../outline.rs) 逐字外移）。
//!
//! 两节等效前端 `texParse.ts`：结构/包含命令正则（SECTION_RE/INCLUDE_RE + verbatim 环境定界）
//! 与行级剥离（`\verb` 跨度 + 真注释截断）。仅 [`scan_content`] 与 [`strip_tex_comment`] 对外使用，
//! 其余为模块内部助手。依赖 `regex::Regex` 与 `std::sync::OnceLock`。

use regex::Regex;
use std::sync::OnceLock;

// ---------------------------------------------------------------- 正则（等效 SECTION_RE/INCLUDE_RE）

/// 结构命令（含 `*`、可选 `[short]`、`{title}`；需匹配到紧邻的 `{`，避免误命中 `\sectionmark` 等）。
pub(super) fn section_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\\(part|chapter|section|subsection|subsubsection|paragraph|subparagraph)(\*)?\s*(?:\[([^\]]*)\])?\s*\{([^}]*)\}",
        )
        .expect("section_re 编译")
    })
}

/// 文件引用（`\include`/`\input`）：取第一个 `{...}` 参数。
pub(super) fn include_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\\(include|input)(\*)?\s*\{([^}]*)\}").expect("include_re 编译"))
}

pub(super) fn begin_verbatim_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\\begin\{verbatim\*?\}").expect("begin_verbatim 编译"))
}

pub(super) fn end_verbatim_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\\end\{verbatim\*?\}").expect("end_verbatim 编译"))
}

/// 结构命令 → 层级（等效 LEVEL 表；未知命令回退 2，与旧实现 `?? 2` 一致）。
pub(super) fn level_of(name: &str) -> u32 {
    match name {
        "part" => 0,
        "chapter" => 1,
        "section" => 2,
        "subsection" => 3,
        "subsubsection" => 4,
        "paragraph" => 5,
        "subparagraph" => 6,
        _ => 2,
    }
}

// ---------------------------------------------------------------- 行级剥离（等效 texParse.ts）

/// `\verb` 的定界符合法判定：非 ASCII 字母、非空白、非反斜杠（等效 JS `[^a-zA-Z\s\\]`）。
fn is_verb_delim(c: char) -> bool {
    !c.is_ascii_alphabetic() && !c.is_whitespace() && c != '\\'
}

/// s = `\verb`（未含 `*`）之后的字符串；`consume_star=true` 按 `\verb*` 解析（`*` 属命令）。
/// 成功返回「匹配结束处相对 s 的偏移（不含）」。复刻 JS `\\verb\*?([^a-zA-Z\s\\])(.*?)\1`：
/// 定界符取紧跟字符；内容**非贪婪**到下一个定界符（首个即闭合）。
fn verb_match(s: &str, consume_star: bool) -> Option<usize> {
    let mut it = s.char_indices();
    if consume_star {
        match it.next() {
            Some((0, '*')) => {}
            _ => return None,
        }
    }
    let (delim_start, d) = it.next()?;
    if !is_verb_delim(d) {
        return None;
    }
    let rest = &s[delim_start + d.len_utf8()..];
    let i = rest.find(d)?;
    Some(delim_start + d.len_utf8() + i + d.len_utf8())
}

/// 剥除非行内 `\verb*?<delim>…<delim>` 字面量（其内容含 `%`/结构命令不应被当作注释/命令）。
/// 复刻 JS `line.replace(/\\verb\*?([^a-zA-Z\s\\])(.*?)\1/g, "")` 的整体语义：
/// - 引擎在**每个位置**尝试匹配；先按 `\verb*`（贪婪吃 `*`）尝试，失败则回退把 `*` 当定界符；
/// - 单个 `\verb` 无闭合 → 该位置不匹配，前进 1 字符继续找下一个 `\verb`（重叠如 `\\verb` 也命中）；
/// - 成功匹配后从匹配末尾继续（相邻两个 `\verb` 各自剥离）。
fn strip_verb(line: &str) -> String {
    if !line.contains("\\verb") {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    let mut search_from = 0usize;
    while let Some(rel) = line[search_from..].find("\\verb") {
        let p = search_from + rel;
        let after = &line[p + 5..];
        let a = verb_match(after, true).map(|e| p + 5 + e);
        let b = verb_match(after, false).map(|e| p + 5 + e);
        if let Some(end) = a.or(b) {
            out.push_str(&line[cursor..p]);
            cursor = end;
            search_from = end;
        } else {
            out.push_str(&line[cursor..p + 5]);
            cursor = p + 5;
            search_from = p + 1;
        }
    }
    out.push_str(&line[cursor..]);
    out
}

/// 剥离 LaTeX 行内 `\verb` 跨度与真注释（等效 `stripTexComment`）：
/// 先剥 `\verb` 跨度，再在「真注释 `%`」处截断——`%` 前连续反斜杠为**奇数** → 转义字面 `%`
/// （`\%`、`\\\%`）；**偶数（含 0）** → 真注释（`\\%` = `\\` 换行 + `%` 注释）。
pub fn strip_tex_comment(line: &str) -> String {
    let s = strip_verb(line);
    for (i, c) in s.char_indices() {
        if c != '%' {
            continue;
        }
        let mut bs = 0usize;
        for j in (0..i).rev() {
            if s.as_bytes()[j] == b'\\' {
                bs += 1;
            } else {
                break;
            }
        }
        if bs % 2 == 0 {
            return s[..i].to_string();
        }
    }
    s
}
