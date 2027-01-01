//! XDV 页索引（roadmap §5.7；docs/archive/research/incremental-edit-x-dvi.md 的机制底座）。
//!
//! 只回答一个问题：**这次编译的每一页，字节内容与上一次是否相同**。
//! 三个用途（B/C/A 三个功能点）：
//! - **B**：页哈希全同 → 不发 `pdf-updated`（跳过预览重载，PDF 逐字节等价）；
//! - **C**：给出"变化页集合"→ 预览只重绘这些页，其余复用 canvas 位图；
//! - **A**：页哈希全同 → 跳过 `xdvipdfmx` 转换，直接复用上一次的 PDF 文件。
//!
//! 设计对照上游 `incdvi.c` 的两阶段结构：这里只做**第一阶段**——只算指令长度、遇 BOP/EOP 记页
//! 边界，不解释指令内容。长度表与 `scripts/xdv-report.mjs`（研究/诊断工具，Node）逐条一致；
//! 那个工具用于产出研究数据，本模块是**产品路径**。
//!
//! **页哈希口径 = V1（2026-09，已知债 #26）**：哈希范围是"`bop` 头去掉尾部 4 B `prev`" + 页体。
//! `prev` 是**上一页 `bop` 的文件偏移**（派生量），任何"前面某页变长"都会让它整体平移，从而把
//! **内容未变的页**也标成"变了"——42 用例矩阵实测：长度类编辑产生 Σ375 页假阳性、raw 精确率
//! 仅 9.64%（改 V1 后假阴性 0、V1 集合 = 渲染真值集合 42/42）。机制、口径定义与量化见
//! `docs/archive/research/page-hash-prev-quant.md`；`scripts/xdv-report.mjs` 仍以 raw 为默认口径（研究工具）。
//!
//! **容错**：末尾截断、未知 opcode → 丢弃该页（前 N 页仍然可用——页包自包含，见 G2 报告 §3.3）。
//! 两个边界判据是 2026-09 修 bug 时确定的，复现它们的行为很重要：
//! ① 消费一条指令前校验 `end <= len`；② 页完整的**唯一**判据是"见到 EOP"。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::types::ENGINE_ID;

/// XDV 结构标记。
const BOP: u8 = 139;
const EOP: u8 = 140;
const POST: u8 = 248;
const POST_POST: u8 = 249;

/// `define_native_font` 的可选字段位（每个额外占 4 字节）。
const NATIVE_COLORED: u16 = 0x0200;
const NATIVE_EXTEND: u16 = 0x1000;
const NATIVE_SLANT: u16 = 0x2000;
const NATIVE_EMBOLDEN: u16 = 0x4000;

/// 未知 opcode 的哨兵（与"长度 0"区分开）。
const UNKNOWN_OP: usize = usize::MAX;

fn be(buf: &[u8], p: usize, n: usize) -> usize {
    let mut v = 0usize;
    for i in 0..n {
        v = (v << 8) | buf[p + i] as usize;
    }
    v
}

