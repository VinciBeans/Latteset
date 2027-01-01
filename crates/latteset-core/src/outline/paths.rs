//! 路径归一与解析（模块拆分：自 [`outline`](../outline.rs) 逐字外移）。
//!
//! 等效前端 `project.ts::normalizePath` / `resolveInclude`：盘符判定、折叠斜杠/剥 `.`/合并 `..`、
//! `\include`/`\input` 候选解析（项目根相对优先、回退当前文件目录、补扩展名）。
//! 自包含（仅依赖 std 前奏，无外部导入）。

// ---------------------------------------------------------------- 路径归一（等效 normalizePath）

fn is_drive_abs(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/'
}

fn is_drive_head(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// 归一化文件路径：折叠连续斜杠、剥 `.`、合并 `..`。
/// 与前端 `project.ts::normalizePath` 行为一致（含**不**转换反斜杠、绝对路径下越界 `..` 丢弃、
/// `C:` 盘符段保留、根绝对路径补 `/`）。
pub fn normalize_path(p: &str) -> String {
    let abs = p.starts_with('/') || is_drive_abs(p);
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            match out.last().copied() {
                Some(prev) => {
                    if prev != ".." && !is_drive_head(prev) {
                        out.pop();
                    } else if !abs && prev != ".." {
                        out.push(seg);
                    }
                    // 绝对路径/上一段为 `..`/盘符段 → 丢弃该 `..`
                }
                None => {
                    if !abs {
                        out.push(seg);
                    }
                }
            }
            continue;
        }
        out.push(seg);
    }
    if abs {
        let head = out.first().copied().unwrap_or("");
        if is_drive_head(head) {
            if out.len() > 1 {
                format!("{}/{}", head, out[1..].join("/"))
            } else {
                format!("{head}/")
            }
        } else {
            format!("/{}", out.join("/"))
        }
    } else {
        out.join("/")
    }
}

/// 目录段：等效旧实现 `dirOf`（按 `/` 切分）。
fn dir_of(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => p[..i].to_string(),
        None => p.to_string(),
    }
}

/// 拼接两段路径（b 剥一次前导 `./`；a 的 `\` 转 `/`）后归一化。
pub fn join_path(a: &str, b: &str) -> String {
    let a = a.replace('\\', "/");
    let b = b.replace('\\', "/");
    let b = b.strip_prefix("./").unwrap_or(&b);
    normalize_path(&format!("{a}/{b}"))
}

/// `\include`/`\input` 参数 → 候选绝对 .tex 路径（等效 `resolveInclude`）：
/// TeX `\input` 相对**项目根**解析，故根相对优先；再回退当前文件目录。
/// 无扩展名（最后一段无 `\.[A-Za-z0-9]+`）则补 `.tex`。
pub fn resolve_include(raw: &str, from_file: &str, project_root: &str) -> Vec<String> {
    let mut rel = raw.replace('\\', "/");
    if let Some(s) = rel.strip_prefix("./") {
        rel = s.to_string();
    }
    if !has_extension(&rel) {
        rel.push_str(".tex");
    }
    let root = project_root.replace('\\', "/");
    let mut cands: Vec<String> = Vec::new();
    let root_rel = join_path(&root, &rel);
    if !root_rel.is_empty() {
        cands.push(root_rel);
    }
    let file_rel = join_path(&dir_of(from_file), &rel);
    if !file_rel.is_empty() && !cands.contains(&file_rel) {
        cands.push(file_rel);
    }
    cands
}

fn has_extension(rel: &str) -> bool {
    let seg = rel.rsplit('/').next().unwrap_or("");
    match seg.rfind('.') {
        Some(i) => i + 1 < seg.len() && seg[i + 1..].chars().all(|c| c.is_ascii_alphanumeric()),
        None => false,
    }
}
