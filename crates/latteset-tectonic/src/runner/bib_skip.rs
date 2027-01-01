//! bib 趟跳过判据与 BibTeX 趟执行（自 runner.rs 逐字外移）。
//!
//! 职责：收集 `.aux` 里 BibTeX 会读的命令、计算 bib 输入签名（命令摘要 + `.bib` 状态）并判定
//! 是否可跳过（缓存 `tmp/<stem>.bibsig`），以及跑一趟 BibTeX 并把它自己的 `.blg` 作为证据。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tectonic_bridge_core::CoreBridgeLauncher;
use tectonic_engine_bibtex::{BibtexEngine, BibtexOutcome};
use tracing::{debug, warn};

use crate::io::SharedCapture;

use super::capture::{capture_bytes, capture_text};

// ---------------------------------------------------------------- bib 跳过（方案 §6.4 ④）

/// BibTeX 实际会读的命令。`.aux` 的其余内容（`\@writefile`、`\setcounter`、`\bibcite`…）它一概不看，
/// 所以签名只覆盖这三条 —— 覆盖多了会把"目录页码变了"误判成"要重跑 bibtex"。
const BIB_COMMANDS: &[&str] = &["\\citation", "\\bibdata", "\\bibstyle"];

/// bib 趟的**跳过判据**缓存：`tmp/<stem>.bibsig`。
///
/// 判据口径对齐 latexmk：`.bbl` 的输入是 ① 各 `.aux` 里的 BibTeX 命令（含 `\@input` 闭包里的
/// `\citation`）② 每个 `\bibdata` 指向的 `.bib` 的当前状态。两者都与产出 `.bbl` 那次一致 ⇒
/// 重跑 bibtex 只会得到同一份 `.bbl`，而它还会**强制多跑一趟排版**（上游 `RerunReason::Bibtex`）。
pub(crate) fn bib_signature_path(tmp_dir: &Path, stem: &str) -> PathBuf {
    tmp_dir.join(format!("{stem}.bibsig"))
}

/// 一次 bib 输入的状态。`commands` 覆盖 ①，`databases` 覆盖 ②。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BibSignature {
    /// `\citation` / `\bibdata` / `\bibstyle` 三条命令的顺序化摘要（含 `\@input` 闭包）。
    pub(crate) commands: u64,
    /// `(相对路径, mtime_ns, size)`，按路径排序 ⇒ 顺序无关。
    pub(crate) databases: Vec<(String, u128, u64)>,
}

impl BibSignature {
    /// 一行一条，制表符分隔。`.bib` 名取**前 n-2 段**，所以名字里含制表符也不会错位。
    pub(crate) fn format(&self) -> String {
        let mut s = format!("v1\ncommands\t{:016x}\n", self.commands);
        for (path, mtime_ns, size) in &self.databases {
            s.push_str(&format!("db\t{path}\t{mtime_ns}\t{size}\n"));
        }
        s
    }

    /// 解析失败一律当"没有缓存"（⇒ 照旧跑 bibtex），不静默跳过。
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != "v1" {
            return None;
        }
        let mut commands = None;
        let mut databases = Vec::new();
        for line in lines {
            let f: Vec<&str> = line.split('\t').collect();
            match f.first() {
                Some(&"commands") if f.len() == 2 => {
                    commands = u64::from_str_radix(f[1], 16).ok();
                }
                Some(&"db") if f.len() >= 4 => {
                    let n = f.len();
                    databases.push((
                        f[1..n - 2].join("\t"),
                        f[n - 2].parse().ok()?,
                        f[n - 1].parse().ok()?,
                    ));
                }
                _ => return None,
            }
        }
        Some(Self { commands: commands?, databases })
    }
}

/// 收集一个 `.aux` **及其 `\@input` 闭包**里 BibTeX 会读的命令（按 BibTeX 的读取顺序）。
///
/// 为什么必须跟闭包：`\bibdata`/`\bibstyle` 在主 aux，而 `\citation` 在**章 aux**（`\include` 分章时
/// 每条 `\cite` 落在自己那章）。只看主 aux 会漏掉"新增一条引用"这件事 —— 那样 `.bbl` 少一条条目，
/// 而排版趟不会报错（只报 `Citation undefined` 警告），属于**静默错误输出**。
fn collect_bib_commands(
    shared: &SharedCapture,
    aux: &str,
    out: &mut Vec<String>,
    seen: &mut std::collections::BTreeSet<String>,
) {
    if !seen.insert(aux.to_owned()) {
        return; // `\@input` 成环时防死循环
    }
    let Some(bytes) = capture_bytes(shared, aux) else {
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let t = line.trim_end();
        if BIB_COMMANDS.iter().any(|c| t.starts_with(c)) {
            out.push(t.to_owned());
        } else if let Some(rest) = t.trim_start().strip_prefix("\\@input{") {
            if let Some(target) = rest.strip_suffix('}') {
                collect_bib_commands(shared, target, out, seen);
            }
        }
    }
}