/// 单条指令的**载荷长度**（不含 opcode 字节本身）。
///
/// - `None`：数据不足（末尾截断）——调用方应停在下一条指令的起点；
/// - `Some(UNKNOWN_OP)`：未定义的 opcode——调用方丢弃该页；
/// - `Some(len)`：载荷长度。
fn payload_len(buf: &[u8], p: usize) -> Option<usize> {
    let n = buf.len();
    let op = *buf.get(p)?;
    // 定长指令：顺带校验"整条指令落在缓冲区内"（研究工具同款；不校验会让扫描越过末尾）
    let fixed = |len: usize| -> Option<usize> {
        if p + 1 + len > n {
            None
        } else {
            Some(len)
        }
    };
    match op {
        0..=127 => Some(0),                  // set_char_0..127
        128..=131 => fixed((op - 127) as usize), // set1..4
        132 => fixed(8),                     // set_rule
        133..=136 => fixed((op - 132) as usize), // put1..4
        137 => fixed(8),                     // put_rule
        138 => Some(0),                      // nop
        139 => fixed(44),                    // bop：10×i32 counters + i32 prev
        140 => Some(0),                      // eop
        141 | 142 => Some(0),                // push / pop
        143..=146 => fixed((op - 142) as usize), // right1..4
        147 => Some(0),                      // w0
        148..=151 => fixed((op - 147) as usize),
        152 => Some(0),                      // x0
        153..=156 => fixed((op - 152) as usize),
        157..=160 => fixed((op - 156) as usize), // down1..4
        161 => Some(0),                      // y0
        162..=165 => fixed((op - 161) as usize),
        166 => Some(0),                      // z0
        167..=170 => fixed((op - 166) as usize),
        171..=234 => Some(0),                // fnt_num_0..63
        235..=238 => fixed((op - 234) as usize), // fnt1..4
        239..=242 => payload_len_xxx(buf, p, n, op),
        243..=246 => payload_len_fnt_def(buf, p, n, op),
        247 => payload_len_pre(buf, p, n),
        248 => fixed(28),                    // post（定长）
        249 => fixed(9),                     // post_post（4 字节回指 + id + 至少 4 个 0xDF）
        252 => payload_len_native_font(buf, p, n),
        253 => payload_len_set_glyphs(buf, p, n),
        254 => payload_len_set_text_and_glyphs(buf, p, n),
        _ => Some(UNKNOWN_OP),
    }
}

/// `xxx1..4`（opcode 239..=242）：先读 `size_bytes` 字节的长度字段，再按它算整条载荷。
fn payload_len_xxx(buf: &[u8], p: usize, n: usize, op: u8) -> Option<usize> {
    // xxx1..4：先长度再载荷（specials）
    let size_bytes = (op - 238) as usize;
    if p + 1 + size_bytes > n {
        return None;
    }
    let len = be(buf, p + 1, size_bytes);
    let total = size_bytes + len;
    if p + 1 + total > n {
        None
    } else {
        Some(total)
    }
}

/// `fnt_def1..4`（opcode 243..=246）：fontnum + checksum/scale/design + area/name 长度 + 两个字符串。
fn payload_len_fnt_def(buf: &[u8], p: usize, n: usize, op: u8) -> Option<usize> {
    let size_bytes = (op - 242) as usize;
    let q = p + 1 + size_bytes + 12;
    if q + 2 > n {
        return None;
    }
    let area = buf[q] as usize;
    let name = buf[q + 1] as usize;
    let end = q + 2 + area + name;
    if end > n {
        return None;
    }
    Some(end - p - 1)
}

/// `pre`（opcode 247）：version + num + den + mag + k + comment。
fn payload_len_pre(buf: &[u8], p: usize, n: usize) -> Option<usize> {
    if p + 15 > n {
        return None;
    }
    let k = buf[p + 14] as usize;
    let total = 14 + k;
    if p + 1 + total > n {
        None
    } else {
        Some(total)
    }
}

/// `define_native_font`（opcode 252）：font_num + size + flags + nameLen + name + faceIndex（+ 可选字段）。
fn payload_len_native_font(buf: &[u8], p: usize, n: usize) -> Option<usize> {
    if p + 12 > n {
        return None;
    }
    let flags = be(buf, p + 9, 2) as u16;
    let name_len = buf[p + 11] as usize;
    let mut len = 4 + 4 + 2 + 1 + name_len + 4; // font_num + size + flags + nameLen + name + faceIndex
    for f in [NATIVE_COLORED, NATIVE_EXTEND, NATIVE_SLANT, NATIVE_EMBOLDEN] {
        if flags & f != 0 {
            len += 4;
        }
    }
    if p + 1 + len > n {
        None
    } else {
        Some(len)
    }
}

