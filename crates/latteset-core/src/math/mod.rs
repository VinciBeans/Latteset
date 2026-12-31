//! 数学公式扫描（roadmap ㊸ 的纯逻辑层）：给定**缓冲全文 + 光标字节偏移**，回答"光标在哪个公式里"。
//!
//! 为什么要它：悬停/光标停在公式上时要单独编译**这一个公式**（TeXStudio 式内联浮层）。前端只负责
//! "偏移 → 请求"，识别必须在这一层 —— 可单测、GUI 与 headless（CLI/MCP）共用同一份口径。
//!
//! ## 识别范围（与 `src/latexSyntax.ts` 的高亮状态同源，但这里要**边界**）
//!
//! | 形态 | 定界 | `kind` | 备注 |
//! |---|---|---|---|
//! | 行内 | `$…$` | [`MathKind::Inline`] | `$$…$$` 是**行间**，先判双记号 |
//! | 行内 | `\(…\)` | [`MathKind::Inline`] | |
//! | 行间 | `$$…$$`、`\[…\]` | [`MathKind::Display`] | |
//! | 环境 | `\begin{align}…\end{align}`（见 [`DISPLAY_ENVS`]） | [`MathKind::Env`] | **光标落在环境任意一行都返回整段环境**（产品决定，2026-09-17）：`align` 第 3 行要看到对齐后的整体，而不是孤立一行 |
//!
//! 内部环境（`split`/`cases`/`aligned`/`matrix`…）**不单独成式**：光标在 `equation` 里的 `split`
//! 中，返回的是外层 `equation`（整段）—— 单独排 `split` 根本排不出来。
//!
//! ## 刻意不猜的边界（都按"扫不到就是没有"处理，不伪造）
//!
//! - `\$` 转义不是定界符；`\\`（换行）之后的 `$` **是**定界符（所以按 TeX 的记号规则走：
//!   `\` + 字母 = 控制字（跳过字母，含尾部 `*`）；`\` + 非字母 = 转义符号（跳 2 字节））；
//! - `%` 到行尾是注释：里面的 `$` 一律不算（**公式内**的 `%` 同样如此，与 TeX 一致）；
//! - `\verb|…|` / `\verb*|…|` 里的内容一律不算；
//! - 未闭合的区域（`$x`、`\begin{align}` 还没有 `\end`、`\[` 还没有 `\]`）⇒ **返回 `None`**：
//!   打字中途很常见，但"给半个公式排个版"只会给出误导性的图；
//! - 空公式（`$$`、`$ $`、`\begin{equation}\end{equation}`）⇒ `None`（没有东西可排）；
//! - `$…$` 里出现 `$` 时只有**花括号深度为 0** 才收尾 ⇒ `$\text{b $c$} d$` 整体是外层公式。
//!
//! 偏移一律是**字节**偏移（Rust 字符串切片），不是字符下标 —— 中文文档里两者不同，单测专门盖了这一条。

use std::ops::Range;

/// 公式形态（决定前端怎么摆：行内贴光标、行间居中）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathKind {
    /// 行内：`$…$`、`\(…\)`。
    Inline,
    /// 行间：`$$…$$`、`\[…\]`。
    Display,
    /// 行间环境：`\begin{equation}…\end{equation}` 等（见 [`DISPLAY_ENVS`]）。
    Env,
}

/// 会**单独成式**的顶层数学环境（内部环境如 `split`/`cases`/`aligned` 不在此列）。
pub const DISPLAY_ENVS: &[&str] = &[
    "equation",
    "equation*",
    "align",
    "align*",
    "alignat",
    "alignat*",
    "gather",
    "gather*",
    "multline",
    "multline*",
    "flalign",
    "flalign*",
    "math",
    "displaymath",
    "eqnarray",
    "eqnarray*",
];

/// 光标所在的公式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MathExpr {
    /// 在缓冲里的**字节**范围（半开区间，含定界符/环境标记）。
    pub range: Range<usize>,
    /// 公式正文（**含定界符**，可以直接喂给 [`crate::snippet::build_snippet_document`]）。
    pub text: String,
    /// 形态。
    pub kind: MathKind,
    /// 环境名（仅 [`MathKind::Env`]）。
    pub env: Option<String>,
}

/// 扫描器的内部状态：进了哪个区域。
enum Open {
    /// `$…$`
    InlineDollar { start: usize },
    /// `\(…\)`
    InlineParen { start: usize },
    /// `$$…$$`
    DisplayDollar { start: usize },
    /// `\[…\]`
    DisplayBracket { start: usize },
    /// `\begin{name}…`（`begin`/`end` 在进入时算好，别在每个字节上重算）
    Env {
        start: usize,
        name: String,
        begin: String,
        end: String,
    },
}

