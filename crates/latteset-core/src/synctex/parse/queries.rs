//! SyncTeX 正/反向定位与查询方法（模块拆分：自 parse.rs 逐字外移）。
//!
//! `tag_for_file`/`forward_line`/`inverse_point` + 坐标换算助手（`to_points`/`x_pt`/`y_pt`）；
//! 同 crate 内 inherent impl 可分布——方法仍是 `SyncTexDoc` 的 pub 方法，调用方零改动。
//! 私有依赖 `normalize`（mod.rs）经 `use super::normalize;` 引入（子模块对父模块私有项可见）。

use super::normalize;
use super::*;

impl SyncTexDoc {
    /// 原始 sp → PDF 点。
    ///
    /// ⚠ **偏移量也是 raw sp，必须在缩放之前相加**（实测教训）：有的工具链会写
    /// `X Offset:4736287`（= 72 pt），把"点"当偏移加在换算之后会整整错 72 pt。标定见模块头注。
    fn to_points(&self, raw: i64) -> f64 {
        raw as f64 / UNIT_FACTOR * (self.magnification / 1000.0)
    }
    fn x_pt(&self, raw: i64) -> f64 {
        (raw as f64 + self.x_offset) / UNIT_FACTOR * (self.magnification / 1000.0)
    }
    fn y_pt(&self, raw: i64) -> f64 {
        (raw as f64 + self.y_offset) / UNIT_FACTOR * (self.magnification / 1000.0)
    }

    /// 源码文件 → `tag`。先按**归一化全等**，再按**尾部路径段**兜底（synctex 里可能是相对路径、
    /// 正反斜杠混用、带 `./`）。
    pub fn tag_for_file(&self, file: &Path) -> Option<u32> {
        let want = normalize(file.to_string_lossy().as_ref());
        let mut suffix: Option<u32> = None;
        for (i, p) in self.inputs.iter().enumerate() {
            if p.trim().is_empty() {
                continue;
            }
            let have = normalize(p);
            if have == want {
                return Some(i as u32 + 1);
            }
            if suffix.is_none() && (have.ends_with(&want) || want.ends_with(&have)) {
                suffix = Some(i as u32 + 1);
            }
        }
        suffix
    }

    /// **正向**：源码 (tag, line) → PDF 页/坐标。
    ///
    /// 两条规则都是**对着 `synctex view` 标定出来的**（见 `scripts/synctex-selfcheck.mjs` 的对拍）：
    ///
    /// 1. **行匹配不是精确相等**：取**最接近请求行的记录行**（平手取 ≥ 的那条）。
    ///    依据：beamer 夹具里 `\frametitle` 在第 12 行，而该文件的记录**从第 19 行起**，
    ///    `synctex view -i "12:0:main.tex"` 给的仍是第 19 行那个盒子的位置 (10.909, 95.208)。
    ///    只按 `line == 12` 匹配会**一条都找不到**（这正是第一版 0 命中的原因）；
    ///    而"≥ 的最小行"在 beamer 上会把**所有**早期 frame 都送到第 19 行（同一页），
    ///    实测往返跳到位只有 2/10（CLI 7/10）⇒ 改成最接近。
    /// 2. **同一行内优先"有可视尺寸的 hbox"**：`(`/`h`（正文水平材料）> `[`/`v`（版面容器）>
    ///    有宽度的 > 任意。依据：外形 vbox 的 (x,y) 是整块版面的左上角（实测 `x=72, y=697`），
    ///    拿它当"第 N 行的位置"会跳到页面左上角，而 CLI 给的是正文行首。
    ///
    /// 页取升序里最先出现的那页。
    pub fn forward_line(&self, tag: u32, line: u32) -> Option<SyncTexPosition> {
        // ① 定行：取**最接近**请求行的记录行（平手时取 ≥ 的那条）
        let mut want_line: Option<u32> = None;
        let mut best_gap: u32 = u32::MAX;
        for nodes in self.pages.values() {
            for n in nodes {
                if n.tag != tag {
                    continue;
                }
                let gap = n.line.abs_diff(line);
                let better = match want_line {
                    None => true,
                    Some(cur) => gap < best_gap || (gap == best_gap && n.line > cur),
                };
                if better {
                    best_gap = gap;
                    want_line = Some(n.line);
                }
            }
        }
        let want_line = want_line?;

        // ② 在该行的记录里按"hbox > vbox > 有宽度 > 任意"取第一条（文件顺序）
        let mut ring: [Option<(u32, &Node)>; 4] = [None; 4];
        for (page, nodes) in &self.pages {
            for n in nodes {
                if n.tag != tag || n.line != want_line {
                    continue;
                }
                let slot = if matches!(n.kind, NodeKind::HBoxOpen | NodeKind::HBox) && n.has_extent() {
                    0
                } else if matches!(n.kind, NodeKind::VBoxOpen | NodeKind::VBox) && n.has_extent() {
                    1
                } else if n.w > 0 {
                    2
                } else {
                    3
                };
                if ring[slot].is_none() {
                    ring[slot] = Some((*page, n));
                }
            }
            if ring[0].is_some() {
                break; // 页升序 ⇒ 第一个命中的页就是最先出现的
            }
        }
        let (page, n) = ring.into_iter().flatten().next()?;
        Some(SyncTexPosition {
            page,
            x: self.x_pt(n.x) as f32,
            y: self.y_pt(n.y) as f32,
        })
    }