/// `set_glyphs`（opcode 253）：width(i32) + n(u16) + n×x(i32) + n×y(i32) + n×gid(u16)。
fn payload_len_set_glyphs(buf: &[u8], p: usize, n: usize) -> Option<usize> {
    if p + 7 > n {
        return None;
    }
    let cnt = be(buf, p + 5, 2);
    let total = 6 + cnt * 10;
    if p + 1 + total > n {
        None
    } else {
        Some(total)
    }
}

/// `set_text_and_glyphs`（opcode 254）：nChars(u16) + chars + width(i32) + nGlyphs(u16) + x[] + y[] + gid[]。
fn payload_len_set_text_and_glyphs(buf: &[u8], p: usize, n: usize) -> Option<usize> {
    if p + 3 > n {
        return None;
    }
    let n_chars = be(buf, p + 1, 2);
    let q = p + 3 + n_chars * 2;
    if q + 6 > n {
        return None;
    }
    let n_glyphs = be(buf, q + 4, 2);
    let total = q + 6 + n_glyphs * 10 - p - 1;
    if p + 1 + total > n {
        None
    } else {
        Some(total)
    }
}

/// `bop` 头长度：1 opcode + 10×i32 计数器 + i32 `prev`（载荷 44 B，见 `payload_len` 的 `139` 分支）。
const BOP_LEN: usize = 45;
/// `bop` 尾部的 `prev` 字段长度。
///
/// `prev` 是**上一页 `bop` 的文件偏移**（页 1 为 −1），属**派生量**：任何"前面某页变长"都会让它
/// 整体平移，从而把**内容未变的页**也标成"变了"——实测（42 用例矩阵）长度类编辑由此产生
/// Σ375 页假阳性、raw 精确率仅 9.64%。故页哈希口径丢掉这 4 B，**保留** opcode 与 10×i32 计数器
/// （其中 `c0` = `\count0` 页号）。机制、量化与假阴性证据见 `docs/archive/research/page-hash-prev-quant.md`
/// 与 `docs/dev/modules.md` 已知债 #26。
const BOP_PREV_LEN: usize = 4;

/// 单页的哈希（口径 **V1**：`bop` 头去掉 `prev`，其余原样）。
fn hash_page(slice: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    if slice.len() >= BOP_LEN {
        slice[..BOP_LEN - BOP_PREV_LEN].hash(&mut h); // opcode + 计数器
        slice[BOP_LEN..].hash(&mut h); // 页体（含结尾的 EOP）
    } else {
        // 正常路径不可达（调用点已校验 `p + 45 <= len`）；真出现结构异常时按整段算，方向保守。
        slice.hash(&mut h);
    }
    h.finish()
}

/// 一页在文件里的字节范围：`bop` 起点 → `eop` **之后**的下一个字节。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSpan {
    pub bop: usize,
    pub end: usize,
}