impl Open {
    fn start(&self) -> usize {
        match self {
            Open::InlineDollar { start }
            | Open::InlineParen { start }
            | Open::DisplayDollar { start }
            | Open::DisplayBracket { start }
            | Open::Env { start, .. } => *start,
        }
    }
}

/// 光标（字节偏移）落在哪个公式里；不在任何公式里（或公式不值得排）⇒ `None`。
///
/// `offset` 超出 `source` 长度时按"在末尾"处理（编辑器可能给到 EOF 之后一位）。
pub fn math_at(source: &str, offset: usize) -> Option<MathExpr> {
    let bytes = source.as_bytes();
    let offset = offset.min(bytes.len());
    let mut i = 0usize;
    let mut open: Option<Open> = None;
    // `$…$` 里的花括号深度（只有深度 0 的 `$` 收尾，见模块文档）。
    let mut brace = 0i32;

    while i < bytes.len() {
        let c = bytes[i];

        if let Some(state) = &open {
            // ---- 收尾判定（`\)`/`\]`/`$$` 都是"先看结尾"） ----
            let closed_end = closing_end(state, bytes, i, brace);
            if let Some(end) = closed_end {
                // 命中判定必须是**闭区间左端 + 开区间右端**：只看 `offset < end` 会让公式**之前**的
                // 光标也算命中（单测 `non_math_environment_is_not_a_formula` 抓到的就是这个）。
                if state.start() <= offset && offset < end {
                    if let Some(expr) = finish(source, state, end) {
                        return Some(expr);
                    }
                    // 空公式不算：继续往后扫，别把"没有东西可排"当成命中
                }
                open = None;
                brace = 0;
                i = end;
                continue;
            }
            // ---- 公式内部：只处理会改变状态的东西 ----
            if c == b'%' {
                i = skip_comment(bytes, i);
                continue;
            }
            if matches!(state, Open::InlineDollar { .. }) {
                if c == b'{' {
                    brace += 1;
                } else if c == b'}' {
                    brace = (brace - 1).max(0);
                }
            }
            if c == b'\\' {
                i = skip_control(bytes, i);
                continue;
            }
            i += 1;
            continue;
        }

        // ---- 正文：找开头 ----
        match scan_step(bytes, i) {
            ScanStep::Enter(state, next) => {
                if matches!(&state, Open::InlineDollar { .. }) {
                    brace = 0;
                }
                open = Some(state);
                i = next;
            }
            ScanStep::Skip(next) => i = next,
        }
    }

    // 走到文件末尾仍未收尾 ⇒ 不猜（见模块文档）
    None
}

/// 收尾判定：当前状态在 `i` 处是否出现收尾记号；命中返回收尾后的偏移。
fn closing_end(state: &Open, bytes: &[u8], i: usize, brace: i32) -> Option<usize> {
    let c = bytes[i];
    match state {
        Open::InlineDollar { .. } => (c == b'$' && brace == 0).then_some(i + 1),
        Open::InlineParen { .. } => {
            (c == b'\\' && bytes.get(i + 1) == Some(&b')')).then_some(i + 2)
        }
        Open::DisplayDollar { .. } => {
            (c == b'$' && bytes.get(i + 1) == Some(&b'$')).then_some(i + 2)
        }
        Open::DisplayBracket { .. } => {
            (c == b'\\' && bytes.get(i + 1) == Some(&b']')).then_some(i + 2)
        }
        Open::Env { end, .. } => bytes[i..]
            .starts_with(end.as_bytes())
            .then_some(i + end.len()),
    }
}

/// 正文扫描的一步：进入公式，或只是跳过一段 TeX 记号。
enum ScanStep {
    /// 进入新公式：状态 + 下一个扫描偏移。
    Enter(Open, usize),
    /// 跳过注释 / `\verb` / 非展示环境 / 普通转义 / 普通字符。
    Skip(usize),
}

