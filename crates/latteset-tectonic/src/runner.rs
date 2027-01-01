//! `TectonicLibRunner`：内嵌（**库形态**）[`CompileRunner`] trait 的唯一实现（子进程档 `LatexmkRunner` 已随阶段②删除）。
//!
//! 调用序列 = 方案 §3.4 的路径 B 九步（逐步对应见 `run_engines` 里的注释）：
//! 自持输出层 → `MinimalDriver` → `CoreBridgeLauncher` → `TexEngine` / `XdvipdfmxEngine`
//! （+ 条件档的 `XdvParser`）。
//!
//! **与子进程档的已知差异（必须一起读，别只看成功路径）**：
//! 1. **没有进程可树杀 → 协作式中止**（t24 / V-06）：取消置位后，我们的 `IoProvider` 在
//!    **下一个 I/O 回调**处返回错误（[`crate::io::CANCEL_MESSAGE`]），引擎随即中止该趟
//!    ——不再是"放弃等待、引擎跑完当前趟"。**中止延迟的上界 = 一次输出写 / 输入打开回调的间隔**
//!    （实测数字 `[未测到]`：本机没有可用 bundle，跑不了真编；补测前提同 P0/t10）。
//! 2. **页哈希已支持**（2026-09-15，任务 3）：XDV 就在捕获表里，喂
//!    [`latteset_core::xdv::page_hashes`] —— 与子进程档同一函数 ⇒ 页哈希**逐页可比**，
//!    A/B/C 三个功能点在库形态档同样成立（A 只对 Quick，见 ⑥ 段）。
//! 3. **`.log` 落盘**：靠本层把输出镜像到 `tmp/`（≡ 子进程档的 `--keep-logs`）。
//! 4. **超时不重试、失败不回退**（D1/㉕ 同口径）：库形态失败**不**自动切回子进程。
//! 5. **bib 趟已支持，且输入未变时跳过**（2026-09-15 收口 V-03）：`.aux` 出现 `\bibdata` 时跑
//!    `BibtexEngine` 并**重跑一趟 TeX**（上游 `default_pass` 同序）⇒ `\bibliography{...}` + `.bib`
//!    的文档引用会解析成编号、参考文献表会印出来。**输入没变就跳过**那条路见
//!    [`bib_signature`]：bibtex 的输出只取决于引用集合与 `.bib` 状态，两者与产出 `.bbl` 那次一致时
//!    重跑只会得到同一份 `.bbl`，却会连带多跑一趟排版。**biber 仍不支持**（biblatex 需要外部 `biber`，
//!    而本引擎不运行外部工具）：检出 `<stem>.run.xml` 里的 `<binary>biber</binary>` 时显式 `warn!`，
//!    见 [`crate::BIBER_PASS_MISSING_NOTE`]。
//! 6. **收敛判定**（t24 / V-04，2026-09-15 扩到编辑触发档）：重跑循环比较 rerun 相关中间产物，
//!    稳定即算收敛 ⇒ `CompileOutcome.kind` 报 [`CompileKind::Full`]，否则退回
//!    [`CompileKind::Quick`]（先前固定报 `Full` 是错的：那会让 ㉘ 的"引用待更新"/`draft` 语义失效）。
//!    **`Quick` 请求同样走这条判定**，只是多一道预算闸门（`QUICK_CONVERGENCE_BUDGET`）：
//!    预算内收敛就按实际结果报 `Full`（编辑后直接是正确结果），超预算则停在草稿态、交给空闲收敛。
//!    详见 [`crate::CONVERGENCE_SUPPORTED`]。
//! 7. **PDF 落盘是原子替换**（t24 / V-05）：`{stem}.pdf.tmp` → `rename` 覆盖（失败清理临时文件、
//!    旧 PDF 不被截断）；与原 infra 子进程 runner（已删除）同口径。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use latteset_core::log_parser::{
    DiagnosisKind, MessageKind, TimeoutEvidence, diagnose, diagnose_timeout, pages_typeset,
    parse_log, source_release_hint,
};
use latteset_core::project::FileSystem;
use latteset_core::scheduler::{CompileProgress, CompileRunner, NoProgress};
use latteset_core::types::{CompileKind, CompileOutcome, CompileRequest, ErrorEntry, ErrorKind};
use tectonic_bridge_core::{CoreBridgeLauncher, MinimalDriver};
use tectonic_bundles::Bundle;
use tectonic_engine_bibtex::{BibtexEngine, BibtexOutcome};
use tectonic_engine_xdvipdfmx::XdvipdfmxEngine;
use tectonic_engine_xetex::{TexEngine, TexOutcome};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::bundle::{BundleSource, bundle_digest, open_bundle};
use crate::io::{SharedCapture, TectonicIo, new_capture};
use crate::status::ProgressStatus;

/// 中间产物目录（与子进程档 `-o tmp` 一致）。
const OUT_DIR: &str = "tmp";

/// 库形态 runner。
pub struct TectonicLibRunner {
    pub fs: Arc<dyn FileSystem>,
    pub progress: Arc<dyn CompileProgress>,
    /// bundle 来源（默认兜底地址；本地 bundle 走 `BundleSource::Explicit`）。
    pub bundle: BundleSource,
    /// 产品缓存目录：`<cache>/bundles` 与 `<cache>/formats` 的父目录。
    /// **必须显式注入**（方案 §5.2 硬约束：format 默认落项目目录 ⇒ 不注入就会往用户项目扔 `.fmt`）。
    pub cache_dir: Option<PathBuf>,
    /// 只读缓存（等价子进程档的 `-C`；冷缓存会被上游拒绝 ⇒ 默认 false）。
    pub only_cached: bool,
}

impl TectonicLibRunner {
    pub fn new(fs: Arc<dyn FileSystem>, progress: Arc<dyn CompileProgress>) -> Self {
        Self {
            fs,
            progress,
            bundle: BundleSource::Default,
            cache_dir: None,
            only_cached: false,
        }
    }

    pub fn with_bundle(mut self, bundle: BundleSource) -> Self {
        self.bundle = bundle;
        self
    }

    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = Some(dir.into());
        self
    }

    pub fn with_only_cached(mut self, only_cached: bool) -> Self {
        self.only_cached = only_cached;
        self
    }
}

/// 根文件相对项目根的名字（posix 分隔）。
fn input_name(root_file: &Path, project_root: &Path) -> String {
    root_file
        .strip_prefix(project_root)
        .unwrap_or(root_file)
        .to_string_lossy()
        .replace('\\', "/")
}

fn root_stem(root_file: &Path) -> String {
    root_file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "main".to_owned())
}

/// `.log` 文本 → 错误条目（终态含警告，诊断走 core 的 `diagnose`）。
/// 库形态的日志来自**我们 I/O 层捕获的 `<stem>.log`**。
fn entries_from_log(text: &str, warnings: bool) -> Vec<ErrorEntry> {
    parse_log(text)
        .into_iter()
        .filter(|m| warnings || m.kind == MessageKind::Error)
        .map(|m| ErrorEntry {
            message: m.message.clone(),
            file: m.file.clone(),
            line: m.line,
            kind: ErrorKind::ContentError,
            diagnosis: diagnose(&m),
        })
        .collect()
}

/// 引擎状态环的尾部（失败时补一行证据，与 IoError 分支同口径）。
fn log_tail(log_ring: &Arc<Mutex<Vec<String>>>) -> String {
    let ring = log_ring.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let tail: Vec<String> = ring.iter().rev().take(5).cloned().collect();
    if tail.is_empty() {
        String::new()
    } else {
        format!("；引擎状态尾部：{}", tail.join(" | "))
    }
}

/// 捕获表里 XDV 的**已完成页数**（页进度事件的产端，D3③）。
///
/// 内嵌形态没有子进程 stdout 可扫 `[N]`（那是子进程形态的页标记通道），但捕获表里的
/// `<stem>.xdv` 就是**权威页表**：`core::xdv::complete_pages` 直接在字节流上切完整页。
/// 每趟排版收尾调一次（O(XDV 字节)，与一次页哈希同量级），数值变大才发事件。
fn captured_pages(shared: &SharedCapture, xdv_name: &str) -> u32 {
    let bytes = capture_bytes(shared, xdv_name).unwrap_or_default();
    latteset_core::xdv::complete_pages(&bytes).len().try_into().unwrap_or(u32::MAX)
}


/// 重跑上限（上游 `DEFAULT_MAX_TEX_PASSES = 6`）：防"每趟都在变"的文档把编译拖死。
const MAX_TEX_PASSES: usize = 6;

/// **编辑触发档的收敛预算**（2026-09-15）：把「草稿」从固定档变成**判定结果**。
///
/// 编辑触发的请求原先无条件单趟即停（"引用/目录落后一趟"就是草稿的语义，由 ㉘ 的
/// 「引用待更新」+ 空闲收敛兜底）。库形态里这个前提不成立：重跑循环与中间产物指纹本来就在，
/// 而"这一趟到底落没落后"是**可判定**的 ⇒ 让它在预算内自己跑到稳定，收敛就报 `Full`。
/// 前端 `draft` 取自**实际**强度（`scheduler/actor.rs` 终态按 `outcome.kind` 报）⇒ 不亮提示，
/// 且 `useIdleConvergence` 只看 `draft` ⇒ 也不会再排一次多余的 Full。
///
/// 预算取 2000 ms **与前端空闲收敛的 `DELAY_MS` 同值**：编辑触发档只要能在"那 2 s 等待"之内
/// 收敛，就严格优于"先给落后档、等 2 s 再补一趟"。超预算（或第 1 趟本身就慢，见
/// [`QUICK_FIRST_PASS_MAX`]）⇒ 停在草稿态，行为与今天完全一致。
const QUICK_CONVERGENCE_BUDGET: Duration = Duration::from_millis(2000);

/// 编辑触发档最多跑几趟（`Full` 的上限仍是 [`MAX_TEX_PASSES`]）。
/// 取 3 的依据：实测冷启收敛档最坏就是 3 趟（`cite` 夹具 954 ms），再多就该交给空闲收敛。
const QUICK_MAX_PASSES: usize = 3;

/// 编辑触发档"继续追收敛"的**额外前提：第 1 趟本身要够快**（= [`QUICK_CONVERGENCE_BUDGET`] 的一半，
/// 关系由单测钉住 —— `Duration` 的除法不是 const fn，这里只能写字面量）。
///
/// 为什么不能只看总预算：预算是**跑完一趟之后**才检查的。实测反例（125 页 / 462 KB 夹具，
/// 2026-09-15）：一趟 1.7 s，`elapsed < 预算` 成立 ⇒ 又跑了一趟，两次共 **3846 ms**，而中间产物
/// 仍在变 ⇒ 最终还是 `Quick`（草稿态）。也就是说只看总预算时，大文档要**白付一趟**才能回到原行为。
///
/// 所以文档一旦"一趟就接近预算"，就停在草稿态（与 ㉘ 原样一致），正确性交给空闲收敛去追。
/// 1 s 的取舍：一趟 ≤1 s 的文档，"编辑触发档自己收敛"（1–3 趟、≤2 s）严格快于
/// "草稿 + 2 s 等待 + 再补一趟"；一趟 >1 s 的文档，多跑一趟的代价已经吃掉全部好处。
const QUICK_FIRST_PASS_MAX: Duration = Duration::from_millis(1000);

/// 超时后给协作式取消的**收尾等待**：置标志 → 引擎在下一个 I/O 回调处中止 → `.log`/状态环
/// 才完整。超过这个上界就不再等（引擎可能卡在 C 侧一段长计算里，那正是需要如实报告的情形）。
const TIMEOUT_CANCEL_GRACE: Duration = Duration::from_millis(1500);

/// 编辑触发档还能不能再跑一趟（纯函数：单测直接打边界）。
///
/// `passes` 是**已经跑完**的趟数（≥1），`first_pass` 是第 1 趟的墙钟，`loop_elapsed` 从排版循环
/// 开始计时（不含 format 趟 —— 冷缓存生成 `.fmt` 的开销不该吃掉编辑触发档的额度）。
fn quick_pass_allowed(passes: usize, first_pass: Duration, loop_elapsed: Duration) -> bool {
    passes < QUICK_MAX_PASSES
        && first_pass < QUICK_FIRST_PASS_MAX
        && loop_elapsed < QUICK_CONVERGENCE_BUDGET
}

/// 快照 rerun 相关中间产物的内容摘要（名字 → 摘要）。两趟之间比较它决定要不要再跑。
///
/// 覆盖哪些后缀见 [`crate::RERUN_EXTENSIONS`]（那张表同时决定"哪些 `tmp/` 副本可以当输入"）。
fn rerun_snapshot(shared: &SharedCapture) -> std::collections::BTreeMap<String, u64> {
    use std::hash::{Hash, Hasher};
    let c = shared.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::collections::BTreeMap::new();
    for (name, data) in c.files.iter() {
        if crate::RERUN_EXTENSIONS.iter().any(|ext| name.ends_with(ext)) {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            data.hash(&mut h);
            out.insert(name.clone(), h.finish());
        }
    }
    out
}

