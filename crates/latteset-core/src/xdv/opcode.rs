//! XDV 操作码与载荷长度解析（模块拆分：自 xdv.rs 逐字外移）。
//!
//! 纯字节层：结构标记常量 + `be` + `payload_len` 分派族。`complete_pages` /
//! `synthesize_postamble`（留在 xdv.rs）经 `pub(super)` 复用 `payload_len`。

/// XDV 结构标记。
pub(super) const BOP: u8 = 139;
pub(super) const EOP: u8 = 140;
pub(super) const POST: u8 = 248;
pub(super) const POST_POST: u8 = 249;

/// `define_native_font` 的可选字段位（每个额外占 4 字节）。
const NATIVE_COLORED: u16 = 0x0200;
const NATIVE_EXTEND: u16 = 0x1000;
const NATIVE_SLANT: u16 = 0x2000;
const NATIVE_EMBOLDEN: u16 = 0x4000;

/// 未知 opcode 的哨兵（与"长度 0"区分开）。
pub(super) const UNKNOWN_OP: usize = usize::MAX;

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
pub(super) fn payload_len(buf: &[u8], p: usize) -> Option<usize> {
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
