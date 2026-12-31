//! `parse_log` 与文件标记识别的回归测试（日志扫描，modules.md §X）。
//!
//! （模块拆分：自 scan.rs 内联 `mod tests` 逐字外移，断言不变；
//!   与 `synctex/tests.rs` 同款先例——子模块 `use super::*` 照常可见私有项。）

use super::*;

#[test]
fn empty_log_yields_nothing() {
    assert!(parse_log("").is_empty());
    assert!(parse_log("\n\n").is_empty());
}

#[test]
fn pure_latexmk_noise_yields_nothing() {
    let log = "Latexmk: Run number 1 of rule 'xelatex'\n\
               ===========Latexmk: All targets are up-to-date===========\n";
    assert!(parse_log(log).is_empty());
}

#[test]
fn error_with_line_number() {
    let log = "! LaTeX Error: File `nope.sty' not found.\n\
               l.5 \\usepackage{nope}\n\
               ?\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].kind, MessageKind::Error);
    assert_eq!(msgs[0].line, Some(5));
    assert!(msgs[0].message.contains("File `nope.sty' not found."));
    // "?" 噪音不进入聚合
    assert!(!msgs[0].message.contains('?'));
}

#[test]
fn error_associated_with_current_file_from_stack() {
    let log = "(./main.tex\n\
               ! LaTeX Error: Something broke.\n\
               l.12 \\section{X}\n\
               )\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].kind, MessageKind::Error);
    assert_eq!(msgs[0].file.as_deref(), Some("./main.tex"));
    assert_eq!(msgs[0].line, Some(12));
}

#[test]
fn file_stack_push_pop_nested() {
    let log = "(./main.tex\n\
               (/usr/share/texlive/texmf-dist/tex/latex/base/article.cls\n\
               )\n\
               ! LaTeX Error: In main.\n\
               l.3 \\begin{document}\n\
               )\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 1);
    // cls 已 pop，栈顶回到 main.tex
    assert_eq!(msgs[0].file.as_deref(), Some("./main.tex"));
}

/// Tectonic 的日志把「关闭上一个文件」与「打开下一个文件」写在同一行
/// （`) (l3backend-xetex.def`），而且部分打开标记写在行中间（`… (article.cls`）。
/// 任一处理反了，文件栈就整体错位，错误条目的 `file` 变成 None（点击跳转失效）——
/// 2026-11 用真实 Tectonic 日志复现。
#[test]
fn tectonic_log_layout_keeps_file_stack() {
    let log = "(中文主文件.tex\n\
               LaTeX2e <2022-06-01>\n\
               L3 programming layer <2022-02-24> (article.cls\n\
               Document Class: article 2021/10/04 v1.4n Standard LaTeX document class\n\
               (size10.clo\n\
               )\n\
               ) (l3backend-xetex.def\n\
               )\n\
               ! Undefined control sequence.\n\
               l.3 \\undefinedcommandhere\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 1);
    assert_eq!(
        msgs[0].file.as_deref(),
        Some("中文主文件.tex"),
        "错误必须关联到根文件，而不是 None/宏包文件"
    );
    assert_eq!(msgs[0].line, Some(3));
}

/// review E3 夹具 1（真实 Tectonic `.log`，`test_file/review/probe-nested-input`）：
/// `\input{子/更深}`（显式无扩展名）后，打开标记写在行中间、行首还有一个空格，
/// 且两个打开**都未闭合**（` (章节/第一章.tex (子/更深`）。
///
/// 旧规则（行首 `(` + 行尾带扩展名）两个都不命中 ⇒ 错误归到 `main.tex:2`（`\begin{document}`），
/// 点击跳错文件。`子/更深` 是日志里用户写的形式，真实源码是 `子/更深.tex`，故补默认扩展名。
#[test]
fn nested_input_without_extension_attributes_error_to_child() {
    let log = "(main.tex\n\
               LaTeX2e <2021-11-15> patch level 1\n\
               L3 programming layer <2022-02-24> (article.cls\n\
               (size10.clo\n\
               )\n\
               ) (l3backend-xetex.def\n\
               )\n\
               \\openout2 = `章节/第一章.aux'.\n\
               \n\
                (章节/第一章.tex (子/更深\n\
               ! Undefined control sequence.\n\
               l.2 \\undefinedxd\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert_eq!(
        msgs[0].file.as_deref(),
        Some("子/更深.tex"),
        "错误必须归到最深的那层 \\input 子文件，而不是 main.tex"
    );
    assert_eq!(msgs[0].line, Some(2));
}