/// 把**上一趟留在 `tmp/` 的中间产物预热进内存层**。
///
/// 为什么需要：重跑判据是"这一趟写出来的 vs 这一趟开始前已有的"，而"开始前已有的"如果不含
/// `tmp/` 里的上一趟副本，就永远是空的 ⇒ **每次编译都必跑 2 趟**（实测：清 tmp 后 2 趟、
/// 不清也是 2 趟）。预热之后，重复编译一份**已经收敛**的文档只需 1 趟。
///
/// 与 [`TectonicIo::disk_path`] 的 `tmp/` 兜底是同一件事的两面：那个让引擎读得到，
/// 这个让重跑判据看得见。两处都用 [`crate::RERUN_EXTENSIONS`]，不会漂移。
///
/// **必须递归**：`\include` 分章时子目录里也有要回读的中间产物（`chapters/chNN.aux`），
/// 只看 `tmp/` 顶层会让它们每趟都算"新出现" ⇒ 多文件档永远收敛不了（实测：28 页 8 章档
/// 去掉递归后每轮都稳定多跑一趟排版）。键要用引擎的**相对名**（正斜杠），
/// 否则 `chapters\ch01.aux` 与引擎写的 `chapters/ch01.aux` 对不上、预热等于没做。
fn seed_previous_intermediates(shared: &SharedCapture, tmp_dir: &Path) {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let mut stack = vec![tmp_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue; // 首次编译没有 tmp/，正常
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Ok(rel) = path.strip_prefix(tmp_dir) else {
                continue;
            };
            let name = rel.to_string_lossy().replace('\\', "/");
            if crate::RERUN_EXTENSIONS.iter().any(|ext| name.ends_with(ext)) {
                found.push((name, path));
            }
        }
    }
    // 读盘在锁外做完再入库：捕获表的锁在编译期是热的，不该抱着它做 IO。
    let mut c = shared.lock().unwrap_or_else(|e| e.into_inner());
    for (name, path) in found {
        if let Ok(bytes) = std::fs::read(&path) {
            c.files.insert(name, bytes);
        }
    }
}

/// 捕获表里某个输出已写的字节数。
fn capture_len(shared: &SharedCapture, name: &str) -> usize {
    shared.lock().unwrap_or_else(|e| e.into_inner()).files.get(name).map_or(0, Vec::len)
}

/// PDF 产物身份（大小 + mtime 纳秒）：证明"磁盘上的 `<stem>.pdf` 仍是我们上次写出的那一份"。
///
/// 为什么需要它（D-L4b）：A 闸门原来只对 Quick 生效，Full 一定重跑转换（"完整刷新一遍"）。
/// 产品已批准 Full 在**页哈希全同**时也跳过转换；但"页哈希相同"只证明排版结果没变，**不证明**
/// 项目根那个 PDF 还是我们产出的 —— 用户可能手改/替换过它。所以再加一道磁盘身份判据：
/// 上次转换成功后把 PDF 的 `(len, mtime)` 记进 `tmp/<stem>.tectonic.pdfid`；下次只有当磁盘
/// PDF 的身份与记录一致（未被手改/替换/删除）才复用。缺记录（老项目/清过 tmp）⇒ 保守转换一次。
///
/// **已知限制（T22 B4，已接受）**：判据是 `(len, mtime_ns)`，不哈希 PDF 内容。若有人手工改 PDF
/// 且**同时**伪造出完全相同长度与 mtime（常规编辑/复制/另存都会改 mtime），则检测不到、会错误复用。
/// 这是需要刻意伪造的低风险场景；不引入整份 PDF 哈希是为了不给每次 Full 复用加一次 O(PDF) 读 + 哈希。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PdfIdentity {
    len: u64,
    mtime_ns: u128,
}

/// 取磁盘文件的产物身份；文件不存在/不是文件/时间戳不可读 ⇒ `None`（= 不能证明可复用）。
fn pdf_identity(path: &Path) -> Option<PdfIdentity> {
    let md = std::fs::metadata(path).ok()?;
    if !md.is_file() {
        return None;
    }
    let mtime_ns = md.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos();
    Some(PdfIdentity { len: md.len(), mtime_ns })
}

/// PDF 身份记录的落点：`<tmp>/<stem>.tectonic.pdfid`（与页哈希缓存同目录；不进 `tmp/` 以外的任何地方）。
fn pdf_identity_cache_path(tmp_dir: &Path, stem: &str) -> PathBuf {
    tmp_dir.join(format!("{stem}.{}.pdfid", latteset_core::types::ENGINE_ID))
}

/// 身份记录的口径版本（与页哈希缓存一样带首行标记；不认识就当"没有记录"⇒ 保守转换）。
const PDF_IDENTITY_VERSION: &str = "v1";

fn format_pdf_identity(id: &PdfIdentity) -> String {
    format!("{PDF_IDENTITY_VERSION}\n{}\t{}\n", id.len, id.mtime_ns)
}

fn parse_pdf_identity(text: &str) -> Option<PdfIdentity> {
    let mut lines = text.lines();
    if lines.next()?.trim() != PDF_IDENTITY_VERSION {
        return None;
    }
    let line = lines.find(|l| !l.trim().is_empty())?;
    let (len, mtime) = line.trim().split_once('\t')?;
    Some(PdfIdentity { len: len.parse().ok()?, mtime_ns: mtime.parse().ok()? })
}

/// A 闸门的第三条件：磁盘 PDF 与上次记录的产物身份一致（未被手工改/替换/删除）。
fn pdf_unchanged_since_we_wrote_it(pdf: &Path, identity_cache: &Path) -> bool {
    let cached = std::fs::read_to_string(identity_cache)
        .ok()
        .and_then(|t| parse_pdf_identity(&t));
    cached.zip(pdf_identity(pdf)).is_some_and(|(recorded, on_disk)| recorded == on_disk)
}

/// 功能点 **A** 的判据（D-L4b：Quick/Full 共用）：页逐页相同 **且** 磁盘 PDF 仍是上次产出的那一份。
///
/// 反例全部挡住：`prev` 为 `None`（首轮/口径不符）或页数/页序不同（`prev == Some(hashes)`）、
/// 空表（"无法判定"，不是"零页"）、PDF 被手工改/替换/删除（身份不一致）。
fn should_reuse_pdf(hashes: &[u64], prev: Option<&[u64]>, pdf_identity_ok: bool) -> bool {
    !hashes.is_empty() && prev == Some(hashes) && pdf_identity_ok
}

/// `LATTESET_A_FULL=0|false|off|no` 可关掉"Full 也复用"（A/B 复核用；默认开 = 产品已批准行为）。
fn full_reuse_enabled() -> bool {
    match std::env::var("LATTESET_A_FULL") {
        Ok(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"),
        Err(_) => true,
    }
}


/// 捕获表里某个输出的字节（页哈希要用**原始字节**，不能走文本解码）。
fn capture_bytes(shared: &SharedCapture, name: &str) -> Option<Vec<u8>> {
    shared.lock().unwrap_or_else(|e| e.into_inner()).files.get(name).cloned()
}

/// 捕获表里某个输出的文本（有损解码：`.blg`/`.log` 不保证合法 UTF-8）。
fn capture_text(shared: &SharedCapture, name: &str) -> String {
    let c = shared.lock().unwrap_or_else(|e| e.into_inner());
    c.files.get(name).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

/// 跑一趟 TeX（上游 `tex_pass` 每次新建一个引擎实例，这里照抄）。
///
/// `halt_on_error(true)` 与显式 `build_date` 的理由见调用点注释（D-2 / D4）。
fn run_tex_pass(
    launcher: &mut CoreBridgeLauncher<'_>,
    input: &str,
    what: &str,
) -> Result<(), String> {
    let mut tex = TexEngine::default();
    tex.halt_on_error_mode(true);
    tex.synctex(true); // ≡ 子进程档的 `--synctex`
    tex.build_date(SystemTime::now());
    tex.process(launcher, crate::FORMAT_NAME, input)
        // `Ok(TexOutcome::Errors)` **不在此处失败**：与上游 `tex_pass` 同口径 —— 排版趟的错误由
        // 收尾时的 `.log` 解析成结构化 `ContentError` 交给用户，这里只拦引擎硬错。
        .map(|_outcome| ())
        .map_err(|e| format!("{what}失败：{e:#}"))
}

/// 哪些 `.aux` 要求跑 BibTeX（上游 `is_bibtex_needed`：**`.aux` 里出现 `\bibdata`**）。
///
/// 为什么按 aux 而不是扫源码：`\cite` 配 `thebibliography` 时**不需要** BibTeX，而
/// `\bibliography{refs}` 才会往 `.aux` 写 `\bibdata`。按源码里的 `\cite` 判会白跑一趟。
///
/// 与上游的一处**有意收窄**：上游 `bibtex_pass` 对该层里**所有** `.aux` 各跑一次（`\include`
/// 分章时章 aux 也在内），而章 aux 通常没有 `\bibdata` ⇒ BibTeX 只会吐一句
/// `I found no \bibdata command`。我们只对**含 `\bibdata` 的 aux** 跑：单文件情形与上游完全一致，
/// 分章 + 每章各带 `\bibliography` 的情形也照样覆盖，只是不再产生那句噪音。
fn aux_files_requesting_bibtex(shared: &SharedCapture, primary_aux: &str) -> Vec<String> {
    const BIBDATA: &[u8] = b"\\bibdata";
    let c = shared.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    // 主 aux 排在最前（上游口径：`tex_aux_path` 优先）
    if let Some(f) = c.files.get(primary_aux) {
        if f.windows(BIBDATA.len()).any(|s| s == BIBDATA) {
            out.push(primary_aux.to_owned());
        }
    }
    for (name, f) in c.files.iter() {
        if name.ends_with(".aux")
            && name != primary_aux
            && f.windows(BIBDATA.len()).any(|s| s == BIBDATA)
        {
            out.push(name.clone());
        }
    }
    out
}

/// 捕获表里是否**出现过**某个输出名（`\openout` 打开过它，哪怕内容为空）。
fn has_capture(shared: &SharedCapture, name: &str) -> bool {
    shared.lock().unwrap_or_else(|e| e.into_inner()).files.contains_key(name)
}

/// 是否**真的**请求 biber（上游 `check_biber_requirement`：biblatex 会写 `<主文件名>.run.xml`）。
///
/// ⚠ 判据**不能只看 `.run.xml` 是否存在**（阶段① review E2 实测）：biblatex 的
/// `backend=bibtex` 也写 `.run.xml`，但里面是 `<binary>bibtex</binary>`、`biber` **0 处**，
/// 参考文献照常生成 —— 只看文件存在就会把这类文档误报成"需要 biber"。
/// 上游 Tectonic 自己的判据也是扫 XML 里的 `<binary>` 文本
/// （`test_file/tectonic-src/src/driver.rs:2147-2167`），看不到 `biber` 就不跑 biber。
fn run_xml_requests_biber(shared: &SharedCapture, stem: &str) -> bool {
    let text = capture_text(shared, &format!("{stem}.run.xml"));
    run_xml_binary_requests_biber(&text)
}

/// 纯文本判定（见 [`run_xml_requests_biber`]）：扫每个 `<binary>` 元素的文本，等于 `biber` 才算。
///
/// 读不到 / 没有闭合标签 → **不算**（宁可漏报也不误报：误报会把参考文献已生成的文档说成不支持）。
fn run_xml_binary_requests_biber(text: &str) -> bool {
    const OPEN: &str = "<binary>";
    const CLOSE: &str = "</binary>";
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        rest = &rest[start + OPEN.len()..];
        let Some(end) = rest.find(CLOSE) else { return false };
        if rest[..end].trim() == "biber" {
            return true;
        }
        rest = &rest[end + CLOSE.len()..];
    }
    false
}

/// 三类外部工具（biber / makeindex / glossaries）的检出：内嵌形态不跑外部工具 ⇒ 检出后
/// **不得声称已收敛**（kind 会退回 Quick）。检出信号取上游口径：
/// biber = `.run.xml` 里真的写 `<binary>biber</binary>`（`check_biber_requirement`），
/// 不是只看文件存在（backend=bibtex 也写 `.run.xml`）。
/// 多信号同时命中时取**最后一个**（与原内联三段 if 的赋值顺序一致）。
/// （run_engines 原子拆分②：从排版循环逐字抽出，语义不变。）
fn detect_unsupported_tools(shared: &SharedCapture, stem: &str) -> Option<&'static str> {
    let mut tool = None;
    if run_xml_requests_biber(shared, stem) {
        tool = Some("biber（biblatex）");
    }
    if has_capture(shared, &format!("{stem}.idx")) {
        tool = Some("makeindex（`.idx`）");
    }
    if has_capture(shared, &format!("{stem}.glo")) {
        tool = Some("glossaries（`.glo`）");
    }
    tool
}

/// 三类外部工具的**能力边界提示**（D3①；ADR-0015 第 4 条：检出即如实说明，不静默降级）。
///
/// 判据是工具自己的中间产物：`<stem>.run.xml` 里真的请求了 `<binary>biber</binary>`（biblatex）、
/// `<stem>.idx`（makeindex）、`<stem>.glo`（glossaries）。
///
/// 三类工具的实际形态不同（阶段② T9 真机实测，2026-11）：
/// - **biber**：**外部程序**（不随本产品分发），而**内嵌引擎不运行外部工具**（没有上游子进程驱动的
///   `external_tool_pass`）⇒ biber 在 PATH 上也不会被跑、不产 `.bbl`，引用/参考文献可能停在未解析状态。
///   **不得沿用子进程形态的「引擎调用 biber、缺失/版本不匹配才失败」口径**（那是子进程的事实）；
///   出路是 biblatex 改 `backend=bibtex`（走内建 BibtexEngine）或先自行生成 `.bbl`。
/// - **makeindex / glossaries**：引擎**不会**自动运行它们（只跳过那一步）⇒ "编译成功但索引/术语表为空"。
///
/// 文案只给**本产品内真实可行的出路**（Tectonic 自带 bundle、不依赖 TeX Live；"换用完整 TeX Live"
/// 在产品里没有对应操作，等于没给出路）。
const BIBER_NOTICE: &str = "检测到该文档需要外部 biber（biblatex）：Latteset 内嵌引擎不运行外部工具，\
     引用/参考文献可能停在未解析状态（不会生成 .bbl）。出路：① biblatex 写 \
     \\usepackage[backend=bibtex]{biblatex}（走内建 BibTeX，正常生成 .bbl，改动最小）；\
     ② 或改用传统 \\bibliography{...} + \\bibliographystyle{...}（同样走内建 BibTeX）；\
     ③ 留在 biber 上：先在本机命令行用 biber 生成 .bbl 再编译（引擎会读项目里的 .bbl；\
     本机 biber 的版本要与文档的 biblatex 匹配），或改用支持外部工具的其它构建流程；\
     ④ 先接受引用显示为空。";