/// 正文中找公式开头：处理 `%` 注释、`\` 记号与 `$` 定界符。
fn scan_step(bytes: &[u8], i: usize) -> ScanStep {
    let c = bytes[i];
    if c == b'%' {
        return ScanStep::Skip(skip_comment(bytes, i));
    }
    if c == b'\\' {
        return match bytes.get(i + 1) {
            Some(b'(') => ScanStep::Enter(Open::InlineParen { start: i }, i + 2),
            Some(b'[') => ScanStep::Enter(Open::DisplayBracket { start: i }, i + 2),
            Some(b'v') if bytes[i..].starts_with(b"\\verb") => ScanStep::Skip(skip_verb(bytes, i)),
            Some(b'b') if bytes[i..].starts_with(b"\\begin{") => match read_env_name(bytes, i) {
                Some((name, after)) if DISPLAY_ENVS.contains(&name.as_str()) => {
                    let begin = format!("\\begin{{{name}}}");
                    let end = format!("\\end{{{name}}}");
                    let env = Open::Env {
                        start: i,
                        name,
                        begin,
                        end,
                    };
                    ScanStep::Enter(env, after)
                }
                Some((_, after)) => ScanStep::Skip(after),
                None => ScanStep::Skip(i + 1),
            },
            _ => ScanStep::Skip(skip_control(bytes, i)),
        };
    }
    if c == b'$' {
        return if bytes.get(i + 1) == Some(&b'$') {
            ScanStep::Enter(Open::DisplayDollar { start: i }, i + 2)
        } else {
            ScanStep::Enter(Open::InlineDollar { start: i }, i + 1)
        };
    }
    ScanStep::Skip(i + 1)
}

/// 收尾善后：定形态与正文范围、判空；空公式返回 `None`（"没有东西可排"）。
///
/// 形态与定界符长度**从状态直接取**，不再回头猜字符串（`head`/`ends_with` 那种猜法在
/// `align*` 与嵌套场景里容易错）。
fn finish(source: &str, state: &Open, end: usize) -> Option<MathExpr> {
    let start = state.start();
    let (kind, env, body_range) = match state {
        Open::InlineDollar { .. } => (MathKind::Inline, None, (start + 1)..(end - 1)),
        Open::InlineParen { .. } => (MathKind::Inline, None, (start + 2)..(end - 2)),
        Open::DisplayDollar { .. } => (MathKind::Display, None, (start + 2)..(end - 2)),
        Open::DisplayBracket { .. } => (MathKind::Display, None, (start + 2)..(end - 2)),
        Open::Env { name, begin, end: end_marker, .. } => (
            MathKind::Env,
            Some(name.clone()),
            (start + begin.len())..(end - end_marker.len()),
        ),
    };
    if source[body_range].trim().is_empty() {
        return None;
    }
    Some(MathExpr {
        range: start..end,
        text: source[start..end].to_owned(),
        kind,
        env,
    })
}

/// `%` 之后跳到行尾（不含换行符本身）。
fn skip_comment(bytes: &[u8], at: usize) -> usize {
    let mut i = at;
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

/// `\verb` / `\verb*`：跳到配对的定界符之后。定界符缺失或跨行 ⇒ 停在行尾（保守，别吞掉后文）。
fn skip_verb(bytes: &[u8], at: usize) -> usize {
    let mut i = at + "\\verb".len();
    if bytes.get(i) == Some(&b'*') {
        i += 1;
    }
    let Some(&delim) = bytes.get(i) else {
        return bytes.len();
    };
    i += 1;
    while i < bytes.len() {
        if bytes[i] == delim {
            return i + 1;
        }
        if bytes[i] == b'\n' {
            return i;
        }
        i += 1;
    }
    bytes.len()
}

/// 读 `\begin{name}` ⇒ `(name, 花括号之后的偏移)`。
fn read_env_name(bytes: &[u8], at: usize) -> Option<(String, usize)> {
    let open = at + "\\begin{".len();
    let close = bytes[open..].iter().position(|b| *b == b'}')? + open;
    let name = std::str::from_utf8(&bytes[open..close]).ok()?.to_owned();
    Some((name, close + 1))
}

/// TeX 记号规则：`\` + 字母 = 控制字（跳过字母与尾部 `*`）；`\` + 非字母 = 转义符号（跳 2 字节）。
///
/// 这条规则正是 `\\$x$` 与 `\$` 的分水岭：前者 `\\` 是换行 ⇒ 后面的 `$` **是**定界符；
/// 后者是转义美元 ⇒ 不是定界符。
fn skip_control(bytes: &[u8], at: usize) -> usize {
    let mut i = at + 1;
    if i >= bytes.len() {
        return i;
    }
    if bytes[i].is_ascii_alphabetic() {
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        if bytes.get(i) == Some(&b'*') {
            i += 1;
        }
        i
    } else {
        i + 1
    }
}

#[cfg(test)]
mod tests;
