//! 低层字节扫描助手（模块拆分：自 math.rs 逐字外移——纯 `&[u8]` 逻辑，无自定义类型依赖）。
//!
//! 由 `math_at`/`scan_step`（mod.rs）调用；仅 `pub(super)`，不对外暴露。

/// `%` 之后跳到行尾（不含换行符本身）。
pub(super) fn skip_comment(bytes: &[u8], at: usize) -> usize {
    let mut i = at;
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

/// `\verb` / `\verb*`：跳到配对的定界符之后。定界符缺失或跨行 ⇒ 停在行尾（保守，别吞掉后文）。
pub(super) fn skip_verb(bytes: &[u8], at: usize) -> usize {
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
pub(super) fn read_env_name(bytes: &[u8], at: usize) -> Option<(String, usize)> {
    let open = at + "\\begin{".len();
    let close = bytes[open..].iter().position(|b| *b == b'}')? + open;
    let name = std::str::from_utf8(&bytes[open..close]).ok()?.to_owned();
    Some((name, close + 1))
}

/// TeX 记号规则：`\` + 字母 = 控制字（跳过字母与尾部 `*`）；`\` + 非字母 = 转义符号（跳 2 字节）。
///
/// 这条规则正是 `\\$x$` 与 `\$` 的分水岭：前者 `\\` 是换行 ⇒ 后面的 `$` **是**定界符；
/// 后者是转义美元 ⇒ 不是定界符。
pub(super) fn skip_control(bytes: &[u8], at: usize) -> usize {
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