const MAKEINDEX_NOTICE: &str = "检测到文档需要 makeindex（索引）：Latteset 内嵌引擎不会自动运行 makeindex，\
     生成的 PDF 里索引为空。出路：暂时去掉 \\makeindex/\\printindex（在正文里手工列出条目），或在命令行对项目里 \
     该文档的 <stem>.idx 跑一次 makeindex 后再编译；也可以接受索引为空。";

const GLOSSARIES_NOTICE: &str = "检测到文档需要 glossaries（术语表）：Latteset 内嵌引擎不会自动运行 \
     makeglossaries，术语表为空。出路：暂时去掉 \\makeglossaries/\\printglossaries，或在命令行跑一次 \
     makeglossaries 后再编译；也可以接受术语表为空。";

/// 编译**成功后**要报给用户的外部工具提示（无命中 = 空表；顺序即提示顺序）。
fn external_tool_notices(shared: &SharedCapture, stem: &str) -> Vec<&'static str> {
    let mut notices = Vec::new();
    if run_xml_requests_biber(shared, stem) {
        notices.push(BIBER_NOTICE);
    }
    if has_capture(shared, &format!("{stem}.idx")) {
        notices.push(MAKEINDEX_NOTICE);
    }
    if has_capture(shared, &format!("{stem}.glo")) {
        notices.push(GLOSSARIES_NOTICE);
    }
    notices
}

// ---------------------------------------------------------------- 超时证据（D3②）

/// 超时诊断的证据文本（阶段① `timeout_evidence_text` 的口径，按内嵌形态重写）。
///
/// 证据两路：① 捕获表里的 `<stem>.log`（有内容就有用，内嵌形态日志是**边写边在内存里**的，
/// 不像子进程形态要等收尾落盘）；② 引擎状态环尾部（流式输出的最后一段，含 `Note`/`Error`）。
/// 再用 `observed_pages`（本趟已上报的最大页）兜住"状态环的尾部窗口没记到 `[N]`"的情况 ——
/// 既然引擎确实排到过这一页，就把它补成一行 `[N]` 交回同一套解析（不新造判据）。
///
/// **不得**据此猜测因果：`diagnose_timeout` 只按"证据里有没有致命错误 / 有没有页输出"分档。
fn timeout_evidence_text(log: &str, status_tail: &str, observed_pages: Option<u32>) -> String {
    let tail = denoise_output_tail(status_tail);
    let mut text = if log.trim().is_empty() {
        tail
    } else if tail.is_empty() {
        log.to_owned()
    } else {
        let mut text = String::with_capacity(log.len() + tail.len() + 1);
        text.push_str(log);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&tail);
        text
    };
    if let Some(observed) = observed_pages {
        let in_text = pages_typeset(&text);
        if in_text.map_or(true, |p| observed > p) {
            text.push_str(&format!("[{observed}]\n"));
        }
    }
    text
}