/// 走一遍 XDV，给出**完整页**的范围（容错规则与 [`page_hashes`] 完全同一套）。
///
/// 存在的意义是"页边界只有一份实现"：`page_hashes`（B/C/A 三个功能点）与
/// [`synthesize_postamble`]（流式出图，roadmap ㉞）都必须认同"哪几页是完整的"——
/// 两处各写一份必然漂移，而漂移的后果是"能算哈希的页"与"能拿去出图的页"对不上号。
pub fn complete_pages(bytes: &[u8]) -> Vec<PageSpan> {
    let mut out = Vec::new();
    let mut p = 0usize;
    // 1) 前导：pre（可选；容忍缺失，与工具一致）
    if bytes.first() == Some(&247) {
        match payload_len(bytes, 0) {
            Some(len) if len != UNKNOWN_OP => p = 1 + len,
            _ => return out, // 前导不完整 → 没有完整页
        }
    }
    // 2) 逐页
    while p < bytes.len() {
        let op = bytes[p];
        if op == POST || op == POST_POST {
            break;
        }
        if op == 0xdf || op == 0 {
            p += 1; // 页间填充
            continue;
        }
        // 页**前**的字体定义：真实 XeTeX 的 XDV 是"首次用到某字体就在当前页里写"，所以顶层一般
        // 不该出现；但换引擎/换实现后可能变（Tectonic 的 XDV 没逐个核过）⇒ 容忍它、跳过继续找页，
        // 而不是把整份前缀判成损坏（代价是"页数变少"，那会让合成件缺页）。
        if FONT_DEF_OPS.contains(&op) || op == NATIVE_FONT_OP {
            match payload_len(bytes, p) {
                Some(len) if len != UNKNOWN_OP => {
                    p += 1 + len;
                    continue;
                }
                _ => break,
            }
        }
        if op != BOP {
            break; // 结构损坏：保留已解出的页
        }
        let bop = p;
        if p + BOP_LEN > bytes.len() {
            break;
        }
        p += BOP_LEN;
        let mut saw_eop = false;
        while p < bytes.len() {
            let o = bytes[p];
            if o == EOP {
                p += 1;
                saw_eop = true;
                break;
            }
            match payload_len(bytes, p) {
                None => break,             // 截断：停在这条指令的起点
                Some(UNKNOWN_OP) => break, // 未知 opcode：丢弃该页
                Some(len) => p += 1 + len,
            }
        }
        // 页完整的唯一判据：见到 EOP（"恰好扫到缓冲区末尾"不算）
        if !saw_eop {
            break;
        }
        out.push(PageSpan { bop, end: p });
    }
    out
}

/// 每页的字节哈希，顺序即页号（下标 +1 = 页号）。
///
/// 返回 `Vec::new()` 表示**没有可用的页信息**（文件缺失/不是 XDV/首屏就损坏）——调用方
/// 必须把这当作"无法判定"（前端保守地全量刷新），而不是"零页"。
pub fn page_hashes(bytes: &[u8]) -> Vec<u64> {
    complete_pages(bytes)
        .iter()
        .map(|s| hash_page(&bytes[s.bop..s.end]))
        .collect()
}

/// `post` 头：opcode + 28 B 定长载荷。
const POST_LEN: usize = 29;
/// `post_post` 的固定部分：opcode + i32 回指指针 + 1 B id（**XDV 的 id 是 1 字节**，见实测）。
const POST_POST_LEN: usize = 6;
/// XDV 的 `post_post` id。
const XDV_ID: u8 = 7;
/// 合成的 `post` 头之后紧跟的字体定义 opcode（`fnt_def1..4` 与 `define_native_font`）。
///
/// **两类都要收**（实测踩过）：只收 `define_native_font`(252) 时 xdvipdfmx 会报
/// `Tried to select a font that hasn't been defined`。
const FONT_DEF_OPS: std::ops::RangeInclusive<u8> = 243..=246;
const NATIVE_FONT_OP: u8 = 252;

/// 合成结果：缝好的**完整 XDV** + 它包含的页数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialXdv {
    pub bytes: Vec<u8>,
    pub pages: usize,
}

