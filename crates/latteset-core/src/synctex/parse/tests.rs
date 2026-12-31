//! SyncTeX 文档解析（`SyncTexDoc::parse`）与正/反向定位的回归测试。
//!
//! （模块拆分：自 parse.rs 内联 `mod tests` 逐字外移，断言不变；
//!   与 `scan/tests.rs`、`math/tests.rs` 同款先例——子模块 `use super::*` 照常可见私有项。）

use super::*;

/// 最小可解析文件：一页、主输入是 `main.tex`（tag 1）、一条 vbox + 一条 hbox。
const MINI: &str = "SyncTeX Version:1\n\
    Input:1:E:/proj/main.tex\n\
    Input:2:\n\
    Output:pdf\n\
    Magnification:1000\n\
    Unit:1\n\
    X Offset:0\n\
    Y Offset:0\n\
    Content:\n\
    {1\n\
    [1,7:4736287,45851111:26673152,41114824,0\n\
    (1,7:8799519,22018392:22609920,947257,236813\n\
    )\n\
    ]\n\
    }\n";

#[test]
fn parses_header_and_converts_units_like_the_cli() {
    let doc = SyncTexDoc::parse(MINI);
    assert!(!doc.is_empty());
    assert_eq!(doc.page_count(), 1);
    assert_eq!(doc.input_path(1), Some("E:/proj/main.tex"));
    assert_eq!(doc.input_path(2), None, "空 Input 必须按 None（库形态已知缺陷，不伪造）");

    // 逐位对齐 synctex view 的实测输出（见模块头注的标定）
    let pos = doc.forward_line(1, 7).expect("应当能正向定位");
    assert_eq!(pos.page, 1);
    assert!((pos.x - 133.768_37).abs() < 0.01, "x={}", pos.x);
    assert!((pos.y - 334.718_78).abs() < 0.01, "y={}", pos.y);
}

#[test]
fn forward_prefers_a_node_with_visible_extent() {
    // 第一条 vbox 有尺寸但**就是**外层盒子；hbox 也有尺寸。规则取文件顺序的第一条有尺寸者。
    // 这里给"第一条没有尺寸"的形态：`x` 记录在前，应被跳过。
    let text = MINI.replace(
        "[1,7:4736287,45851111:26673152,41114824,0",
        "x1,7:1,1\n[1,7:4736287,45851111:26673152,41114824,0",
    );
    let doc = SyncTexDoc::parse(&text);
    let pos = doc.forward_line(1, 7).expect("应当能定位");
    assert!(pos.x > 70.0, "不该选中无尺寸的 x 记录：x={}", pos.x);
}

/// **行匹配不是精确相等**：请求 5（记录只有 7）⇒ 取 ≥5 的最小记录行 7。
/// 这是 beamer 夹具（记录从第 19 行起、而样本在第 12 行）暴露出来的：精确匹配会 0 命中。
#[test]
fn forward_falls_forward_to_the_next_recorded_line() {
    let doc = SyncTexDoc::parse(MINI);
    let pos = doc.forward_line(1, 5).expect("请求行 5 应落到记录行 7");
    assert_eq!(pos.page, 1);
    assert!((pos.y - 334.718_78).abs() < 0.01, "应当是第 7 行那个 hbox：y={}", pos.y);
}

/// 请求行**晚于**所有记录 ⇒ 退到最近的前一条（不能没反应）。
#[test]
fn forward_falls_back_to_the_previous_recorded_line() {
    let doc = SyncTexDoc::parse(MINI);
    let pos = doc.forward_line(1, 99).expect("请求行 99 应落到记录行 7");
    assert_eq!(pos.page, 1);
}

/// **偏移量是 raw sp，必须在缩放前相加**：`X Offset:4736287`（= 72 pt）不能被当成 72 pt。
#[test]
fn offsets_are_raw_units_added_before_scaling() {
    let text = MINI
        .replace("X Offset:0", "X Offset:4736287")
        .replace("Y Offset:0", "Y Offset:4736287");
    let doc = SyncTexDoc::parse(&text);
    let pos = doc.forward_line(1, 7).expect("应当能定位");
    // x = (8799519 + 4736287)/65781.76 = 205.77 pt（若把偏移当"点"加，会得到 205.77 之外的数）
    assert!((pos.x - 205.769).abs() < 0.01, "x={}", pos.x);
}

#[test]
fn inverse_finds_the_point_and_maps_tag_to_file() {
    let doc = SyncTexDoc::parse(MINI);
    // hbox 覆盖 x∈[133.77,477.48]、y∈[331.12,349.12]（baseline 334.72 ± depth/height）
    let hit = doc.inverse_point(1, 200.0, 340.0).expect("点应落在 hbox 里");
    assert_eq!(hit.line, 7);
    assert_eq!(hit.file.to_string_lossy(), "E:/proj/main.tex");
    assert_eq!(hit.column, -1, "文件格式里没有列号 ⇒ 如实 -1");
}

#[test]
fn inverse_does_not_invent_a_file_for_empty_input() {
    // 只有空 Input 的 tag ⇒ 一律 None（库形态产出的文件就是这种形态）
    let text = MINI.replace("Input:1:E:/proj/main.tex", "Input:1:");
    let doc = SyncTexDoc::parse(&text);
    assert!(doc.inverse_point(1, 200.0, 340.0).is_none());
}

#[test]
fn inverse_falls_back_to_the_nearest_box_when_the_point_is_in_empty_space() {
    let doc = SyncTexDoc::parse(MINI);
    // 页面右上角空白：不包含在任何盒子里 ⇒ 邻近回落，仍给得出源码（否则点空白毫无反应）
    let hit = doc.inverse_point(1, 560.0, 800.0);
    assert!(hit.is_some(), "空白处应当邻近回落而不是彻底没反应");
}

#[test]
fn tag_for_file_tolerates_slashes_dots_and_case() {
    let doc = SyncTexDoc::parse(MINI);
    assert_eq!(doc.tag_for_file(Path::new("E:\\proj\\main.tex")), Some(1));
    assert_eq!(doc.tag_for_file(Path::new("e:/proj/./main.tex")), Some(1));
    assert_eq!(doc.tag_for_file(Path::new("E:/other/nope.tex")), None);
}

/// **`Input:` 可能出现在 `Content:` 之后**（文件首次被打开时才登记）。
///
/// 实测来源：multifile 工程 96 条 Input 里有 12 条在内容段里，而它们正是**章节源码**。
/// 只在头部读会让多文件工程的反向/正向定位几乎全废（当时对拍 1/12 命中）。
#[test]
fn input_records_are_read_after_content_too() {
    let text = MINI.replace(
        "}\n",
        "}\nInput:9:E:/proj/chapters/intro.tex\n",
    );
    let doc = SyncTexDoc::parse(&text);
    assert_eq!(doc.input_path(9), Some("E:/proj/chapters/intro.tex"));
    assert_eq!(doc.tag_for_file(Path::new("E:/proj/chapters/intro.tex")), Some(9));
}

#[test]
fn damaged_input_yields_no_pages_but_does_not_panic() {
    let doc = SyncTexDoc::parse("垃圾\nInput:1:x\nContent:\n{1\n[乱码\n");
    assert!(doc.is_empty(), "解不出页就如实为空（调用方报'同步数据缺失/损坏'）");
    assert!(doc.forward_line(1, 1).is_none());
    assert!(doc.inverse_point(1, 0.0, 0.0).is_none());
}
