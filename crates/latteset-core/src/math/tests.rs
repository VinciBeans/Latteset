//! 公式定位（`math_at`）的回归测试（光标悬停公式识别，modules.md §X）。
//!
//! （模块拆分：自 math.rs 内联 `mod tests` 逐字外移，断言不变；
//!   与 `scan/tests.rs` 同款先例——子模块 `use super::*` 照常可见私有项。）

use super::*;

/// `|` 标出光标：取它的**字节**位置，并从文本里去掉。
fn at_marked(marked: &str) -> (String, usize) {
    let offset = marked.find('|').expect("用例要标出光标");
    let source = marked.replacen('|', "", 1);
    (source, offset)
}

fn expr(marked: &str) -> Option<MathExpr> {
    let (source, offset) = at_marked(marked);
    math_at(&source, offset)
}

/// 行内 `$…$`：光标在正文、在定界符上都算命中；在公式外不算。
#[test]
fn inline_dollar_hits_inside_and_on_delimiters() {
    let e = expr("前 $|E=mc^2$ 后").expect("光标在 $ 上应命中");
    assert_eq!(e.kind, MathKind::Inline);
    assert_eq!(e.text, "$E=mc^2$");
    assert_eq!(&"前 $E=mc^2$ 后"[e.range.clone()], "$E=mc^2$");

    let (s, _) = at_marked("前 $E=mc^2$| 后");
    let inside = s.find("mc").expect("有内容") + 1;
    assert_eq!(math_at(&s, inside).expect("正文里应命中").text, "$E=mc^2$");
    assert!(math_at(&s, 0).is_none(), "公式之前不算");
    assert!(math_at(&s, s.len()).is_none(), "公式之后不算");
}

/// `$$…$$` 是**行间**；单个 `$` 是行内（先判双记号）。
#[test]
fn double_dollar_is_display() {
    let e = expr("$$ a|+b $$").expect("应命中");
    assert_eq!(e.kind, MathKind::Display);
    assert_eq!(e.text, "$$ a+b $$");
}

/// `\(…\)` 行内、`\[…\]` 行间。
#[test]
fn paren_and_bracket_delimiters() {
    assert_eq!(expr(r"\(|x\)").expect("应命中").kind, MathKind::Inline);
    let e = expr(r"\[|x\]").expect("应命中");
    assert_eq!(e.kind, MathKind::Display);
    assert_eq!(e.text, r"\[x\]");
}

/// 环境：光标落在**任意一行**都返回整段环境（产品决定：`align` 第 3 行要看到整体）。
#[test]
fn environment_returns_the_whole_block_from_any_line() {
    let src = "前文\n\\begin{align}\n  a &= b \\\\\n  c &= d\n\\end{align}\n";
    let third_line = src.find("c &=").expect("第三行") + 1;
    let e = math_at(src, third_line).expect("环境里应命中");
    assert_eq!(e.kind, MathKind::Env);
    assert_eq!(e.env.as_deref(), Some("align"));
    assert_eq!(e.text, "\\begin{align}\n  a &= b \\\\\n  c &= d\n\\end{align}");
    assert!(math_at(src, 0).is_none(), "环境之前（前缀里）不算");
    assert!(math_at(src, src.len() - 1).is_none(), "环境之后不算");
}

/// 带星号的环境名要整体认（`align*` 不能退化成 `align`）。
#[test]
fn starred_environment_name_is_kept() {
    let e = expr("\\begin{align*}|x\\end{align*}").expect("应命中");
    assert_eq!(e.env.as_deref(), Some("align*"));
    assert_eq!(e.kind, MathKind::Env);
}

/// 内部环境（`split`）不单独成式：返回外层 `equation`。
#[test]
fn inner_environment_resolves_to_the_outer_one() {
    let src = "\\begin{equation}\n\\begin{split}\n a &= b\n\\end{split}\n\\end{equation}";
    let inside = src.find("a &=").expect("内层正文") + 1;
    let e = math_at(src, inside).expect("应命中");
    assert_eq!(e.env.as_deref(), Some("equation"));
    assert!(e.text.ends_with("\\end{equation}"), "{}", e.text);
}

/// `\$` 不是定界符；`\\` 之后的 `$` 才是（TeX 记号规则的分水岭）。
#[test]
fn escaped_dollar_vs_linebreak() {
    let (s, off) = at_marked(r"价格 \$|100 而已");
    assert!(math_at(&s, off).is_none(), "转义美元不开公式");

    let e = expr("换行 \\\\$|x$").expect("`\\\\` 之后的 $ 应开公式");
    assert_eq!(e.text, "$x$");
}