    /// **反向**：PDF (page, x, y) → 源码。
    ///
    /// 规则：在该页所有"有可视尺寸"的记录里找**包含该点**的；包含多个时取**面积最小**的
    /// （最深的盒子 = 最贴近那一处的文本）；都不包含时取**中心最近**的一条（synctex 自己也会
    /// 做邻近回落，否则点空白处就完全没反应）。
    ///
    /// 命中空 `Input` 的 tag ⇒ `None`（不伪造文件）。
    pub fn inverse_point(&self, page: u32, x: f32, y: f32) -> Option<SourcePosition> {
        let nodes = self.pages.get(&page)?;
        let px = x as f64;
        let py = y as f64;
        let mut best: Option<(f64, &Node)> = None;
        let mut nearest: Option<(f64, &Node)> = None;
        for n in nodes {
            if !n.has_extent() || self.input_path(n.tag).is_none() {
                continue;
            }
            let nx = self.x_pt(n.x);
            let ny = self.y_pt(n.y);
            let nw = self.to_points(n.w);
            let nh = self.to_points(n.h);
            let nd = self.to_points(n.d);
            // 纵向：baseline 之下 depth、之上 height（与 synctex 的 `[y-depth, y+height]` 一致）
            let inside = px >= nx && px <= nx + nw && py >= ny - nd && py <= ny + nh;
            if inside {
                let area = nw * (nh + nd);
                if best.as_ref().is_none_or(|(a, _)| area < *a) {
                    best = Some((area, n));
                }
            } else {
                // 邻近回落：用盒子中心到点的距离
                let cx = nx + nw / 2.0;
                let cy = ny + (nh - nd) / 2.0;
                let dist = (cx - px).powi(2) + (cy - py).powi(2);
                if nearest.as_ref().is_none_or(|(d, _)| dist < *d) {
                    nearest = Some((dist, n));
                }
            }
        }
        let n = best.map(|(_, n)| n).or(nearest.map(|(_, n)| n))?;
        Some(SourcePosition {
            file: self.input_path(n.tag)?.into(),
            line: n.line,
            // synctex CLI 实测恒为 -1（未知列）；文件格式里 hbox/vbox 记录不带列号（只有
            // `synctex edit` 的 `Column:` 字段才可能给出），故这里如实给 -1。
            column: -1,
        })
    }
}