/// 算出 bib 输入的当前签名；**任何一处判定不出来就返回 `None`**（⇒ 不跳过，宁可多跑一趟）。
///
/// 判不出来的情形都归到这里：`.bib` 不在项目磁盘上（由 bundle 提供、或路径带 kpathsea 展开）、
/// 或者路径指向的是目录。
pub(crate) fn bib_signature(
    shared: &SharedCapture,
    auxes: &[String],
    project_root: &Path,
) -> Option<BibSignature> {
    use std::hash::{Hash, Hasher};
    let mut commands = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for aux in auxes {
        collect_bib_commands(shared, aux, &mut commands, &mut seen);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    commands.hash(&mut h);

    // `\bibdata{a,b}` → `a.bib`、`b.bib`，相对项目根解析（BibTeX 也从那里读）。
    let mut databases = Vec::new();
    for line in commands.iter().filter(|l| l.starts_with("\\bibdata")) {
        let braced = line.split_once('{')?.1.strip_suffix('}')?;
        for name in braced.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let rel = if name.to_ascii_lowercase().ends_with(".bib") {
                name.to_owned()
            } else {
                format!("{name}.bib")
            };
            let md = std::fs::metadata(project_root.join(&rel)).ok()?;
            if !md.is_file() {
                return None;
            }
            let mtime_ns = md
                .modified()
                .ok()?
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()?
                .as_nanos();
            databases.push((rel, mtime_ns, md.len()));
        }
    }
    databases.sort();
    databases.dedup();
    Some(BibSignature { commands: h.finish(), databases })
}

/// 跳过判定（纯函数）：三件事同时成立才跳 —— 缓存存在、签名一致、**每个** aux 的 `.bbl` 都在。
pub(crate) fn bib_pass_skippable(
    fresh: Option<&BibSignature>,
    cached: Option<&BibSignature>,
    all_bbls_present: bool,
) -> bool {
    all_bbls_present && fresh.is_some() && fresh == cached
}

/// 跑一趟 BibTeX，并把它自己的日志（`.blg`）作为**证据**：硬失败时附上尾部。
///
/// 口径（上游 `bibtex_pass_for_one_aux_file`）：`Spotless` 无事、`Warnings` 提示一行、
/// `Errors` **只警告不失败**（缺条目这类很常见，TeX 仍能出产物）；只有引擎硬错才失败。
pub(crate) fn run_bibtex_pass(
    launcher: &mut CoreBridgeLauncher<'_>,
    aux: &str,
    stem: &str,
    shared: &SharedCapture,
) -> Result<(), String> {
    let blg_name = format!("{stem}.blg");
    let mut engine = BibtexEngine::default();
    match engine.process(launcher, aux) {
        Ok(BibtexOutcome::Spotless) => {
            debug!(aux = %aux, "bib 趟：无告警");
            Ok(())
        }
        Ok(BibtexOutcome::Warnings) => {
            warn!(aux = %aux, blg = %capture_text(shared, &blg_name).trim(), "bib 趟有告警（继续）");
            Ok(())
        }
        Ok(BibtexOutcome::Errors) => {
            // 上游同口径：忽略并继续 —— 但把 `.blg` 摊开，不静默。
            warn!(
                aux = %aux,
                blg = %capture_text(shared, &blg_name).trim(),
                "bib 趟报 Errors（按上游口径忽略并继续；引用可能显示为未解析）"
            );
            Ok(())
        }
        Err(e) => {
            let blg = capture_text(shared, &blg_name);
            let tail: String = blg.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
            Err(format!(
                "参考文献处理失败（BibTeX 处理 {aux}）：{e:#}{}",
                if tail.trim().is_empty() { String::new() } else { format!("；.blg 尾部：{tail}") }
            ))
        }
    }
}