/// review E3 夹具 2（真实 Tectonic `.log`，`test_file/review/probe-nested-input2`）：
/// `\include` 嵌套行 ` (章节/第一章.tex (子/更深.tex)` —— 打开、打开、关闭全在同一行，
/// 行首带空格且行尾是 `)`。修好后栈顶应回到 `章节/第一章.tex`（错误实际发生在父文件）。
#[test]
fn include_nested_open_close_on_same_line_keeps_parent_file() {
    let log = "(main.tex\n\
               LaTeX2e <2021-11-15> patch level 1\n\
               L3 programming layer <2022-02-24> (article.cls\n\
               (size10.clo\n\
               )\n\
               ) (l3backend-xetex.def\n\
               )\n\
               \\openout2 = `章节/第一章.aux'.\n\
               \n\
                (章节/第一章.tex (子/更深.tex)\n\
               ! Undefined control sequence.\n\
               l.3 \\undefinedinchapter\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert_eq!(
        msgs[0].file.as_deref(),
        Some("章节/第一章.tex"),
        "同一行内成对闭合的子文件必须被弹出，错误留在父文件"
    );
    assert_eq!(msgs[0].line, Some(3));
}

/// TeX 日志里的括号闲聊（`(fontspec)`、`(XeTeX/luaotfload)`）**不得**当成文件栈标记：
/// 它们多是错误续行，误判会一边把名字塞进文件栈、一边丢掉续行里的关键信息（字体名等）。
#[test]
fn parenthetical_chatter_is_not_a_file_marker() {
    let log = "(./main.tex\n\
               ! Package fontspec Error: \n\
               (fontspec)                The font \"SourceHanSerifSC-Regular\" cannot be\n\
               (fontspec)                found (XeTeX/luaotfload).\n\
               *** (job aborted, no legal \\end found)\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert_eq!(msgs[0].file.as_deref(), Some("./main.tex"));
    assert!(
        msgs[0].message.contains("SourceHanSerifSC-Regular"),
        "续行必须并入消息：{}",
        msgs[0].message
    );
    assert!(!msgs[0].message.contains("job aborted"));
}

#[test]
fn warning_classification() {
    let log = "LaTeX Warning: Citation `foo' undefined on page 1.\n\
               Overfull \\hbox (12.3pt too wide) in paragraph at lines 4--5\n\
               Package fancyhdr Warning: \\(\\headheight\\) is too small.\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 3);
    for m in &msgs {
        assert_eq!(m.kind, MessageKind::Warning);
    }
}

#[test]
fn error_continuation_lines_aggregated() {
    let log = "! Undefined control sequence.\n\
               l.10 \\foo\n\
               bar baz\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 1);
    assert!(msgs[0].message.contains("Undefined control sequence"));
    assert!(msgs[0].message.contains("bar baz"));
}

#[test]
fn multiple_errors_all_reported() {
    let log = "! First error.\n\
               l.1 a\n\
               ! Second error.\n\
               l.2 b\n";
    let msgs = parse_log(log);
    assert_eq!(msgs.len(), 2);
    assert!(msgs[0].message.contains("First error"));
    assert!(msgs[1].message.contains("Second error"));
    assert_eq!(msgs[1].line, Some(2));
}

/// 真实感样例：内容错误（快照测试，modules.md §4）。
#[test]
fn snapshot_content_error_log() {
    let log = r#"Latexmk: Run number 1 of rule 'xelatex'
This is XeTeX, Version 3.141592653-2.6-0.999996 (TeX Live 2024) (preloaded format=xelatex)
 restricted \write18 enabled.
entering extended mode
(/usr/local/texlive/2024/texmf-dist/tex/latex/base/article.cls
Document Class: article 2023/05/17 v1.4n Standard LaTeX document class
(/usr/local/texlive/2024/texmf-dist/tex/latex/base/size10.clo))
(./main.tex
LaTeX Warning: Citation `foo' undefined on page 1.
! LaTeX Error: File `nope.sty' not found.

Type X to quit or <RETURN> to proceed,
or enter new name. (Extension to read file)
Enter file name: 
l.5 \usepackage{nope}

?
! Emergency stop.
<*> main.tex

*** (job aborted, no legal \end found)
"#;
    insta::assert_debug_snapshot!(parse_log(log));
}

/// 真实场景：\input 的子文件含 \documentclass（2026-08 实测：错误雪崩 + 溢出）。
#[test]
fn snapshot_error_avalanche_log() {
    let log = r#"Latexmk: Run number 1 of rule 'xelatex'
(./main.tex
(./chapters/intro.tex
! LaTeX Error: Can be used only in preamble.
l.1 \documentclass

? 
! LaTeX Error: Can be used only in preamble.
l.5 \usepackage{amsmath}

? 
! TeX capacity exceeded, sorry [text input levels=15].
<argument> ...efore}\@@input "chapters/intro.tex"
l.17 \input{chapters/intro}
"#;
    insta::assert_debug_snapshot!(parse_log(log));
}

/// 真实感样例：仅警告（快照测试）。
#[test]
fn snapshot_warning_only_log() {
    let log = r#"Latexmk: Run number 1 of rule 'xelatex'
(./main.tex
LaTeX Warning: Citation `bar' undefined on page 1.
Overfull \hbox (12.3pt too wide) in paragraph at lines 4--5
) 
(./chapters/intro.tex
Package fancyhdr Warning: \headheight is too small.
)
"#;
    insta::assert_debug_snapshot!(parse_log(log));
}
