//! `.synctex.gz` **自解析**（roadmap ⑤ 的底座替换：不再依赖系统 `synctex` 二进制）。
//!
//! 为什么需要它：ADR-0008 选了"走系统 synctex CLI"，而那是 **TeX Live 的工具**。⑫ 里程碑的业务
//! 前提是"干净 Windows 机器零预装可用"——只装 Tectonic 时，`synctex.exe` 不存在，正反向定位
//! 全废。Tectonic 只**生成** `.synctex.gz`（`--synctex`），没有查询子命令 ⇒ 查询只能我们自己解。
//!
//! 本模块**只收已解压的文本**（gzip 解压在 infra，见 ADR-0006：core 无 IO、无 IO 依赖）。
//!
//! ## 文件格式（本机实测标定，TeX Live 2026 / Tectonic 0.17 产出的文件同构）
//!
//! ```text
//! SyncTeX Version:1
//! Input:<tag>:<path>          ← tag 1 起；**可以为空**（见下面"空 Input"的坑）
//! ...
//! Output:pdf
//! Magnification:1000          ← 1000 = 1.0
//! Unit:1
//! X Offset:0
//! Y Offset:0
//! Content:
//! {1                          ← 页码 = 1（`{<page>` 开、`}` 闭）
//! [1,7:4736287,45851111:26673152,41114824,0      ← vbox 开：`[<tag>,<line>:<x>,<y>[:<w>[,<h>[,<d>]]]`
//! (1,7:8799519,22018392:22609920,947257,236813   ← hbox 开：`(`
//! h…/v…                       ← 无子节点的 hbox/vbox（同字段）
//! x<tag>,<line>:<x>,<y>       ← 当前位置（无尺寸）
//! k…,<line>:<x>,<y>:<w>       ← kern
//! g<tag>,<line>:<x>,<y>       ← glue
//! !<offset>                   ← 锚点（`synctex edit` 的 Offset 字段用），本模块跳过
//! ) ]                         ← hbox / vbox 闭
//! }
//! ```
//!
//! ## 坐标换算（**逐位标定过**，不是抄文档）
//!
//! 原始值是 TeX 的 **sp**（scaled point）：`PDF 点 = raw / 65781.76`（= 65536 × 72.27/72）。
//! 标定方法：对同一份 `main.synctex.gz`，`synctex view -i "7:0:main.tex"` 给出
//! `x:133.768372 y:334.718781 W:343.711060 H:17.999973`，而文件里对应记录是
//! `(1,7:8799519,22018392:22609920,947257,236813` ⇒
//! `8799519/65781.76 = 133.7684`、`22018392/65781.76 = 334.7188`、`22609920/65781.76 = 343.7111`、
//! `(947257+236813)/65781.76 = 18.0000` —— 四项**逐位吻合**，且 `H = height + depth`。
//! `Unit`/`Magnification`/`X,Y Offset` 按 `raw/65781.76 × mag/1000 + offset` 参与（真实文件里
//! 恒为 1/1000/0，故退化式是被实测覆盖的那一支；带偏移的形态本机没有样本，标注为未实测）。
//!
//! ## 已知坑：**空 `Input:`**
//!
//! 库形态（路径 B，自持 I/O 层）产出的文件里，除主输入外**几乎全是空路径**（实测 141 条里只有 29
//! 条非空，且非空的那些是 `.aux` 等生成物）。原因是引擎经 `input_open_name_with_abspath` 询问
//! 真实路径，而那一层只对"项目根内能找到的文件"给得出路径。后果：反向命中落在空 tag 上 ⇒ 解析
//! 器返回 `None`，调用方按"此处没有对应源码"处理（**不伪造**、不静默给错文件）。

use std::collections::BTreeMap;
use std::path::Path;

use super::model::{SourcePosition, SyncTexPosition};

/// sp → PDF 点的除数（Synctex 的 `SYNCTEX_UNIT_FACTOR`）。
pub const UNIT_FACTOR: f64 = 65781.76;

mod queries;

/// 记录类型（只区分检索用得上的几类；其余一律 [`NodeKind::Other`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// `[` 有子节点的 vbox
    VBoxOpen,
    /// `(` 有子节点的 hbox
    HBoxOpen,
    /// `v` 无子节点的 vbox
    VBox,
    /// `h` 无子节点的 hbox
    HBox,
    /// `k` kern
    Kern,
    /// `g` glue
    Glue,
    /// `$` 数学
    Math,
    /// `x` 当前位置
    Current,
    /// 其它（`f`/`<`/`>` 等，本模块不用）
    Other,
}

/// 一条记录（坐标是文件里的原始 sp）。
#[derive(Debug, Clone, Copy)]
pub struct Node {
    pub kind: NodeKind,
    pub tag: u32,
    pub line: u32,
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    pub d: i64,
}

impl Node {
    /// 该记录是否有**可视尺寸**（`x`/`k`/`g` 这类没有宽高，不适合当"行位置"）。
    fn has_extent(&self) -> bool {
        self.w > 0 && (self.h > 0 || self.d > 0)
    }
}

/// 解析后的 SyncTeX 文档。
#[derive(Debug, Default)]
pub struct SyncTexDoc {
    /// `tag`（1 起）→ 路径；越界/空串留给调用方判断。
    inputs: Vec<String>,
    unit: f64,
    magnification: f64,
    x_offset: f64,
    y_offset: f64,
    /// 页号 → 该页记录（**文件顺序**：就是排版顺序，forward 的"第一个"依据）。
    pages: BTreeMap<u32, Vec<Node>>,
}