/// 注释里的 `$` 不算；注释行之后另起一行的公式照常命中。
#[test]
fn comment_is_ignored() {
    let (s, off) = at_marked("% 这里 $| 不算\n正文");
    assert!(math_at(&s, off).is_none());

    let src = "% 注释 $x$\n$y$";
    let second = src.find("$y$").expect("第二行");
    assert_eq!(math_at(src, second).expect("应命中").text, "$y$");
}

/// `\verb|$|` 里的 `$` 不算。
#[test]
fn verbatim_is_ignored() {
    let (s, off) = at_marked(r"\verb|$| 之后");
    assert!(math_at(&s, off).is_none());
    let s2 = "\\verb*+$+ tail";
    assert!(math_at(s2, 8).is_none(), "`\\verb*` 也要跳过：{s2}");
}

/// `$…$` 里的嵌套 `$`（`\text{… $…$}`）只有花括号深度 0 才收尾 ⇒ 整体是外层公式。
#[test]
fn nested_dollar_inside_braces_stays_in_the_outer_formula() {
    let src = r"$a + \text{b $c$} d$";
    let e = math_at(src, 3).expect("应命中");
    assert_eq!(e.text, src, "整个外层公式（含嵌套）");
}

/// 未闭合 ⇒ `None`（打字中途不猜）。
#[test]
fn unterminated_regions_are_none() {
    assert!(math_at("$x", 1).is_none(), "行内未闭合");
    assert!(math_at("\\[x", 2).is_none(), "行间未闭合");
    assert!(math_at("\\begin{align}\na &= b\n", 15).is_none(), "环境未闭合");
}

/// 空公式 ⇒ `None`（没有东西可排）。
#[test]
fn empty_formulas_are_none() {
    assert!(math_at("$$", 0).is_none(), "空行间公式");
    assert!(math_at("$ $", 1).is_none(), "只有空白的行内公式");
    assert!(
        math_at("\\begin{equation}\n\\end{equation}", 20).is_none(),
        "空环境"
    );
    assert!(math_at("\\[\\]", 1).is_none(), "空 \\[\\]");
}

/// 中文缓冲里偏移是**字节**：光标在公式中间时不能被多字节字符带偏。
#[test]
fn byte_offsets_with_cjk_text() {
    let src = "中文 $x^2$ 中文";
    let dollar = src.find('$').expect("有公式");
    let close = dollar + "$x^2$".len() - 1;
    assert_eq!(math_at(src, dollar).expect("左定界符").text, "$x^2$");
    assert_eq!(math_at(src, dollar + 1).expect("正文首字节").text, "$x^2$");
    assert_eq!(math_at(src, close).expect("右定界符").text, "$x^2$");
    assert!(math_at(src, close + 1).is_none(), "公式之后一位不算");
    assert!(math_at(src, 0).is_none(), "第一个汉字不算");
    assert!(math_at(src, src.len()).is_none());
}

/// 环境名不在白名单里的（`\begin{itemize}`）不算公式；里面的行内公式照常命中。
#[test]
fn non_math_environment_is_not_a_formula() {
    let src = "\\begin{itemize}\n\\item $x$\n\\end{itemize}";
    assert!(math_at(src, 5).is_none(), "itemize 不是公式");
    let item = src.find("$x$").expect("里面有行内公式");
    assert_eq!(math_at(src, item).expect("行内公式仍应命中").text, "$x$");
}

/// 公式内的 `%` 按注释处理（与 TeX 一致）：注释里的 `$` 不收尾。
#[test]
fn percent_inside_math_swallows_the_line() {
    let src = "$a % 注释里的 $ 不收尾\n+ b$";
    let e = math_at(src, 1).expect("应命中");
    assert_eq!(e.text, src);
}

/// 公式跨行（行内也能跨行 —— TeX 允许，编辑器里常见于手写换行）。
#[test]
fn multiline_inline_formula() {
    let src = "文字 $a +\nb$ 文字";
    let e = math_at(src, src.find('$').expect("有公式") + 1).expect("应命中");
    assert_eq!(e.text, "$a +\nb$");
    assert_eq!(e.kind, MathKind::Inline);
}