/// 把「页前缀」缝成一份**看起来完整**的 XDV（补 postamble），交给 xdvipdfmx 出**部分 PDF**。
///
/// 用途（roadmap ㉞「流式出图」）：编译期只有前缀，而 `xdvipdfmx`（外部与库内同一套 C）
/// 要求文件含 postamble —— 补上之后就能"边编边出图"。整条路的成本与实测（合成 9–12 ms、
/// 进程内转换 92–131 ms/次、页数全对）见 `docs/archive/research/dvi-preview-feasibility.md` §10。
///
/// 三条规则都是当年实测踩出来的（Node 原型 `scripts/xdv-partial.mjs` 同款）：
/// 1. **顺序 = `post` 头 → 字体定义 → `post_post`**。写成"字体定义在 post 之前"会被
///    xdvipdfmx 判成 `Tried to select a font that hasn't been defined`；
/// 2. `last_bop` = 最后一页的 `bop` 偏移，`t` = 页数；
/// 3. `post_post` 的指针指**本文件里**的 `post` 偏移、id 是 1 字节，尾部补 `0xDF` 到 4 字节
///    对齐（至少 4 个）。
///
/// `num`/`den`/`mag` 从 `pre` 抄（DVI 规范里两处都有）；`l`/`u`/`s`（最大高/宽/栈深）是
/// **提示量**、不参与寻页，置 0（实测转换结果与逐字段复制整份 post 时一致）。
///
/// 返回 `None`：**没有 `pre`、或一页完整页都没有**。调用方必须把它当"无法判定"——
/// 不要拿空前缀去造一份空 PDF（那会让前端显示一份 0 页的文档）。
pub fn synthesize_postamble(prefix: &[u8]) -> Option<PartialXdv> {
    // pre 必须存在：num/den/mag 只能从它抄（布局见 `payload_len` 的 247 分支）
    if prefix.first() != Some(&247) {
        return None;
    }
    match payload_len(prefix, 0) {
        Some(len) if len != UNKNOWN_OP => {}
        _ => return None, // 前导不完整
    }
    let pages = complete_pages(prefix);
    let last = *pages.last()?;
    // 只取到最后一页的 eop：后面的半页/填充不属于产物
    let body = &prefix[..last.end];

    // 字体定义（收整条指令的原始字节，原样搬到 post 头之后）
    let mut fonts: Vec<&[u8]> = Vec::new();
    let mut p = 0usize;
    while p < body.len() {
        let op = body[p];
        let Some(len) = payload_len(body, p) else { break };
        if len == UNKNOWN_OP {
            break;
        }
        if FONT_DEF_OPS.contains(&op) || op == NATIVE_FONT_OP {
            fonts.push(&body[p..p + 1 + len]);
        }
        p += 1 + len;
    }

    let font_bytes: usize = fonts.iter().map(|f| f.len()).sum();
    // `post` 紧跟在最后一页之后：**字体定义在它后面**（顺序 = body → post 头 → 字体 → post_post）。
    // 这里踩过一次：写成 `body.len() + font_bytes` 会让 post_post 的回指指针落到字体区中间，
    // xdvipdfmx 直接判 `Something is wrong. Are you sure this is a DVI file?`。
    let post_at = body.len();
    let mut out = Vec::with_capacity(post_at + POST_LEN + font_bytes + POST_POST_LEN + 8);
    out.extend_from_slice(body);

    let mut post = [0u8; POST_LEN];
    post[0] = POST;
    post[1..5].copy_from_slice(&(last.bop as i32).to_be_bytes()); // last_bop
    post[5..9].copy_from_slice(&prefix[2..6]); // num（pre：version 1 B 之后）
    post[9..13].copy_from_slice(&prefix[6..10]); // den
    post[13..17].copy_from_slice(&prefix[10..14]); // mag
    // l/u/s 留 0；t = 页数
    post[27..29].copy_from_slice(&(pages.len() as i16).to_be_bytes());
    out.extend_from_slice(&post);

    for f in &fonts {
        out.extend_from_slice(f);
    }

    out.push(POST_POST);
    out.extend_from_slice(&(post_at as i32).to_be_bytes());
    out.push(XDV_ID);
    // 尾部 0xDF：至少 4 个，且补到 4 字节对齐（与真实文件的收尾一致）
    let mut pad = 4usize;
    while (out.len() + pad) % 4 != 0 {
        pad += 1;
    }
    out.extend(std::iter::repeat(0xdf).take(pad));

    Some(PartialXdv { bytes: out, pages: pages.len() })
}