impl SyncTexDoc {
    /// 解析已解压的 `.synctex` 文本。**不报错**：解析器对损坏输入尽量多解（与 synctex 自身的容错一致），
    /// 真的一页都没有时 [`Self::is_empty`] 为真，调用方据此报"同步数据缺失/损坏"。
    pub fn parse(text: &str) -> Self {
        let mut doc = SyncTexDoc {
            unit: 1.0,
            magnification: 1000.0,
            ..Default::default()
        };
        let mut page: u32 = 0;
        let mut in_content = false;
        for raw in text.lines() {
            let line = raw.trim_end_matches(['\r', '\n']);
            // ── `Input:` **可能出现在任何位置**（实测：多文件工程 96 条里有 12 条在 `Content:`
            //    之后 —— 文件是**首次被打开时**才登记进 Input 表的）。只在头部读会漏掉**全部章节
            //    源码**，而它们恰恰是用户要跳转的目标：`scripts/synctex-selfcheck.mjs` 对拍时
            //    multifile 只有 1/12 命中，就是这条引起的。
            if let Some(v) = line.strip_prefix("Input:") {
                // `Input:<tag>:<path>`；路径可能含 `:`（Windows 盘符）⇒ 只切第一个冒号。
                if let Some((tag, path)) = v.split_once(':') {
                    if let Ok(tag) = tag.trim().parse::<usize>() {
                        if tag > 0 {
                            if doc.inputs.len() < tag {
                                doc.inputs.resize(tag, String::new());
                            }
                            doc.inputs[tag - 1] = path.to_owned();
                        }
                    }
                }
                continue;
            }
            if !in_content {
                if let Some(v) = line.strip_prefix("Magnification:") {
                    doc.magnification = v.trim().parse().unwrap_or(1000.0);
                    continue;
                }
                if let Some(v) = line.strip_prefix("Unit:") {
                    doc.unit = v.trim().parse().unwrap_or(1.0);
                    continue;
                }
                if let Some(v) = line.strip_prefix("X Offset:") {
                    doc.x_offset = v.trim().parse().unwrap_or(0.0);
                    continue;
                }
                if let Some(v) = line.strip_prefix("Y Offset:") {
                    doc.y_offset = v.trim().parse().unwrap_or(0.0);
                    continue;
                }
                if line == "Content:" {
                    in_content = true;
                }
                continue;
            }
            // ── Content 段 ──
            let first = match line.as_bytes().first() {
                Some(b) => *b,
                None => continue,
            };
            match first {
                b'{' => {
                    page = line[1..].trim().parse().unwrap_or(0);
                    continue;
                }
                b'}' => {
                    page = 0;
                    continue;
                }
                b'!' => continue, // 锚点：`edit` 的 Offset 用，本模块不需要
                _ => {}
            }
            if page == 0 {
                continue; // 不在任何页里（postamble 等）
            }
            let kind = match first {
                b'[' => NodeKind::VBoxOpen,
                b'(' => NodeKind::HBoxOpen,
                b'v' => NodeKind::VBox,
                b'h' => NodeKind::HBox,
                b'k' => NodeKind::Kern,
                b'g' => NodeKind::Glue,
                b'$' => NodeKind::Math,
                b'x' => NodeKind::Current,
                _ => NodeKind::Other,
            };
            if let Some(node) = parse_record(kind, &line[1..]) {
                doc.pages.entry(page).or_default().push(node);
            }
        }
        doc
    }

    pub fn is_empty(&self) -> bool {
        self.pages.values().all(|v| v.is_empty())
    }

    /// 页数（解析出来的，不是 PDF 的页数）。
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// `tag` → 路径（空白串按 `None` 处理：空 Input 是已知的库形态缺陷，不伪造）。
    pub fn input_path(&self, tag: u32) -> Option<&str> {
        let s = self.inputs.get(tag.checked_sub(1)? as usize)?.trim();
        (!s.is_empty()).then_some(s)
    }

}

/// 归一化路径用于比较：反斜杠→正斜杠、去 `./`、小写（Windows 大小写不敏感）。
fn normalize(s: &str) -> String {
    s.replace('\\', "/")
        .replace("/./", "/")
        .to_lowercase()
}

/// 解析 `,<line>:<x>,<y>[:<w>[,<h>[,<d>]]]`（**tag 已由调用方从首字符后切掉**？不——tag 在串首）。
///
/// 形如 `1,7:4736287,45851111:26673152,41114824,0`：`tag,line : x,y : w,h,d`。
fn parse_record(kind: NodeKind, body: &str) -> Option<Node> {
    let (tag_s, rest) = body.split_once(',')?;
    let tag: u32 = tag_s.trim().parse().ok()?;
    let (line_s, rest) = rest.split_once(':')?;
    let line: u32 = line_s.trim().parse().ok()?;
    let mut dims = rest.split(':');
    let xy = dims.next()?;
    let (x_s, y_s) = xy.split_once(',')?;
    let x: i64 = x_s.trim().parse().ok()?;
    let y: i64 = y_s.trim().parse().ok()?;
    let (mut w, mut h, mut d) = (0i64, 0i64, 0i64);
    if let Some(whd) = dims.next() {
        let parts: Vec<&str> = whd.split(',').collect();
        if let Some(v) = parts.first() {
            w = v.trim().parse().unwrap_or(0);
        }
        if let Some(v) = parts.get(1) {
            h = v.trim().parse().unwrap_or(0);
        }
        if let Some(v) = parts.get(2) {
            d = v.trim().parse().unwrap_or(0);
        }
    }
    Some(Node { kind, tag, line, x, y, w, h, d })
}

#[cfg(test)]
mod tests;