/// 输出尾部的轻量去噪：去 ANSI 序列与 `\r`（Tectonic 的进度行会用回车原地刷新），丢掉纯空白行。
/// **不动** `[N]` 页标记与错误文本 —— 它们正是证据本身。
fn denoise_output_tail(output: &str) -> String {
    let mut out = String::with_capacity(output.len());
    for line in output.lines() {
        let cleaned = strip_ansi(line).replace('\r', "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push_str(trimmed);
        out.push('\n');
    }
    out
}

/// 去掉 CSI/OSC 转义序列（`ESC [ … m` 之类）。只处理尾部证据用的最小集合（阶段①同一实现）。
fn strip_ansi(line: &str) -> String {
    if !line.contains('\u{1b}') {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            // CSI：ESC [ … 终止于 0x40..=0x7e
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            // OSC：ESC ] … 终止于 BEL 或 ESC \
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// 超时错误条目（D3②）：**证据化诊断**，文案点明"内嵌形态无子树可杀、已置协作式取消"。
///
/// 证据：`.log` + 状态环尾部 + 已上报页（见 [`timeout_evidence_text`]）→ `core::log_parser::diagnose_timeout`
/// 给"慢 vs 卡住 vs 早就出错"的人话原因与一键提高超时的建议。`settled` = 取消后引擎是否已在
/// 下一个 I/O 回调处停下（决定文案用"已中止"还是"仍在收尾"——不虚报）。
fn timeout_entry(
    timeout: Duration,
    had_aux: bool,
    tex_files: Option<usize>,
    evidence_text: &str,
    settled: bool,
) -> ErrorEntry {
    let timeout_secs = u32::try_from(timeout.as_secs()).unwrap_or(u32::MAX);
    let pages = pages_typeset(evidence_text);
    let evidence = TimeoutEvidence { timeout_secs, first_build: !had_aux, tex_files };
    let diagnosis = diagnose_timeout(evidence_text, &evidence);

    let mut facts = vec![if had_aux { "增量编译".to_string() } else { "首次编译".to_string() }];
    if let Some(n) = tex_files {
        facts.push(format!("{n} 个 .tex 源文件"));
    }
    if let Some(p) = pages {
        facts.push(format!("已排版到第 {p} 页"));
    } else {
        facts.push("日志与输出均无页输出".to_string());
    }
    let stop = if settled {
        "引擎已在下一个 I/O 回调处中止"
    } else {
        "引擎仍在收尾（下一个 I/O 回调处中止；中止延迟上界 = 一次输出写/输入打开回调的间隔）"
    };
    ErrorEntry {
        message: format!(
            "Latteset 内嵌引擎编译超过 {timeout_secs} 秒上限，已请求中止（引擎随应用进程运行、无法强制结束）：\
             {stop}。证据（引擎输出）：{}",
            facts.join("，")
        ),
        file: None,
        line: None,
        kind: ErrorKind::Timeout,
        diagnosis: Some(diagnosis),
    }
}

// ---------------------------------------------------------------- 源码版模板提示（D7）

/// 源码版模板提示（阶段① `enrich_source_release_hints` 的语义，搬进本 crate 的失败路径）。
///
/// 编译报"缺 `.cls`"时，看看项目根里是不是只有 `.ins`/`.dtx`（源码版模板的发布形态）。
/// 判据是**看得见的事实**：根目录有哪些文件；"该编哪个文件"由 core 的
/// [`latteset_core::log_parser::source_release_hint`] 决定（同名优先、单一候选次之、拿不准就不给）。
fn enrich_with_candidates(mut errors: Vec<ErrorEntry>, candidates: &[String]) -> Vec<ErrorEntry> {
    for entry in &mut errors {
        let Some(diag) = entry.diagnosis.as_mut() else { continue };
        if diag.kind != DiagnosisKind::MissingClass {
            continue;
        }
        let Some(missing) = diag.missing_file.clone() else { continue };
        if let Some(hint) = source_release_hint(&missing, candidates) {
            diag.hint = Some(hint);
        }
    }
    errors
}

/// 见 [`enrich_with_candidates`]：只有确实出现"缺 `.cls`"时才读项目根（其余失败路径零成本）。
fn enrich_source_release_hints(errors: Vec<ErrorEntry>, project_root: &Path) -> Vec<ErrorEntry> {
    let needs_lookup = errors.iter().any(|e| {
        e.diagnosis.as_ref().is_some_and(|d| {
            d.kind == DiagnosisKind::MissingClass && d.missing_file.is_some()
        })
    });
    if !needs_lookup {
        return errors;
    }
    let candidates: Vec<String> = match std::fs::read_dir(project_root) {
        Ok(entries) => entries
            .flatten()
            .filter(|e| !e.file_type().map(|t| t.is_dir()).unwrap_or(true))
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .collect(),
        Err(e) => {
            debug!(root = %project_root.display(), "读项目根失败，跳过源码版模板识别：{e}");
            return errors;
        }
    };
    enrich_with_candidates(errors, &candidates)
}


// ---------------------------------------------------------------- bib 跳过（方案 §6.4 ④）

/// BibTeX 实际会读的命令。`.aux` 的其余内容（`\@writefile`、`\setcounter`、`\bibcite`…）它一概不看，
/// 所以签名只覆盖这三条 —— 覆盖多了会把"目录页码变了"误判成"要重跑 bibtex"。
const BIB_COMMANDS: &[&str] = &["\\citation", "\\bibdata", "\\bibstyle"];

/// bib 趟的**跳过判据**缓存：`tmp/<stem>.bibsig`。
///
/// 判据口径对齐 latexmk：`.bbl` 的输入是 ① 各 `.aux` 里的 BibTeX 命令（含 `\@input` 闭包里的
/// `\citation`）② 每个 `\bibdata` 指向的 `.bib` 的当前状态。两者都与产出 `.bbl` 那次一致 ⇒
/// 重跑 bibtex 只会得到同一份 `.bbl`，而它还会**强制多跑一趟排版**（上游 `RerunReason::Bibtex`）。
fn bib_signature_path(tmp_dir: &Path, stem: &str) -> PathBuf {
    tmp_dir.join(format!("{stem}.bibsig"))
}

/// 一次 bib 输入的状态。`commands` 覆盖 ①，`databases` 覆盖 ②。
#[derive(Debug, Clone, PartialEq, Eq)]
struct BibSignature {
    /// `\citation` / `\bibdata` / `\bibstyle` 三条命令的顺序化摘要（含 `\@input` 闭包）。
    commands: u64,
    /// `(相对路径, mtime_ns, size)`，按路径排序 ⇒ 顺序无关。
    databases: Vec<(String, u128, u64)>,
}

impl BibSignature {
    /// 一行一条，制表符分隔。`.bib` 名取**前 n-2 段**，所以名字里含制表符也不会错位。
    fn format(&self) -> String {
        let mut s = format!("v1\ncommands\t{:016x}\n", self.commands);
        for (path, mtime_ns, size) in &self.databases {
            s.push_str(&format!("db\t{path}\t{mtime_ns}\t{size}\n"));
        }
        s
    }

    /// 解析失败一律当"没有缓存"（⇒ 照旧跑 bibtex），不静默跳过。
    fn parse(text: &str) -> Option<Self> {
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
fn bib_signature(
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
fn bib_pass_skippable(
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
fn run_bibtex_pass(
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

/// 从捕获表里**取走** dump 出来的 format（上游 `driver.rs:1825-1838`：遍历内存层所有 `*.fmt`）。
///
/// "取走"而不是"读一眼"：format 趟的产物不该留在捕获表里被后续逻辑当成项目产物
/// （上游在 format 趟结束后清空整个内存层，`driver.rs:1840-1841`）。
fn take_dumped_format(shared: &SharedCapture) -> Option<(String, Vec<u8>)> {
    let mut c = shared.lock().unwrap_or_else(|e| e.into_inner());
    let name = c.files.keys().find(|k| k.ends_with(".fmt")).cloned()?;
    let data = c.files.remove(&name)?;
    Some((name, data))
}

/// 输入请求的**分类计数**：`(内存直喂, 产物层, 项目磁盘, bundle, 未命中)`。
///
/// 用途：定位耗时（P2 复核）。库形态比子进程慢在哪，一眼要看的是"每类各被问了多少次"，
/// 而不是"总共多少次"（实测 CJK 1 页 727 次，但 5 次未命中 ⇒ 瓶颈不在 I/O 命中率）。
fn request_counts(requests: &[String]) -> (usize, usize, usize, usize, usize) {
    let count = |p: &str| requests.iter().filter(|r| r.starts_with(p)).count();
    (
        count("ram:"),
        count("mem:"),
        count("disk:"),
        count("bundle:"),
        count("missing:") + count("nobundle:"),
    )
}

/// 输入请求摘要（只给前几条缺失 + 总数；失败时用它说明"缺什么"）。
fn summarize(requests: &[String]) -> String {
    let missing: Vec<&str> = requests
        .iter()
        .filter(|r| r.starts_with("missing:") || r.starts_with("nobundle:"))
        .map(String::as_str)
        .take(5)
        .collect();
    if missing.is_empty() {
        format!("{} 条（无缺失标记）", requests.len())
    } else {
        format!("{} 条，其中缺失 {} 条：{}", requests.len(), missing.len(), missing.join(", "))
    }
}

/// 阻塞段：**在这里**才开 bundle（`Box<dyn Bundle>` 不是 `Send`，不能跨线程搬进
/// `spawn_blocking`；而 `BundleSource`/`PathBuf`/`Vec<u8>` 都是 `Send`），然后建 launcher、
/// 跑三趟（format → 排版 → 转换）、收尾落盘。
#[allow(clippy::too_many_arguments)]
fn run_engines(
    bundle_source: BundleSource,
    only_cached: bool,
    cache_dir: Option<PathBuf>,
    project_root: PathBuf,
    tmp_dir: PathBuf,
    root_bytes: Vec<u8>,
    stem: String,
    name: String,
    // 根文件**绝对路径**：㊷ 的同步数据补丁要把它写进主输入记录（子进程档记的也是它）。
    root_file: PathBuf,
    pdf_dst: PathBuf,
    requested_kind: CompileKind,
    progress: Arc<dyn CompileProgress>,
    log_ring: Arc<Mutex<Vec<String>>>,
    requests: Arc<Mutex<Vec<String>>>,
    shared: SharedCapture,
    cancel: Arc<AtomicBool>,
    // 已上报过的最大页数（D3③）：趟边界写页进度，超时路径据此补页标记证据。
    pages_seen: Arc<AtomicU32>,
    // T14 基线打点：主文件读耗时（异步侧 `compile()` 里已计时；prep_ms = 它 + 本函数里的 bundle 打开）。
    root_read_ns: u128,
) -> CompileOutcome {
    let PreparedEngine {
        mut driver,
        mut status,
        mut run,
    } = match prepare_engine(
        bundle_source,
        only_cached,
        cache_dir,
        project_root,
        tmp_dir,
        root_bytes,
        stem,
        name,
        root_file,
        pdf_dst,
        requested_kind,
        progress,
        log_ring,
        requests,
        shared,
        cancel,
        pages_seen,
        root_read_ns,
    ) {
        Ok(prepared) => prepared,
        Err(message) => return CompileOutcome::IoError { message },
    };

    // launcher 的借用链与 `drop(driver)` 顺序保持原样（数据在 `run` 里，不与 launcher 抢借用）。
    let engine_result = {
        let mut launcher = CoreBridgeLauncher::new(&mut driver, &mut status);
        run_pipeline(&mut launcher, &mut run)
    };
    drop(driver);
    run.finish(engine_result)
}

/// `run_engines` 的局部上下文（setup 产物 + 运行期状态）。
///
/// `driver`/`status` 不放进来：launcher 借用期间还要可变借 `preview_painter`/`phase_ms` 等字段；
/// 把 host 与数据分开，才能在 `run_engines` 里保留显式 `drop(driver)` 的时机。
struct EngineRun {
    xdv_name: String,
    pdf_name: String,
    log_name: String,
    wants_full: bool,
    paths: EnginePaths,
    shared: SharedCapture,
    requests: Arc<Mutex<Vec<String>>>,
    log_ring: Arc<Mutex<Vec<String>>>,
    progress: Arc<dyn CompileProgress>,
    pages_seen: Arc<AtomicU32>,
    format_cached: bool,
    format_pass: Arc<AtomicBool>,
    preview_painter: Option<crate::preview::PartialPainter>,
    phase_ms: (u128, u128, u128),
    t_start: Instant,
    prep_ms: f64,
    project_root_for_hints: PathBuf,
    stem: String,
    name: String,
    root_file: PathBuf,
    pdf_dst: PathBuf,
    requested_kind: CompileKind,
}

/// setup 产物：`driver`、`status` 与数据上下文分开持有。
struct PreparedEngine {
    driver: MinimalDriver<TectonicIo>,
    status: ProgressStatus,
    run: EngineRun,
}

impl EngineRun {
    /// ⑧ 收集产物 + ⑨ 收尾（原 `run_engines` 末尾逐字搬移）。
    fn finish(self, engine_result: Result<PipelineOutputs, String>) -> CompileOutcome {
        // ㊷ **同步数据的主输入记录修补**：引擎在库形态下把主文件记成 `texput`（根因在 C 侧，
        //    见 `crate::synctex` 模块文档），补成项目根下的真实绝对路径 —— 与子进程档同值。
        //    放这里 = 所有出口（含下面的拷贝失败 / IoError 早退）之前，且捕获表与 `tmp/` 镜像
        //    拿到同一份字节（自解析定位读的就是磁盘那份）。补丁是**纯数据**，不动排版与 `.log`。
        crate::synctex::patch_outputs(
            &self.shared,
            &self.stem,
            &self.paths.mirror_dir,
            &self.root_file.to_string_lossy(),
        );

        // ⑧ 收尾（§3.4 第 9 步）：产物落点与子进程档一致。`tmp/` 里的副本由 I/O 层的镜像写完；
        //    这里取内存文件表，把 PDF 拷到项目根、把 `.log` 作为权威错误来源。
        let files: HashMap<String, Vec<u8>> = {
            let c = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            c.files.clone()
        };
        let request_log = self
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let log_text = files
            .get(&self.log_name)
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default();

        match engine_result {
            // 成功路径收尾（run_engines 原子拆分⑧：逐字外提到 [`finalize_success`]，语义不变）。
            Ok(PipelineOutputs {
                converged,
                pass_count,
                page_hashes,
                reuse_pdf,
                preview_ns,
                preview_paints,
            }) => finalize_success(
                &files,
                &self.pdf_name,
                self.pdf_dst,
                &request_log,
                page_hashes,
                reuse_pdf,
                &self.paths.pages_cache,
                &self.paths.pdf_id_cache,
                &log_text,
                self.phase_ms,
                self.format_cached,
                pass_count,
                self.prep_ms,
                preview_ns,
                preview_paints,
                &self.shared,
                &self.stem,
                &self.progress,
                converged,
            ),
            Err(msg) => finalize_failure(
                msg,
                &log_text,
                &request_log,
                &self.project_root_for_hints,
                &self.log_ring,
            ),
        }
    }
}

/// ①–⑤：等预热、组装预览 painter、开 bundle/digest、算落点、建 io/driver/status。
/// `open_bundle_with_digest` 的 Err 经 `?` 原样交回，由 `run_engines` 统一映射为 IoError。
#[allow(clippy::too_many_arguments)]
fn prepare_engine(
    bundle_source: BundleSource,
    only_cached: bool,
    cache_dir: Option<PathBuf>,
    project_root: PathBuf,
    tmp_dir: PathBuf,
    root_bytes: Vec<u8>,
    stem: String,
    name: String,
    root_file: PathBuf,
    pdf_dst: PathBuf,
    requested_kind: CompileKind,
    progress: Arc<dyn CompileProgress>,
    log_ring: Arc<Mutex<Vec<String>>>,
    requests: Arc<Mutex<Vec<String>>>,
    shared: SharedCapture,
    cancel: Arc<AtomicBool>,
    pages_seen: Arc<AtomicU32>,
    root_read_ns: u128,
) -> Result<PreparedEngine, String> {
    // T18：后台 format 预热可能正在生成同一份缓存；先等它收尾，避免"预热 + 首编"各跑一趟 initex。
    wait_for_prewarm();
    let xdv_name = format!("{stem}.xdv");
    let pdf_name = format!("{stem}.pdf");
    let log_name = format!("{stem}.log");
    // 失败路径的源码版模板提示要读项目根；`project_root` 紧接着会被 `TectonicIo` 拿走。
    let project_root_for_hints = project_root.clone();
    // 强度分档（㉘）：Quick = 预算内草稿（收敛就按实际报 Full，否则停草稿态、引用/目录落后一趟）；
    // Full = 跑到中间产物稳定。
    let wants_full = matches!(requested_kind, CompileKind::Full);

    let preview_painter = build_preview_painter(
        &bundle_source,
        only_cached,
        &cache_dir,
        &project_root,
        &tmp_dir,
        &stem,
        &xdv_name,
        &shared,
        &progress,
        &cancel,
    );

    // T14 基线打点：prep_ms = bundle 打开（detect_bundle + digest）+ 主文件读（异步侧已计时）。
    // 只用于测量归因，不参与任何判定（语义不变）。
    let prep_started = Instant::now();
    let (bundle, digest) = open_bundle_with_digest(&bundle_source, only_cached, cache_dir.clone())?;
    let prep_ms = (root_read_ns + prep_started.elapsed().as_nanos()) as f64 / 1e6;
    let paths = compute_engine_paths(cache_dir, &digest, &tmp_dir, &stem, &project_root);

    let (driver, status, format_cached, format_pass) = create_engine_host(
        project_root,
        tmp_dir,
        bundle,
        digest,
        paths.format_cache_dir.clone(),
        root_bytes,
        &name,
        shared.clone(),
        requests.clone(),
        cancel,
        progress.clone(),
        log_ring.clone(),
    );
    let t_start = Instant::now();
    let phase_ms = (0u128, 0u128, 0u128);
    Ok(PreparedEngine {
        driver,
        status,
        run: EngineRun {
            xdv_name,
            pdf_name,
            log_name,
            wants_full,
            paths,
            shared,
            requests,
            log_ring,
            progress,
            pages_seen,
            format_cached,
            format_pass,
            preview_painter,
            phase_ms,
            t_start,
            prep_ms,
            project_root_for_hints,
            stem,
            name,
            root_file,
            pdf_dst,
            requested_kind,
        },
    })
}

/// 建 `TectonicIo` 并包成 `MinimalDriver` + `ProgressStatus`：
/// inject → format_present → set_format_pass → MinimalDriver::new（顺序与拆分前一致）。
#[allow(clippy::too_many_arguments)]
fn create_engine_host(
    project_root: PathBuf,
    tmp_dir: PathBuf,
    bundle: Option<Box<dyn Bundle>>,
    digest: Option<String>,
    format_cache_dir: Option<PathBuf>,
    root_bytes: Vec<u8>,
    name: &str,
    shared: SharedCapture,
    requests: Arc<Mutex<Vec<String>>>,
    cancel: Arc<AtomicBool>,
    progress: Arc<dyn CompileProgress>,
    log_ring: Arc<Mutex<Vec<String>>>,
) -> (MinimalDriver<TectonicIo>, ProgressStatus, bool, Arc<AtomicBool>) {
    let mut io = TectonicIo::new(
        project_root,
        Some(tmp_dir),
        bundle,
        digest,
        format_cache_dir,
        shared,
        requests,
        Some(cancel),
    );
    io.inject(name, root_bytes);
    let format_cached = io.format_present();
    let format_pass = Arc::new(AtomicBool::new(!format_cached));
    io.set_format_pass(format_pass.clone());
    let driver = MinimalDriver::new(io);
    let status = ProgressStatus::new(progress, log_ring);
    (driver, status, format_cached, format_pass)
}

/// ---- 流式出图（roadmap ㉞）：编译期把"已完成页"变成部分 PDF，写 `tmp/<stem>.preview.pdf` ----
/// 上下文必须在 `project_root`/`tmp_dir`/`cache_dir`/`cancel` 被 `TectonicIo` 与 format 缓存路径
/// 拿走之前组装（run_engines 在 setup 阶段调本函数）。闸门（"还会再跑一趟" + 第 1 趟够长 +
/// 页数有涨 + 总数 ≤8）在 `preview` 模块里；这里只负责组装，趟边界调 `paint()`。
/// `LATTESET_PREVIEW_STREAM=0` 可关（A/B 复核用：对比开/关的编译墙钟）。
/// （run_engines 原子拆分⑫：逐字外提，语义不变；依赖值多，加 `too_many_arguments` 豁免。）
#[allow(clippy::too_many_arguments)]
fn build_preview_painter(
    bundle_source: &BundleSource,
    only_cached: bool,
    cache_dir: &Option<PathBuf>,
    project_root: &Path,
    tmp_dir: &Path,
    stem: &str,
    xdv_name: &str,
    shared: &SharedCapture,
    progress: &Arc<dyn CompileProgress>,
    cancel: &Arc<AtomicBool>,
) -> Option<crate::preview::PartialPainter> {
    if !crate::preview::stream_enabled() {
        return None;
    }
    Some(crate::preview::PartialPainter::new(crate::preview::PreviewContext {
        bundle_source: bundle_source.clone(),
        only_cached,
        cache_dir: cache_dir.clone(),
        project_root: project_root.to_path_buf(),
        tmp_dir: tmp_dir.to_path_buf(),
        stem: stem.to_owned(),
        xdv_name: xdv_name.to_owned(),
        shared: shared.clone(),
        progress: progress.clone(),
        cancel: cancel.clone(),
    }))
}

/// ② bundle 打开（§3.4 第 2 步）+ ②b **bundle digest**（V-02）。
/// （run_engines 原子拆分⑪：从 run_engines 逐字外提，语义不变；两处早退改 `?`，
///   由调用侧统一转成 `CompileOutcome::IoError`。）
fn open_bundle_with_digest(
    bundle_source: &BundleSource,
    only_cached: bool,
    cache_dir: Option<PathBuf>,
) -> Result<(Option<Box<dyn Bundle>>, Option<String>), String> {
    // ② bundle：`detect_bundle(source, only_cached, Some(产品缓存目录))`（§3.4 第 2 步）。
    let mut bundle = open_bundle(bundle_source, only_cached, cache_dir)?;
    // ②b **bundle digest**（V-02）：format 缓存的键。取不到就显式失败 —— 不做裸名回退，
    //    否则"换 bundle"会复用旧 format（正确性风险）。
    let digest = match bundle.as_mut() {
        Some(b) => Some(bundle_digest(&mut **b)?),
        None => None,
    };
    Ok((bundle, digest))
}

/// run_engines 原子拆分⑨：在 `cache_dir`/`tmp_dir`/`project_root` 被 `TectonicIo` 拿走之前，
/// 先把全部落点路径算好（format 缓存 / 页哈希缓存 / PDF 身份 / bib 判据 / 同步镜像）。
/// 语义与逐字外提前完全一致；`cache_dir` 按值传入（原本就被 `.map` 消费），其余按借传入。
struct EnginePaths {
    format_cache_dir: Option<PathBuf>,
    format_target: Option<PathBuf>,
    pages_cache: PathBuf,
    pdf_id_cache: PathBuf,
    bib_sig: PathBuf,
    bib_root: PathBuf,
    mirror_dir: PathBuf,
}

fn compute_engine_paths(
    cache_dir: Option<PathBuf>,
    digest: &Option<String>,
    tmp_dir: &Path,
    stem: &str,
    project_root: &Path,
) -> EnginePaths {
    // format 缓存落点先算好（在生产 `io` 之前，`cache_dir`/`digest` 还没被 move 走）：format 趟
    // 收 dump 时要用它，与 `io.format_path` 走**同一个**函数，避免两处各拼一次名字。
    //
    // ⚠ 目录口径：`<缓存根>/formats/`（与 `bundles/` 并列）——这正是上游 `FormatCache` 的布局，
    // 也解释器侧 `input_open_format` 的查找位置。先前这里用了缓存根，dump 会落到 `<缓存根>/`
    // 而排版趟去 `<缓存根>/formats/` 找 ⇒ 报 `cannot open the format file "latex"`。
    //
    // **算不出不算错**：`io.format_present()` 会因此判"未命中"，真正要生成 format 时（format 趟）
    // 才在下面显式报错——文案里说清是缺缓存目录还是缺 bundle digest（`BundleSource::None` 就是
    // 没 digest 的那种，此时本就建不出 LaTeX format）。
    let format_cache_dir = cache_dir.map(|d| d.join("formats"));
    let format_target = crate::io::format_cache_path(
        format_cache_dir.as_deref(),
        digest.as_deref(),
        crate::FORMAT_NAME,
    )
    .ok();
    // 页哈希缓存落点（A 的判据）：**必须先算** —— `tmp_dir` 紧接着就被 `TectonicIo` 拿走了。
    // 缓存文件名带引擎段（`ENGINE_ID`，已知债 #25）；口径定义在 core，与子进程档共用。
    let pages_cache = latteset_core::xdv::pages_cache_path(tmp_dir, stem);
    // PDF 产物身份记录（D-L4b：Full 也复用时的"磁盘 PDF 未被手改"证据）：同样必须在 `tmp_dir`
    // 被 `TectonicIo` 拿走之前算好。
    let pdf_id_cache = pdf_identity_cache_path(tmp_dir, stem);
    // bib 判据缓存落点与 `.bib` 的解析根（同上：`project_root`/`tmp_dir` 紧接着被 `TectonicIo` 拿走）。
    let bib_sig = bib_signature_path(tmp_dir, stem);
    let bib_root = project_root.to_path_buf();
    // ㊷ 同步数据补丁的落点（同上：`tmp_dir` 紧接着被 `TectonicIo` 拿走）：见 `crate::synctex`。
    let mirror_dir = tmp_dir.to_path_buf();
    EnginePaths {
        format_cache_dir,
        format_target,
        pages_cache,
        pdf_id_cache,
        bib_sig,
        bib_root,
        mirror_dir,
    }
}

/// 判据 4：失败不静默——优先给结构化错误列表（`.log` 是权威），否则 IoError + 输入请求证据。
/// D7：源码版模板提示（`.ins`/`.dtx`）在失败路径保留阶段①语义，不静默丢。
/// （run_engines 原子拆分①：从 Err 分支逐字抽出，语义不变。）
fn finalize_failure(
    msg: String,
    log_text: &str,
    requests: &[String],
    project_root: &Path,
    log_ring: &Arc<Mutex<Vec<String>>>,
) -> CompileOutcome {
    let errors = enrich_source_release_hints(entries_from_log(log_text, true), project_root);
    if !errors.is_empty() {
        debug!(count = errors.len(), "库形态失败：已从 I/O 层捕获的 .log 解析出错误条目");
        CompileOutcome::ContentError { errors }
    } else {
        let ring = log_ring.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let tail: Vec<String> = ring.iter().rev().take(5).cloned().collect();
        CompileOutcome::IoError {
            message: format!(
                "{msg}；引擎请求的输入：{}；引擎日志尾部：{}",
                summarize(requests),
                if tail.is_empty() { "（无）".to_owned() } else { tail.join(" | ") }
            ),
        }
    }
}

/// 成功路径收尾（§3.4 第 9 步）：PDF 原子替换 + 页哈希/PDF 身份缓存写 + 分阶段耗时日志
/// + 外部工具能力边界提示 → `CompileOutcome::Success`。
/// （run_engines 原子拆分⑧：从 Ok 分支逐字抽出，语义不变；`pdf_dst`/`page_hashes` 按值传入、
///   末尾移入 `Success`。依赖值多，与 [`run_engines`] 同口径加 `too_many_arguments` 豁免。）
#[allow(clippy::too_many_arguments)]
fn finalize_success(
    files: &HashMap<String, Vec<u8>>,
    pdf_name: &str,
    pdf_dst: PathBuf,
    requests: &[String],
    page_hashes: Vec<u64>,
    reuse_pdf: bool,
    pages_cache: &Path,
    pdf_id_cache: &Path,
    log_text: &str,
    phase_ms: (u128, u128, u128),
    format_cached: bool,
    pass_count: usize,
    prep_ms: f64,
    preview_ns: u128,
    preview_paints: u32,
    shared: &SharedCapture,
    stem: &str,
    progress: &Arc<dyn CompileProgress>,
    converged: bool,
) -> CompileOutcome {
    // T14 基线打点：post_ms = PDF 原子替换 + 页哈希缓存写（成功路径收尾，不含 synctex 修补）。
    let post_started = Instant::now();
    // A（复用现有 PDF）时跳过拷贝（见 [`write_output_pdf`]）。
    if let Err(outcome) = write_output_pdf(files, pdf_name, &pdf_dst, requests, reuse_pdf) {
        return outcome;
    }
    // 页哈希缓存 + PDF 身份记录（A 的判据；失败只记 debug，不让编译失败）。
    write_page_hash_cache(&page_hashes, pages_cache);
    write_pdf_identity_cache(&pdf_dst, pdf_id_cache, reuse_pdf);
    let post_ms = post_started.elapsed().as_nanos() as f64 / 1e6;
    debug!(
        pages = page_hashes.len(),
        reused_pdf = reuse_pdf,
        log_bytes = log_text.len(),
        input_requests = requests.len(),
        "库形态编译完成（页哈希 = 与子进程档同一函数产出）"
    );
    // 分阶段耗时（命中缓存时 format_ms = 0）：P2/P4 复核用的一行证据。
    let (n_ram, n_mem, n_disk, n_bundle, n_miss) = request_counts(requests);
    // LIB-2 的两段（我们 I/O 层能看到的）：bundle 读 + format 文件读。
    let (bundle_ns, bundle_n, format_ns) = {
        let c = shared.lock().unwrap_or_else(|e| e.into_inner());
        (c.bundle_read_ns, c.bundle_read_n, c.format_read_ns)
    };
    info!(
        format_ms = phase_ms.0,
        typeset_ms = phase_ms.1.saturating_sub(phase_ms.0),
        convert_ms = phase_ms.2.saturating_sub(phase_ms.1),
        engine_total_ms = phase_ms.2,
        format_cached,
        passes = pass_count,
        pages = page_hashes.len(),
        reused_pdf = reuse_pdf,
        // T14 基线打点（只测量，不参与判定）：
        // prep_ms = bundle 打开 + 主文件读；post_ms = PDF 原子替换 + 页哈希缓存写；
        // preview_ms = 编译中流式出图累计耗时（计入 typeset 窗口内）。
        prep_ms = prep_ms,
        post_ms = post_ms,
        preview_ms = preview_ns as f64 / 1e6,
        preview_paints = preview_paints,
        req_ram = n_ram,
        req_mem = n_mem,
        req_disk = n_disk,
        req_bundle = n_bundle,
        req_miss = n_miss,
        bundle_read_ms = bundle_ns as f64 / 1e6,
        bundle_read_n = bundle_n,
        format_read_ms = format_ns as f64 / 1e6,
        "库形态分阶段耗时"
    );
    // D3① 外部工具类能力边界提示（ADR-0015 第 4 条：检出即如实说明、不静默降级）。
    // 契约：`CompileProgress::notice` **只在成功路径**发（失败路径走 `errors`）。
    for msg in external_tool_notices(shared, stem) {
        debug!("编译成功但需要用户注意：外部工具能力边界提示");
        progress.notice(msg);
    }
    CompileOutcome::Success {
        pdf_path: pdf_dst,
        // V-04：**按实际做到的事报**（先前固定报 `Full` 是错的 —— 会让 ㉘ 的
        // "引用待更新"/`draft` 语义失效）：
        // - 中间产物已稳定 ⇒ `Full`（**含编辑触发档在预算内收敛的情形**：那正是我们要的
        //   "编辑后直接就是正确结果"，前端据此不亮提示、也不排空闲收敛）；
        // - 否则（预算用尽、或文档要外部工具而我们跑不了）⇒ `Quick`，
        //   由 ㉘ 的「引用待更新」+ 空闲收敛兜底。
        kind: if converged { CompileKind::Full } else { CompileKind::Quick },
        // 页级复用 A/B/C 的输入：同一份 XDV 数据（子进程档共用过同一函数，已删除）。
        // 空表仍然只表示"无法判定"（XDV 缺失/损坏），前端按保守全量刷新。
        page_hashes,
    }
}

/// PDF 落盘 + 空产出显式报错（finalize_success 原子拆分：自成功路径收尾逐字抽出，语义不变）。
/// A（复用现有 PDF）时跳过拷贝：产物是上一次那一个，页哈希已证明它与本次排版逐页等价。
/// 仅两种情况返回 `Err(IoError)`：引擎没有产出 PDF / PDF 无法写入；其余 `Ok(())`。
fn write_output_pdf(
    files: &HashMap<String, Vec<u8>>,
    pdf_name: &str,
    pdf_dst: &Path,
    requests: &[String],
    reuse_pdf: bool,
) -> Result<(), CompileOutcome> {
    if reuse_pdf {
        return Ok(());
    }
    let pdf = files.get(pdf_name).map(Vec::as_slice).unwrap_or(&[]);
    if pdf.is_empty() {
        return Err(CompileOutcome::IoError {
            message: format!(
                "编译成功但引擎没有产出 {pdf_name}（引擎请求的输入：{}）",
                summarize(requests)
            ),
        });
    }
    // V-05：原子替换（见 [`write_pdf_atomic`]）；失败时旧 PDF 保持完整。
    if let Err(message) = write_pdf_atomic(pdf, pdf_dst) {
        return Err(CompileOutcome::IoError { message });
    }
    Ok(())
}

/// 页哈希缓存（A 的判据，下一轮用）：失败只记 debug —— 它只是优化判据，
/// 不该让编译失败（最坏结果是下次多转换一次）。
/// （finalize_success 原子拆分：自成功路径收尾逐字抽出，语义不变。）
fn write_page_hash_cache(page_hashes: &[u64], pages_cache: &Path) {
    if let Some(body) = latteset_core::xdv::format_pages_cache(page_hashes) {
        if let Err(e) = std::fs::write(pages_cache, body) {
            debug!(path = %pages_cache.display(), "写页哈希缓存失败（下次会多转换一次）：{e}");
        }
    }
}

/// D-L4b：记下**本次写出的** PDF 身份（复用路径不写：磁盘 PDF 没变，记录继续有效）。
/// 失败只记 debug：最坏结果是下一轮保守转换一次，不该让编译失败。
/// （finalize_success 原子拆分：自成功路径收尾逐字抽出，语义不变。）
fn write_pdf_identity_cache(pdf_dst: &Path, pdf_id_cache: &Path, reuse_pdf: bool) {
    if reuse_pdf {
        return;
    }
    match pdf_identity(pdf_dst) {
        Some(id) => {
            if let Err(e) = std::fs::write(pdf_id_cache, format_pdf_identity(&id)) {
                debug!(path = %pdf_id_cache.display(), "写 PDF 身份记录失败（下次会多转换一次）：{e}");
            }
        }
        None => debug!(path = %pdf_dst.display(), "取 PDF 身份失败（下次会多转换一次）"),
    }
}

/// V-05：**原子替换**（写 `{stem}.pdf.tmp` → `rename` 覆盖），失败时旧 PDF 保持完整；
/// 与原 infra 子进程 runner（已删除）同口径：失败时清理临时文件，**旧 PDF 不被截断**。
/// （run_engines 原子拆分③：从成功收尾逐字抽出，语义不变。）
fn write_pdf_atomic(pdf: &[u8], pdf_dst: &Path) -> Result<(), String> {
    let pdf_tmp = pdf_dst.with_extension("pdf.tmp");
    if let Err(e) =
        std::fs::write(&pdf_tmp, pdf).and_then(|()| std::fs::rename(&pdf_tmp, &pdf_dst))
    {
        let _ = std::fs::remove_file(&pdf_tmp);
        return Err(format!(
            "PDF 无法写入项目根（{}）：{e}（旧 PDF 未被破坏）",
            pdf_dst.display()
        ));
    }
    Ok(())
}

/// run_engines 原子拆分⑩：排版管线（③ format → ⑤ 排版循环 → ⑥ 转换）交给 run_engines 收尾的产出。
/// `phase_ms` 以 `&mut` 传入（计时打点仍在管线内更新）；收敛/趟数/页哈希/预览打点随本结构交回。
struct PipelineOutputs {
    converged: bool,
    pass_count: usize,
    page_hashes: Vec<u64>,
    reuse_pdf: bool,
    preview_ns: u128,
    preview_paints: u32,
}

/// ③ format → ⑤ 排版重跑循环 → ⑥ 页哈希/转换趟 的编排（run_engines 原子拆分⑩：IIFE 闭包体
/// 逐字外提，语义不变）。launcher 由 run_engines 构造后传入，保持 driver→launcher 借用链与
/// `drop(driver)` 顺序；依赖值收进 [`EngineRun`]。
fn run_pipeline(
    launcher: &mut CoreBridgeLauncher<'_>,
    run: &mut EngineRun,
) -> Result<PipelineOutputs, String> {
    // ③ format 自管（§3.4 第 3 步；上游 `driver.rs:1779-1844` 的 `make_format_pass`）：
    //    命中即复用；否则 initex 趟生成 → 收 dump → 落产品缓存。
    //    （run_engines 原子拆分④：分支体逐字外提到 [`run_format_pass`]，语义不变。）
    if !run.format_cached {
        run_format_pass(
            launcher,
            &run.shared,
            &run.log_ring,
            &run.format_pass,
            run.paths.format_target.as_deref(),
        )?;
    }
    run.phase_ms.0 = run.t_start.elapsed().as_millis();

    // ⑤ 排版趟 + **重跑循环**（上游 `default_pass` 的主循环；上限 `MAX_TEX_PASSES`）
    //    （run_engines 原子拆分⑦：循环区逐字外提到 [`run_typeset_loop`]，语义不变；
    //    计时打点 `phase_ms.1` 在函数内每趟更新，预览累计量随输出带回。）
    let TypesetLoopOutputs {
        passes,
        stable,
        unsupported_tool,
        preview_ns,
        preview_paints,
    } = run_typeset_loop(
        launcher,
        &run.name,
        &run.stem,
        &run.xdv_name,
        &run.shared,
        &run.requests,
        &run.progress,
        &run.pages_seen,
        &run.paths.bib_root,
        &run.paths.bib_sig,
        run.wants_full,
        &mut run.preview_painter,
        &run.t_start,
        &mut run.phase_ms,
    )?;
    if let Some(tool) = unsupported_tool {
        warn!(stem = %run.stem, tool, "{}", crate::BIBER_PASS_MISSING_NOTE);
    }
    // 收敛支持位与 kind 的取值依据（不得虚报：有外部工具没跑、或跑满上限没稳定，
    // 都不能说"已收敛"）。**不再要求请求是 `Full`** —— 编辑触发档在预算内跑到稳定同样算
    // 收敛，这正是"把草稿从固定档变成判定结果"的落点。
    let converged = unsupported_tool.is_none() && stable;
    let pass_count = passes;
    info!(
        passes,
        stable,
        converged,
        requested = ?run.requested_kind,
        "库形态排版趟数"
    );

    // ⑥ 页哈希（A/B/C 三个功能点的共用判据）→ 转换趟（§3.4 第 7 步）
    //    （run_engines 原子拆分⑥：逐字外提到 [`run_page_hashes_and_conversion`]，语义不变；
    //    计时打点 `phase_ms.2` 留在调用侧。）
    let (page_hashes, reuse_pdf) = run_page_hashes_and_conversion(
        launcher,
        &run.shared,
        &run.xdv_name,
        &run.pdf_name,
        &run.paths.pages_cache,
        &run.pdf_dst,
        &run.paths.pdf_id_cache,
        run.wants_full,
    )?;
    run.phase_ms.2 = run.t_start.elapsed().as_millis();
    Ok(PipelineOutputs {
        converged,
        pass_count,
        page_hashes,
        reuse_pdf,
        preview_ns,
        preview_paints,
    })
}

/// ③ format 自管（§3.4 第 3 步；上游 `driver.rs:1779-1844` 的 `make_format_pass`）：
///    命中即复用；否则 initex 趟生成 → 收 dump → 落产品缓存。
/// （run_engines 原子拆分④：从 format 分支逐字抽出，语义不变。）
fn run_format_pass(
    launcher: &mut CoreBridgeLauncher<'_>,
    shared: &SharedCapture,
    log_ring: &Arc<Mutex<Vec<String>>>,
    format_pass: &AtomicBool,
    format_target: Option<&Path>,
) -> Result<(), String> {
    let mut init = TexEngine::default();
    // 上游同款三件套：halt_on_error（否则 Errors 只会体现在返回值里、日志被刷掉）、
    // initex_mode、以及显式 build_date（D-2：默认 `UNIX_EPOCH` 会把 `\today` 印成 1970）。
    init.halt_on_error_mode(true);
    init.initex_mode(true);
    init.build_date(SystemTime::now());
    // 主输入由 format 趟开关顶替（见上）；format 名传占位串；dumped 文件名由引擎按
    // input_file_name 取名（实测 `texput.fmt`）⇒ 收集按 `*.fmt` 后缀，不按名字。
    let outcome = init
        .process(launcher, crate::io::FORMAT_DUMP_PLACEHOLDER, "texput")
        .map_err(|e| {
            format!(
                "首次编译初始化失败（生成排版格式缓存）：{e:#}。请重试；\
                 若持续失败，检查「设置 → 引擎」的缓存目录是否可写"
            )
        })?;
    // 上游 `driver.rs:1807-1819`：`Ok(Errors)` 也算失败 —— 先前忽略 `TexOutcome`
    // 会把"initex 没产出 format"当成功，接着排版趟必然报一堆 Undefined control sequence。
    if matches!(outcome, TexOutcome::Errors) {
        let tail = log_tail(log_ring);
        return Err(format!(
            "首次编译初始化失败：生成排版格式缓存时 LaTeX 报错{tail}。\
             多为宏包集缺文件：请按错误列表处理，或在「设置 → 引擎 → 宏包集来源」\
             切换到「在线完整宏包集」后重试"
        ));
    }
    // 排版趟要换回用户文档作为主输入。
    format_pass.store(false, Ordering::Relaxed);
    // 收 dump 并落产品缓存（上游 `driver.rs:1825-1838`：遍历内存层里所有 `*.fmt`）。
    let dumped = take_dumped_format(shared);
    let Some((dump_name, bytes)) = dumped else {
        return Err(
            "排版格式缓存没有产出（引擎未生成 .fmt）⇒ 已停止编译：继续只会报一串 \
             Undefined control sequence"
                .to_owned(),
        );
    };
    let target = format_target.ok_or_else(|| {
        "需要生成排版格式缓存，但缓存目录不可用（未注入缓存目录或读取宏包集摘要失败）\
         ⇒ 不会把格式文件写进项目目录——请检查「设置 → 引擎」的缓存目录"
            .to_owned()
    })?;
    if let Some(parent) = target.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return Err(format!("创建排版格式缓存目录失败（{}）：{e}", parent.display()));
        }
    }
    if let Err(e) = std::fs::write(target, &bytes) {
        return Err(format!("写排版格式缓存失败（{}）：{e}", target.display()));
    }
    info!(
        dump = %dump_name,
        bytes = bytes.len(),
        path = %target.display(),
        "format 已生成并落产品缓存（V-02：文件名带 bundle digest）"
    );
    Ok(())
}

/// bib 闸门：`.aux` 请求 bibtex 时，决定"跳过"还是"跑 bibtex + 强制重跑一趟"。
///
/// - 跳过判据：引用集合 / `.bib` 状态与产出 `.bbl` 那次一致，且 `.bbl` 都在
///   （[`bib_pass_skippable`]）。跳过的**不只是** bibtex：上游在 bib 之后无条件重跑一趟排版
///   （`RerunReason::Bibtex`），没有新 `.bbl` 要读就不该多跑那一趟。
/// - 跑的路径：bib 之后**无条件**再跑一趟（`force_rerun = true`）。
///
/// （run_engines 原子拆分⑤：从排版循环逐字抽出，语义不变；返回 `(bib_done, force_rerun)`。）
fn run_bib_gate(
    launcher: &mut CoreBridgeLauncher<'_>,
    shared: &SharedCapture,
    stem: &str,
    aux_name: &str,
    bib_root: &Path,
    bib_sig: &Path,
    wants_full: bool,
    quick_may_continue: bool,
    mut bib_done: bool,
    passes: usize,
) -> Result<(bool, bool), String> {
    let mut force_rerun = false;
    if (wants_full || quick_may_continue) && !bib_done {
        let aux_needing_bib = aux_files_requesting_bibtex(shared, aux_name);
        if !aux_needing_bib.is_empty() {
            let fresh = bib_signature(shared, &aux_needing_bib, bib_root);
            let cached = std::fs::read_to_string(bib_sig)
                .ok()
                .and_then(|t| BibSignature::parse(&t));
            let all_bbls_present = aux_needing_bib.iter().all(|a| {
                capture_len(shared, &a.replace(".aux", ".bbl")) > 0
            });
            if bib_pass_skippable(fresh.as_ref(), cached.as_ref(), all_bbls_present) {
                // 跳过的**不只是** bibtex：上游在 bib 之后无条件重跑一趟排版
                // （`RerunReason::Bibtex`），没有新 `.bbl` 要读就不该多跑那一趟。
                info!(
                    aux = ?aux_needing_bib,
                    "bib 趟跳过：引用集合 / `.bib` 状态与产出 `.bbl` 那次一致"
                );
                bib_done = true;
            } else {
                for aux in &aux_needing_bib {
                    run_bibtex_pass(launcher, aux, stem, shared)?;
                }
                // 签名记的是**产出这份 `.bbl` 的输入**；`.bib` 在编译期间不会变，
                // 所以用跑之前算的那份。判不出签名（`None`）时不写 ⇒ 下次照旧重跑。
                if let Some(sig) = &fresh {
                    if let Err(e) = std::fs::write(bib_sig, sig.format()) {
                        debug!(path = %bib_sig.display(), "写 bib 判据缓存失败（下次会多跑一次 bibtex）：{e}");
                    }
                }
                debug!(aux = ?aux_needing_bib, passes, "bib 趟已完成");
                bib_done = true;
                // 上游 `Some(RerunReason::Bibtex)`：bib 之后**无条件**再跑一趟。
                force_rerun = true;
            }
        }
    }
    Ok((bib_done, force_rerun))
}

/// ⑥ 页哈希（A/B/C 三个功能点的共用判据）→ 转换趟（§3.4 第 7 步）。
/// 返回 `(page_hashes, reuse_pdf)`；计时打点（`phase_ms.2`）留在调用侧。
/// （run_engines 原子拆分⑥：从 IIFE 收尾逐字抽出，语义不变。）
fn run_page_hashes_and_conversion(
    launcher: &mut CoreBridgeLauncher<'_>,
    shared: &SharedCapture,
    xdv_name: &str,
    pdf_name: &str,
    pages_cache: &Path,
    pdf_dst: &Path,
    pdf_id_cache: &Path,
    wants_full: bool,
) -> Result<(Vec<u64>, bool), String> {
    // **必须与子进程档用同一个函数**（`latteset_core::xdv::page_hashes`）：若两套口径不同，
    // 换形态时前端会把整篇判成"变了"（全量重绘）。所以我们**不另写解析器**，直接把捕获表里
    // 的 XDV 字节喂给同一个函数 —— 与子进程档读 `tmp/<stem>.xdv` 拿到的是同一份数据。
    // 这也解释了为什么这里没用 `XdvParser`：流式解析是「编译中页事件」（P5）的入口，
    // 而 A/B/C 只要最终页表，用同一函数才能保证与子进程档**逐页可比**。
    let page_hashes = {
        let bytes = capture_bytes(shared, xdv_name).unwrap_or_default();
        latteset_core::xdv::page_hashes(&bytes)
    };
    let prev_pages = std::fs::read_to_string(pages_cache)
        .ok()
        .and_then(|t| latteset_core::xdv::parse_pages_cache(&t));
    // A（D-L4b）：页逐字节未变 **且** 磁盘 PDF 仍是上次产出的那一份 ⇒ 跳过转换与拷贝。
    // - Quick（编辑触发）：一直允许（"内容没变的编辑"的快速路径）；
    // - Full：产品已批准（2026-11-20）在同样条件下也跳过 —— 页哈希证明排版结果等价，
    //   磁盘身份证明 PDF 未被用户手改/替换/删除，两者同时成立才复用；
    // - `LATTESET_A_FULL=0` 可关（A/B 复核）。
    let allow_full_reuse = !wants_full || full_reuse_enabled();
    let reuse_pdf = allow_full_reuse
        && should_reuse_pdf(
            &page_hashes,
            prev_pages.as_deref(),
            pdf_unchanged_since_we_wrote_it(pdf_dst, pdf_id_cache),
        );
    if reuse_pdf {
        info!(
            pages = page_hashes.len(),
            requested_full = wants_full,
            "页哈希与上次逐页相同，且磁盘 PDF 未被改动：跳过 XDV→PDF 转换与拷贝（复用现有产物）"
        );
    } else {
        let mut pdf_engine = XdvipdfmxEngine::default();
        pdf_engine
            .process(launcher, xdv_name, pdf_name)
            .map_err(|e| format!("XDV→PDF 失败：{e:#}"))?;
    }
    Ok((page_hashes, reuse_pdf))
}

/// 排版循环的输出（run_engines 原子拆分⑦）：趟数 / 稳定性 / 外部工具检出 + 预览打点。
struct TypesetLoopOutputs {
    passes: usize,
    stable: bool,
    unsupported_tool: Option<&'static str>,
    preview_ns: u128,
    preview_paints: u32,
}

/// ⑤ 排版趟 + **重跑循环**（上游 `default_pass` 的主循环；上限 `MAX_TEX_PASSES`）。
/// （run_engines 原子拆分⑦：循环区从 run_engines 逐字外提，语义不变；
///   循环后的收尾（warn / converged / pass_count / info!）留在调用侧。）
///
/// ⑤ 排版趟（§3.4 第 4 步）。上游同款（`driver.rs:1874-1885`）：
///    halt_on_error（默认已是 true，显式写出来）、synctex、显式 build_date。
///    **D-2 / D4 纪律**：`TexEngine::default()` 的 build_date 是 `UNIX_EPOCH`
///    （`engine_xetex/src/lib.rs:92-96`），忘写就会把 `\today` 静默印成 1970-01-01；
///    库内**禁止** `build_date_from_env`（进程级全局，会污染同进程其它步骤）。
/// ⑤ 排版趟 + **重跑循环**（上游 `default_pass` 的主循环；上限 `MAX_TEX_PASSES`）。
///
/// 为什么必须有这个循环：`latex → bibtex → latex` **还不等于**引用解析好了 ——
/// LaTeX 在 `\begin{document}` 读 `.aux`，而 `\bibcite`（引用编号）是**上一趟**才写进去的，
/// 所以 `\cite` 要第三趟才解析出来（实测：第二趟读到 `.bbl` 后仍报
/// `Citation 'knuth1984' undefined` + `Label(s) may have changed. Rerun`）。
/// 也就是说**只有 bib 趟而没有重跑循环，等于白跑**。
///
/// 趟数按请求的强度分档（与 ㉘ 的产品语义对齐）：
/// - `Full`（首编 / 手动编译 / 空闲收敛）：跑到 rerun 相关中间产物**稳定**为止。
/// - `Quick`（编辑触发）：**在预算内**也跑到稳定（见 `quick_pass_allowed`）；收敛就按
///   实际结果报 `Full` ⇒ 前端不亮「引用待更新」、也不再排一次空闲收敛。任一道闸门不过
///   （趟数 / 第 1 趟太慢 / 累计超预算）则停在草稿态，行为与 ㉘ 今天完全一致。
///
/// （run_typeset_loop 原子拆分：循环体内的每趟观测与收尾逐字外提到
///   [`report_pass_page_progress`] / [`verify_first_pass_output`] / [`run_bib_gate_and_decide`] /
///   [`paint_preview_after_pass`]，语义不变。）
fn run_typeset_loop(
    launcher: &mut CoreBridgeLauncher<'_>,
    name: &str,
    stem: &str,
    xdv_name: &str,
    shared: &SharedCapture,
    requests: &Arc<Mutex<Vec<String>>>,
    progress: &Arc<dyn CompileProgress>,
    pages_seen: &Arc<AtomicU32>,
    bib_root: &Path,
    bib_sig: &Path,
    wants_full: bool,
    preview_painter: &mut Option<crate::preview::PartialPainter>,
    t_start: &Instant,
    phase_ms: &mut (u128, u128, u128),
) -> Result<TypesetLoopOutputs, String> {
    let aux_name = format!("{stem}.aux");
    let mut passes = 0usize;
    let mut bib_done = false;
    let mut stable = false;
    let mut unsupported_tool: Option<&'static str> = None;
    // D3③：已上报过的页数（只增不减；超时路径也用它兜页标记证据）。
    let mut reported_pages = 0u32;
    // 预算只算排版循环本身：format 趟（冷缓存要生成 `.fmt`）不占编辑触发档的额度。
    let loop_started = Instant::now();
    // 第 1 趟的墙钟（`quick_pass_allowed` 的第二个条件：一趟就慢的文档不再多跑）。
    let mut first_pass = Duration::ZERO;
    // T14 基线打点：编译中预览（流式出图）累计耗时与次数（只测量，不影响闸门）。
    let mut preview_ns: u128 = 0;
    let mut preview_paints: u32 = 0;
    loop {
        let before = rerun_snapshot(shared);
        let what = if passes == 0 { "排版趟" } else { "排版趟（重跑）" };
        run_tex_pass(launcher, name, what)?;
        passes += 1;
        // ⚠ **每趟都要更新**（原先只在 `passes == 1` 里赋值 ⇒ 第 2 趟及之后的时间被算进
        //    `convert_ms`，2 趟时那个字段虚高约一倍，让人误判"转换是大头"；2026-09-17 实测
        //    M0 夹具：2 趟报 convert=148–151、1 趟报 78–81，而两者的 XDV 完全同尺寸同内容）。
        //    口径：`typeset_ms` = **全部**排版趟；`convert_ms` = 只有 XDV→PDF 那一次。
        phase_ms.1 = t_start.elapsed().as_millis();
        if passes == 1 {
            first_pass = loop_started.elapsed();
            verify_first_pass_output(shared, xdv_name, requests)?;
        }

        // 编辑触发档的收敛预算：每趟算一次，bib 闸门与"还能不能再跑一趟"共用同一个判断
        // （Full 不设这道闸门，它的上限就是下面的 `MAX_TEX_PASSES`）。
        let quick_may_continue = quick_pass_allowed(passes, first_pass, loop_started.elapsed());

        // D3③ 页进度（见 [`report_pass_page_progress`]）。
        reported_pages =
            report_pass_page_progress(shared, xdv_name, pages_seen, progress, reported_pages);

        // 外部工具类（biber / makeindex / glossaries）：内嵌形态不跑外部工具 ⇒ 登记后
        // **不得声称已收敛**（下面 kind 会退回 Quick）。检出信号取上游口径
        // （见 [`detect_unsupported_tools`]）；**仅 Some 才覆盖**：保留原内联写法的
        // "粘滞"语义（一旦检出跨趟持续，同趟内最后命中者优先）。
        if let Some(tool) = detect_unsupported_tools(shared, stem) {
            unsupported_tool = Some(tool);
        }

        // bib 闸门 + 重跑决策（见 [`run_bib_gate_and_decide`]；`bib_done` 跨趟粘滞，用独立名接住再回写）。
        let (bib_done_next, decision) = run_bib_gate_and_decide(
            launcher,
            shared,
            stem,
            &aux_name,
            bib_root,
            bib_sig,
            wants_full,
            quick_may_continue,
            bib_done,
            passes,
            &before,
            first_pass,
            loop_started,
        )?;
        bib_done = bib_done_next;
        if decision == RerunDecision::Stable {
            stable = true;
        }
        if decision != RerunDecision::Continue {
            break;
        }

        // ㉞ 流式出图（见 [`paint_preview_after_pass`]）。
        paint_preview_after_pass(preview_painter, first_pass, &mut preview_ns, &mut preview_paints);
    }
    Ok(TypesetLoopOutputs {
        passes,
        stable,
        unsupported_tool,
        preview_ns,
        preview_paints,
    })
}

/// 一趟收尾后的收敛决策（run_typeset_loop 原子拆分：自循环体逐字外提，语义不变）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RerunDecision {
    /// 中间产物已稳定（收敛）。
    Stable,
    /// 重跑到上限 `MAX_TEX_PASSES` 仍未收敛。
    CapReached,
    /// 编辑触发档预算用尽：停在草稿态（交给 ㉘ 的空闲收敛）。
    QuickBudgetStopped,
    /// 继续下一趟。
    Continue,
}

/// D3③ 页进度：内嵌形态没有子进程 stdout 的 `[N]` 可扫，但捕获表里的 XDV 就是
/// 权威页表 ⇒ 每趟收尾数一次完整页，**数值变大才发**（CompileProgress::pages 契约）。
/// 成本 = O(XDV 字节)，与一次页哈希同量级；这里只数页、不算哈希（哈希留给收尾的 A 闸门）。
/// 返回最新的"已上报页数"（只增不减；超时路径也用它兜页标记证据）。
fn report_pass_page_progress(
    shared: &SharedCapture,
    xdv_name: &str,
    pages_seen: &Arc<AtomicU32>,
    progress: &Arc<dyn CompileProgress>,
    reported_pages: u32,
) -> u32 {
    let pages_now = captured_pages(shared, xdv_name);
    if pages_now > reported_pages {
        progress.pages(pages_now);
        pages_seen.store(pages_now, Ordering::Relaxed);
        return pages_now;
    }
    reported_pages
}

/// TeX 没产出预期输出文件时要**明说**（上游 `driver.rs:1900-1904`；多因文档为空），
/// 否则错误会以"XDV→PDF 失败"的形式出现、指向错误的方向。
fn verify_first_pass_output(
    shared: &SharedCapture,
    xdv_name: &str,
    requests: &Arc<Mutex<Vec<String>>>,
) -> Result<(), String> {
    if capture_len(shared, xdv_name) == 0 {
        return Err(format!(
            "排版没有产出中间文件 {xdv_name}（空文档或引擎提前停下）；引擎请求的输入：{}",
            summarize(&requests.lock().unwrap_or_else(|e| e.into_inner()).clone())
        ));
    }
    Ok(())
}

/// bib 闸门（见 [`run_bib_gate`]）+ 闸门后的重跑决策（run_typeset_loop 原子拆分：自循环体
/// 逐字外提，语义不变）。bib 闸门可强制重跑（`force_rerun`），决策据此判断"要不要查稳定"；
/// `bib_done` 跨趟粘滞，用独立名接住再返回（避免遮蔽）。
#[allow(clippy::too_many_arguments)]
fn run_bib_gate_and_decide(
    launcher: &mut CoreBridgeLauncher<'_>,
    shared: &SharedCapture,
    stem: &str,
    aux_name: &str,
    bib_root: &Path,
    bib_sig: &Path,
    wants_full: bool,
    quick_may_continue: bool,
    bib_done: bool,
    passes: usize,
    before: &std::collections::BTreeMap<String, u64>,
    first_pass: Duration,
    loop_started: Instant,
) -> Result<(bool, RerunDecision), String> {
    let (bib_done_next, force_rerun) = run_bib_gate(
        launcher,
        shared,
        stem,
        aux_name,
        bib_root,
        bib_sig,
        wants_full,
        quick_may_continue,
        bib_done,
        passes,
    )?;
    if !force_rerun {
        let now = rerun_snapshot(shared);
        if now == *before {
            return Ok((bib_done_next, RerunDecision::Stable));
        }
        // 决策日志（roadmap ㉛）：不点名是哪个中间产物在变，"永远 2 趟"就无从查起。
        let changed: Vec<&str> = before
            .keys()
            .chain(now.keys())
            .filter(|k| before.get(*k) != now.get(*k))
            .map(String::as_str)
            .collect();
        debug!(passes, changed = ?changed, force = force_rerun, "重跑：中间产物仍在变");
    }
    if passes >= MAX_TEX_PASSES {
        warn!(
            passes,
            "重跑到上限仍未收敛：停在 {MAX_TEX_PASSES} 趟（引用/目录可能仍落后）"
        );
        return Ok((bib_done_next, RerunDecision::CapReached));
    }
    if !wants_full && !quick_may_continue {
        // ㉛ 决策日志：为什么停在草稿态（否则"编辑触发档为什么还落后一趟"无从查起）。
        debug!(
            passes,
            first_pass_ms = first_pass.as_millis() as u64,
            elapsed_ms = loop_started.elapsed().as_millis() as u64,
            first_pass_max_ms = QUICK_FIRST_PASS_MAX.as_millis() as u64,
            max_passes = QUICK_MAX_PASSES,
            budget_ms = QUICK_CONVERGENCE_BUDGET.as_millis() as u64,
            "编辑触发档不再追收敛：停在草稿态（交给 ㉘ 的空闲收敛）"
        );
        return Ok((bib_done_next, RerunDecision::QuickBudgetStopped));
    }
    Ok((bib_done_next, RerunDecision::Continue))
}

/// ㉞ 流式出图：走到这里 = **确定还会再跑一趟**（两个 `break` 都过了），
/// 而这一趟刚收尾 ⇒ 引擎全局锁是空的。此刻出图既新鲜（前缀就是刚排完的那份）
/// 又不排队、不拖慢下一趟。放在循环末尾而不是开头，正是为了这个"确定"。
fn paint_preview_after_pass(
    preview_painter: &mut Option<crate::preview::PartialPainter>,
    first_pass: Duration,
    preview_ns: &mut u128,
    preview_paints: &mut u32,
) {
    if let Some(painter) = preview_painter.as_mut() {
        let paint_started = Instant::now();
        painter.paint(first_pass);
        *preview_ns += paint_started.elapsed().as_nanos();
        *preview_paints += 1;
    }
}

#[async_trait]
impl CompileRunner for TectonicLibRunner {
    async fn compile(&self, req: CompileRequest, cancel: CancellationToken) -> CompileOutcome {
        let stem = root_stem(&req.root_file);
        let name = input_name(&req.root_file, &req.project_root);
        let tmp_dir = req.project_root.join(OUT_DIR);
        let pdf_dst = req.project_root.join(format!("{stem}.pdf"));

        // 方案 §5.4 / P-G4：输出目录由产品自建（Tectonic 自己不会建 `-o` 目录）。
        if let Err(e) = std::fs::create_dir_all(&tmp_dir) {
            debug!(dir = %tmp_dir.display(), "创建 tmp/ 目录失败（继续尝试编译）：{e}");
        }

        // 判据 3：主文件**直喂内存**（方案 §4.1 HL-1；见 [`read_root_file`]）。
        let (root_bytes, root_read_ns) = match read_root_file(self.fs.as_ref(), &req.root_file).await {
            Ok(v) => v,
            Err(outcome) => return outcome,
        };

        // bundle 的**打开**放到阻塞段里做（`Box<dyn Bundle>` 不是 `Send`，见 `run_engines` 头注）。
        let shared: SharedCapture = new_capture();
        // 预热上一趟的中间产物（`tmp/`）：让重跑判据有"上一趟"可比较，重复编译收敛的文档只需 1 趟。
        seed_previous_intermediates(&shared, &tmp_dir);
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let log_ring: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        // D3③：已上报过的最大页（超时证据用它兜住"状态环尾部窗口没截到页标记"的情形）。
        let pages_seen = Arc::new(AtomicU32::new(0));
        // D3②：超时取证要用的别名 —— 原值紧接着会被 move 进阻塞段。
        let log_name = format!("{stem}.log");
        let shared_for_timeout = shared.clone();
        let ring_for_timeout = log_ring.clone();
        let pages_for_timeout = pages_seen.clone();
        // 超时诊断的"首次编译"判据：**开始时**有没有上一趟的 `.aux`（必须在本次排版前看）。
        let had_aux = self.fs.exists(&tmp_dir.join(format!("{stem}.aux"))).await.unwrap_or(false);
        // V-06：协作式取消标志。置位后 `TectonicIo` 的每个入口立刻报错 ⇒ 引擎在**下一个
        // I/O 回调**处中止，而不是跑完当前趟（这是 LIB-9「下个回调报错」口径的落地）。
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_for_task = cancel_flag.clone();
        let progress = self.progress.clone();
        let bundle_source = self.bundle.clone();
        let only_cached = self.only_cached;
        let cache_dir = self.cache_dir.clone();
        let requested_kind = req.kind;
        let project_root = req.project_root.clone();
        let root_file = req.root_file.clone();
        let mut blocking = Box::pin(tokio::task::spawn_blocking(move || {
            run_engines(
                bundle_source,
                only_cached,
                cache_dir,
                project_root,
                tmp_dir,
                root_bytes,
                stem,
                name,
                root_file,
                pdf_dst,
                requested_kind,
                progress,
                log_ring,
                requests,
                shared,
                cancel_for_task,
                pages_seen,
                root_read_ns,
            )
        }));

        // 超时/取消：内嵌形态**无法树杀**，但**不是**"只能放弃等待"——置协作式取消标志后，
        // `TectonicIo` 会在下一个 I/O 回调处返回错误，引擎随即中止该趟（V-06 / LIB-9）。
        // 上界 = 一次输出写 / 输入打开回调的间隔（实测数字见 docs/dev/tectonic-library.md）。
        // `ENGINE_LOCK` 仍保证进程内不并发两个引擎。
        tokio::select! {
            joined = &mut blocking => match joined {
                Ok(outcome) => outcome,
                Err(e) => CompileOutcome::IoError {
                    message: format!("编译线程异常终止：{e}。请重试；若再次出现请附带此信息反馈"),
                },
            },
            _ = tokio::time::sleep(req.timeout) => {
                // 超时慢路径（置取消标志 + 收尾宽限 + 取证，见 [`timeout_outcome`]）。
                timeout_outcome(
                    &req,
                    had_aux,
                    &mut blocking,
                    &cancel_flag,
                    &shared_for_timeout,
                    &log_name,
                    &ring_for_timeout,
                    &pages_for_timeout,
                    self.fs.as_ref(),
                )
                .await
            }
            _ = cancel.cancelled() => {
                warn!("内嵌引擎编译收到手动终止：置协作式取消标志（引擎在下一个 I/O 回调处中止）");
                cancel_flag.store(true, Ordering::Relaxed);
                CompileOutcome::Aborted
            }
        }
    }
}

/// 判据 3：主文件**直喂内存**（方案 §4.1 HL-1）。读取在 async 侧（走注入的 FileSystem）。
/// T14 基线打点：主文件读耗时（prep_ms 的一半；bundle 打开在阻塞段里另计）。
/// 返回 `(字节, 读取耗时 ns)`；失败返回带原错误文案的 `IoError`。
///
/// （compile 原子拆分：自 `compile` 逐字外提，语义不变。）
async fn read_root_file(
    fs: &dyn FileSystem,
    root_file: &Path,
) -> Result<(Vec<u8>, u128), CompileOutcome> {
    let root_read_started = Instant::now();
    match fs.read_bytes(root_file).await {
        Ok(b) => Ok((b, root_read_started.elapsed().as_nanos())),
        Err(e) => Err(CompileOutcome::IoError {
            message: format!("读取根文件失败（{}）：{e}", root_file.display()),
        }),
    }
}

/// 超时慢路径（compile 原子拆分：自 `compile` 的 select 超时分支逐字外提，语义不变）。
/// 置协作式取消标志后给引擎一小段收尾宽限（`TIMEOUT_CANCEL_GRACE`：在**下一个 I/O 回调**处
/// 中止，`.log` 与状态环那时才是中止后的完整证据；这段等待计入超时返回值），
/// 再采集诊断证据（.log + 状态环尾部 + 已上报页 + 首编判据）返回 `Timeout`。
#[allow(clippy::too_many_arguments)]
async fn timeout_outcome(
    req: &CompileRequest,
    had_aux: bool,
    blocking: &mut std::pin::Pin<Box<tokio::task::JoinHandle<CompileOutcome>>>,
    cancel_flag: &Arc<AtomicBool>,
    shared: &SharedCapture,
    log_name: &str,
    ring: &Arc<Mutex<Vec<String>>>,
    pages_seen: &Arc<AtomicU32>,
    fs: &dyn FileSystem,
) -> CompileOutcome {
    let timeout = req.timeout;
    warn!(timeout = timeout.as_secs(), "内嵌引擎编译超时：置协作式取消标志（引擎在下一个 I/O 回调处中止）");
    cancel_flag.store(true, Ordering::Relaxed);
    let settled = tokio::time::timeout(TIMEOUT_CANCEL_GRACE, blocking).await.is_ok();
    let log_text = capture_text(shared, log_name);
    let status_tail = ring
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .join("\n");
    let observed = pages_seen.load(Ordering::Relaxed);
    let evidence = timeout_evidence_text(
        &log_text,
        &status_tail,
        (observed > 0).then_some(observed),
    );
    // "项目里有多少 .tex"只为诊断用（首编规模判据），只在超时这条慢路径上扫。
    let tex_files = latteset_core::project::collect_tex_files(fs, &req.project_root)
        .await
        .ok()
        .map(|v| v.len());
    let entry = timeout_entry(timeout, had_aux, tex_files, &evidence, settled);
    debug!(
        timeout_secs = timeout.as_secs(),
        first_build = !had_aux,
        tex_files = ?tex_files,
        pages = ?pages_typeset(&evidence),
        settled,
        log_bytes = log_text.len(),
        "内嵌编译超时：已采集诊断证据（.log + 状态尾部 + 已上报页）"
    );
    CompileOutcome::Timeout { entry }
}

// ===================== 首启 format 预热（T18） =====================
//
// 产品决定（2026-11-20）：`.fmt` **不随包**，改为应用首启**后台预热**生成 —— 把 ~1s 的冷缓存首编
// 等待藏到用户打开项目/打字期间。`prewarm_format` 只跑 **initex + dump**（等价 runner 里的 format
// 分支），**不跑用户文档**；成功才把 `.fmt` 原子落进产品缓存；失败静默（不影响启动与后续首编）。

/// 首启预热的判定结果（GUI 只记日志/上报，**不**据此让启动失败）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrewarmOutcome {
    /// 本次实际生成并落盘。
    Generated,
    /// 已有缓存（无需再跑 initex）。
    AlreadyCached,
    /// 没有可用的**本地/已缓存** bundle（网络 bundle 冷缓存）⇒ 启动期跳过（不联网）。
    SkippedNoBundle,
    /// 失败（静默；下次首编会照常自行生成）。`msg` 只进日志，不弹给用户。
    Failed(String),
}

/// 预热互斥状态（进程级一次性）：`Running` 期间别的预热/编译要等它收尾，避免同一份 format
/// 被"后台预热"与"用户首编"各生成一次（引擎锁只串行、不会去重）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GatePhase {
    Idle,
    Running,
    Done,
    Failed,
}

struct PrewarmGate {
    phase: Mutex<GatePhase>,
    cv: Condvar,
}

static PREWARM_GATE: OnceLock<Arc<PrewarmGate>> = OnceLock::new();

fn prewarm_gate() -> &'static Arc<PrewarmGate> {
    PREWARM_GATE.get_or_init(|| Arc::new(PrewarmGate {
        phase: Mutex::new(GatePhase::Idle),
        cv: Condvar::new(),
    }))
}

/// 编译入口等预热收尾：预热正在生成同一份 format 时先等它结束，再判定缓存命中
/// （否则首编会把"预热正在生成"看成"没有缓存"，白跑一趟 initex）。
///
/// 没有预热发生过（`OnceLock` 未初始化）⇒ 立即返回，零开销。
fn wait_for_prewarm() {
    let Some(gate) = PREWARM_GATE.get() else { return };
    let mut phase = gate.phase.lock().unwrap_or_else(|e| e.into_inner());
    if *phase != GatePhase::Running {
        return;
    }
    let deadline = Instant::now() + PREWARM_WAIT_TIMEOUT;
    while *phase == GatePhase::Running {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            debug!("等首启 format 预热超时：继续按「无缓存」处理（首编会自行生成）");
            break;
        };
        let (guard, _) = gate.cv.wait_timeout(phase, remaining).unwrap_or_else(|e| e.into_inner());
        phase = guard;
    }
}

/// 编译在入口最多等预热多久（预热是一次 initex 趟，正常 ~1s；超时就不再等、按无缓存继续）。
const PREWARM_WAIT_TIMEOUT: Duration = Duration::from_secs(60);

/// 首启 format 预热：只跑 initex + dump，成功才把 `.fmt` **原子**落进 `<cache>/formats/`。
///
/// 预热计划见 [`crate::bundle::prewarm_plan`]：**在线源先做零网络判定**（本地缓存标记可用且未过期
/// 才进 `open_bundle`，否则直接 `SkippedNoBundle`）——上游 `detect_bundle` 对 http 源在缓存冷时
/// 会联网取 digest，启动预热不得走那条路。**失败静默**：返回 [`PrewarmOutcome::Failed`] 只供日志，
/// 不写半成品（半成品会被首编当成"缓存命中"）、不影响启动与后续首编。
pub fn prewarm_format(bundle: &BundleSource, cache_dir: &Path) -> PrewarmOutcome {
    let only_cached = match crate::bundle::prewarm_plan(bundle, cache_dir) {
        crate::bundle::PrewarmPlan::Skip => return PrewarmOutcome::SkippedNoBundle,
        crate::bundle::PrewarmPlan::Prewarm { only_cached } => only_cached,
    };
    let open = match open_bundle(bundle, only_cached, Some(cache_dir.to_path_buf())) {
        Ok(Some(b)) => b,
        Ok(None) => return PrewarmOutcome::SkippedNoBundle,
        Err(msg) => {
            // 在线 bundle 的"只读缓存未命中"是**正常跳过**（启动期不联网）；本地 bundle 失败才是真失败。
            return if only_cached { PrewarmOutcome::SkippedNoBundle } else { PrewarmOutcome::Failed(msg) };
        }
    };
    let mut open = open;
    let digest = match bundle_digest(&mut *open) {
        Ok(d) => d,
        Err(msg) => return PrewarmOutcome::Failed(msg),
    };
    let format_cache_dir = cache_dir.join("formats");
    let target = match crate::io::format_cache_path(
        Some(&format_cache_dir),
        Some(&digest),
        crate::FORMAT_NAME,
    ) {
        Ok(p) => p,
        Err(msg) => return PrewarmOutcome::Failed(msg),
    };
    if target.is_file() {
        return PrewarmOutcome::AlreadyCached;
    }

    let gate = prewarm_gate();
    {
        let mut phase = gate.phase.lock().unwrap_or_else(|e| e.into_inner());
        while *phase == GatePhase::Running {
            phase = gate.cv.wait(phase).unwrap_or_else(|e| e.into_inner());
        }
        // 等锁期间可能已有另一路生成（或首编自己跑完了）。
        if target.is_file() {
            return PrewarmOutcome::AlreadyCached;
        }
        *phase = GatePhase::Running;
    }

    let started = Instant::now();
    let result = generate_format_prewarm(
        Some(open),
        digest,
        format_cache_dir,
        cache_dir.to_path_buf(),
        target,
    );
    let mut phase = gate.phase.lock().unwrap_or_else(|e| e.into_inner());
    let outcome = match result {
        Ok(()) => {
            *phase = GatePhase::Done;
            info!(
                prewarm_ms = started.elapsed().as_millis() as u64,
                "首启 format 预热完成（.fmt 已落产品缓存）"
            );
            PrewarmOutcome::Generated
        }
        Err(msg) => {
            *phase = GatePhase::Failed;
            debug!(
                prewarm_ms = started.elapsed().as_millis() as u64,
                %msg,
                "首启 format 预热失败（静默：首编会自行生成）"
            );
            PrewarmOutcome::Failed(msg)
        }
    };
    gate.cv.notify_all();
    outcome
}

/// 真正跑 initex 趟并落盘（与 `run_engines` 的 format 分支同序；改动要两边同步）。
fn generate_format_prewarm(
    bundle: Option<Box<dyn Bundle>>,
    digest: String,
    format_cache_dir: PathBuf,
    project_root: PathBuf,
    target: PathBuf,
) -> Result<(), String> {
    let shared = new_capture();
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut io = TectonicIo::new(
        project_root,
        None,
        bundle,
        Some(digest),
        Some(format_cache_dir),
        shared.clone(),
        requests,
        None,
    );
    // format 趟开关：主输入换成合成的 `\input tectonic-format-latex.tex`（上游 `enter_format_mode`）。
    io.set_format_pass(Arc::new(AtomicBool::new(true)));
    let mut driver = MinimalDriver::new(io);
    let progress: Arc<dyn CompileProgress> = Arc::new(NoProgress);
    let log_ring: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut status = ProgressStatus::new(progress, log_ring);
    let result = {
        let mut launcher = CoreBridgeLauncher::new(&mut driver, &mut status);
        (|| -> Result<(), String> {
            let mut init = TexEngine::default();
            init.halt_on_error_mode(true);
            init.initex_mode(true);
            init.build_date(SystemTime::now());
            let outcome = init
                .process(&mut launcher, crate::io::FORMAT_DUMP_PLACEHOLDER, "texput")
                .map_err(|e| format!("预热 initex 趟失败：{e:#}"))?;
            if matches!(outcome, TexOutcome::Errors) {
                return Err("预热失败：initex 趟报 Errors（format 没建起来）".to_owned());
            }
            let Some((_name, bytes)) = take_dumped_format(&shared) else {
                return Err("预热失败：initex 趟没有产出任何 `*.fmt`".to_owned());
            };
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!("预热失败：建 format 缓存目录失败（{}）：{e}", parent.display())
                })?;
            }
            // 原子落盘：半成品不能被首编当成"缓存命中"。
            let tmp = target.with_extension("fmt.tmp");
            std::fs::write(&tmp, &bytes)
                .map_err(|e| format!("预热失败：写 format 临时文件失败（{}）：{e}", tmp.display()))?;
            if let Err(e) = std::fs::rename(&tmp, &target) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("预热失败：落盘 format 失败（{}）：{e}", target.display()));
            }
            Ok(())
        })()
    };
    drop(driver);
    result
}

#[cfg(test)]
mod tests;