/// 比较两轮的页哈希，给出**变化页号**（1-based）。
///
/// 语义（调用方依赖这三条，别改）：
/// - `prev` 为 `None` 或与 `cur` 页数不同 → 视为**全部变化**（含"首次编译"与"页数变了"）；
/// - `cur` 为空 → 表示**无法判定**（XDV 缺失/损坏）：这里返回空表，调用方应以 `pages == 0`
///   作为"未知"信号让前端全量刷新（**不要**在这里伪造页号——伪造会把"未知"和"零页变化"混淆）；
/// - 其余情况逐页比对，返回内容变了的下标 +1。
pub fn changed_pages(prev: Option<&[u64]>, cur: &[u64]) -> Vec<u32> {
    match prev {
        Some(p) if !cur.is_empty() && p.len() == cur.len() => cur
            .iter()
            .enumerate()
            .filter(|(i, h)| p.get(*i) != Some(*h))
            .map(|(i, _)| i as u32 + 1)
            .collect(),
        _ => (1..=cur.len() as u32).collect(),
    }
}

/// 页哈希缓存的**口径版本**（写进文件首行；读侧不匹配即当"无法判定"）。
///
/// 2026-09 页哈希口径改为 **V1**（`bop` 头去掉 4 B `prev`，见
/// `docs/archive/research/page-hash-prev-quant.md` 与 `docs/dev/modules.md` 已知债 #26）：老缓存里存的是 raw
/// 口径哈希，与新口径逐页都不相等。这里用**首行标记**把两者一次性区分开——老文件首行是 16 进制
/// 哈希，读侧取不到 `v1` ⇒ `None` ⇒ 只退化**一轮**（该轮多转换一次 + 视窗全量重绘，随后写回新格式
/// 即自愈），**不会**被误判成"逐页相同"。反向（回滚老二进制读新文件）同样只退化一轮。
///
/// **口径只此一处定义**（2026-09 从 `latteset-infra` 提到 core）：唯一 runner
/// `latteset-tectonic` 用它（按 ADR-0012 **不依赖 infra**）。
/// 漏写标记的代价是"永远首轮"，A 面每轮白跑 0.65–0.94 s，所以不允许两处各写一份。
pub const PAGES_CACHE_VERSION: &str = "v1";

/// 页哈希缓存文件路径：`<tmp>/<stem>.tectonic.pages`。
///
/// 引擎段取自 [`ENGINE_ID`]（ADR-0015 之后恒为 `tectonic`）。**文件名不改**：库内嵌形态的 A 闸门
/// 基线就落在这个路径上，改名会让已有用户的基线全部失效（首轮退化成全量重绘 + 一次多余转换）。
pub fn pages_cache_path(tmp_dir: &Path, stem: &str) -> PathBuf {
    tmp_dir.join(format!("{stem}.{ENGINE_ID}.pages"))
}

/// 解析页哈希缓存文本。
///
/// **首行必须是** [`PAGES_CACHE_VERSION`]；老格式（首行直接是 16 进制哈希）与任何截断/损坏都当
/// `None` = **无法判定** → 不做任何"跳过"优化（保守，只多转换一轮）。
pub fn parse_pages_cache(text: &str) -> Option<Vec<u64>> {
    let mut lines = text.lines();
    if lines.next()?.trim() != PAGES_CACHE_VERSION {
        return None;
    }
    let mut out = Vec::new();
    for line in lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        out.push(u64::from_str_radix(t, 16).ok()?);
    }
    (!out.is_empty()).then_some(out)
}

/// 生成页哈希缓存文本（首行口径标记，其后每页一行 `{h:016x}`）。
///
/// 空表 ⇒ `None`：**不写缓存**，免得把"无法判定"当成"零页"带给下一轮。
pub fn format_pages_cache(hashes: &[u64]) -> Option<String> {
    if hashes.is_empty() {
        return None;
    }
    let mut body = String::with_capacity(PAGES_CACHE_VERSION.len() + 1 + hashes.len() * 17);
    body.push_str(PAGES_CACHE_VERSION);
    body.push('\n');
    for h in hashes {
        body.push_str(&format!("{h:016x}\n"));
    }
    Some(body)
}

#[cfg(test)]
mod tests;
