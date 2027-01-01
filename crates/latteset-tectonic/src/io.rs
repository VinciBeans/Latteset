//! 自持输出层：`IoProvider` 适配器（方案 §3.3 的 `TectonicIo` / §3.4 第 1 步）。
//!
//! 三层输入解析顺序（方案 §5.4）：**内存直喂**（主文件、以及我们生成的中间产物）→
//! **项目磁盘**（`\input` 的子文件、图片等真实文件）→ **bundle**（宏包/字体/cmap）。
//! 输出一律先落到本层的捕获表（`IoCapture`），再由 runner 决定写哪些到 `tmp/`。
//!
//! **ADR-0010 例外（X-5）**：`IoProvider` 是**同步** trait（`tectonic_io_base` 的
//! `crates/io_base/src/lib.rs:433-533`），而 core 的 `FileSystem` 是 **async**
//! （`crates/latteset-core/src/project/fs.rs:15-16`）⇒ 在本层里无法调用 `FileSystem`。
//! 因此本 crate 直接使用 `std::fs`（只在自己的 `spawn_blocking` 线程里、只碰
//! `project_root` 与 `tmp/`），这正是方案 §4.2 X-5 登记的"第二个落点"。
//!
//! **两处 2026-09-15 的修正（t24，来自 t23 复审的 V-02 / V-06）**：
//! - **format 缓存名以 bundle digest 为键**（[`format_file_name`]）：先前是 `{stem}.fmt` 裸名，
//!   **换 bundle 会复用旧 format**（正确性风险）；现在口径与上游 `FormatCache::path_for_format`
//!   （`src/io/format_cache.rs:42-61`）一致，取不到 digest 时**显式报错**、不退回裸名。
//! - **协作式取消**（[`CANCEL_MESSAGE`]）：库形态没有进程可树杀，但取消置位后**每个 I/O 入口**
//!   立刻返回错误 ⇒ 引擎在**下一个回调**处中止，而不是跑完当前趟（LIB-9 的"下个回调报错"口径）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use tectonic_bundles::Bundle;

use crate::bundle::FORMAT_SERIAL;

// 模块拆分：构造/配置在 builder，IoProvider 实现在 provider（均自本文件逐字外移）。
mod builder;
mod provider;

/// 块粒度（方案 §3.4 第 8 步 / t5 §4.2）：输出写句柄按这个粒度通知观察者。
///
/// 上游 C 侧 `DVI_BUF_SIZE = 16384` 才 `dvi_swap`（`xetex-shipout.c:11/67-77`），
/// `ttstub_output_flush` 的 9 个调用点参数全是 `rust_stdout` ⇒ XDV 句柄**从不** flush。
/// 所以逐页事件只能靠我们**自己的写句柄**在每块数据到达时累计（t5 §4.2 实测：
/// 16 KB 时已完成 4 页、243 KB 时 26 页）。
pub const OBSERVE_CHUNK: usize = 16 * 1024;

/// 取消消息（V-06 / LIB-9）：置位后 I/O 入口立刻用它报错，引擎在**下一个回调**处中止。
pub const CANCEL_MESSAGE: &str =
    "Latteset：编译已取消 —— 内嵌引擎在下一个 I/O 回调处中止（无法强制结束）";

/// format 趟传给 `TexEngine::process` 的 **format 名占位串**（上游同值：`src/driver.rs:1802`）。
///
/// 上游注释点名了它是**占位**：dump 出来的字节由 driver 自己收走、再按 format 的 **stem**
/// 写进 format 缓存（`driver.rs:1836` 的 "intentionally pass 'stem', not 'name'"）。
///
/// **实测补充（2026-09-15，本机）**：引擎真正 dump 出的文件名取自 `input_file_name`
/// （我们传 `"texput"` ⇒ 文件叫 `texput.fmt`），**不是**这个占位串 ⇒ 收集时必须按 `*.fmt`
/// 后缀匹配，不能按名字匹配（`runner.rs` 的 `take_dumped_format` 就是这么做的）。
pub const FORMAT_DUMP_PLACEHOLDER: &str = "UNUSED.fmt";

/// format 趟的**合成主输入**（上游 `BridgeState::enter_format_mode`，`src/driver.rs:263-267`：
/// `format!("\\input {format_file_name}")`）。
///
/// 为什么不能拿用户文档当 initex 趟的主输入：initex 趟的产物是 **format**，它的输入必须是
/// bundle 里的 format 源（`tectonic-format-latex.tex` → `\input xelatex.ini`）。喂用户文档
/// 会得到一个没有 LaTeX 宏的"format"（实测症状：排版趟报 `! Undefined control sequence.
/// \documentclass`，且缓存目录里没有 `.fmt`）。
pub fn format_primary_source(format_name: &str) -> String {
    let stem = format_name.split('.').next().unwrap_or(format_name);
    format!("\\input tectonic-format-{stem}.tex")
}

/// 本层捕获到的所有输出（名字 → 字节）与状态。
///
/// 用 `Arc<Mutex<..>>` 共享而不是由 driver 独占：runner 在引擎跑完后要取回这些字节，
/// 观察者（P5 的逐块解析）也要能在引擎**运行中**读同一份缓冲。
#[derive(Debug, Default)]
pub struct IoCapture {
    /// 输出文件：名字与引擎请求的完全一致（`main.pdf` / `main.log` / `main.synctex.gz` …）。
    pub files: HashMap<String, Vec<u8>>,
    /// 已写字节总数（按输出名累计）：观察者与证据都用它。
    pub written: HashMap<String, usize>,
    /// 逐块通知（`name`, 累计字节）：P5 的 `XdvParser::parse(chunk)` 消费它。
    pub chunks: Vec<(String, usize)>,
    /// **bundle 段累计耗时（纳秒）**：LIB-2 要的"bundle 缓存"分段证据。
    /// 常驻档能不能省掉它，取决于 bundle 是否也常驻 —— 这个数字是那个决定的输入。
    pub bundle_read_ns: u128,
    /// bundle 段被读的次数（与 `bundle_read_ns` 一起给"每次多少 ns"）。
    pub bundle_read_n: u64,
    /// **format 段累计耗时（纳秒）**：只含我们 I/O 层读 `.fmt` 的部分（引擎解析在 C 侧，量不到）。
    pub format_read_ns: u128,
}

impl IoCapture {
    pub fn bytes(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(|v| v.as_slice())
    }

    /// **打开输出即截断**（上游 mem 层同语义：`\openout` 是新建一个缓冲，不是续写）。
    ///
    /// 少了这一条会出真错（2026-09-15 实测）：第二趟的 `.aux` 会**追加**在第一趟后面 ⇒
    /// `.aux` 每趟变长 ⇒ 重跑判据永远判"变了" ⇒ 跑满 6 趟仍不收敛，并报
    /// `There were multiply-defined labels`；`.log` 也会把历趟拼在一起，让错误清单失真。
    pub fn reset_for_output(&mut self, name: &str) {
        self.files.entry(name.to_owned()).or_default().clear();
        self.written.insert(name.to_owned(), 0);
        self.chunks.retain(|(n, _)| n != name);
    }
}

pub type SharedCapture = Arc<Mutex<IoCapture>>;

pub fn new_capture() -> SharedCapture {
    Arc::new(Mutex::new(IoCapture::default()))
}

/// format 缓存文件名（上游口径，V-02）。
///
/// 上游 `FormatCache::path_for_format` 是 `format!("{}-{}-{}.fmt", bundle_digest, name, FORMAT_SERIAL)`
/// （`test_file/tectonic-src/src/io/format_cache.rs:55-58`），本机真实缓存里也能看到同形态的
/// `6ffe0558…-latex-33.fmt` ⇒ 我们照抄该口径：**digest 是缓存键**，换 bundle 自然换文件名、
/// 不会复用旧 format。
///
/// 注：t23 复审给的简写是 `{digest}-{FORMAT_SERIAL}.fmt`，少了中间的 format 名；**以上游源码与
/// 真实缓存文件为准**（本节两条出处都可核）。
pub fn format_file_name(bundle_digest: &str, format_name: &str) -> String {
    let stem = format_name.split('.').next().unwrap_or(format_name);
    format!("{bundle_digest}-{stem}-{FORMAT_SERIAL}.fmt")
}

/// format 缓存**路径**（两条硬约束的唯一落点；[`TectonicIo::format_path`] 与 runner 的
/// "收集 dump 并落盘"共用它，避免两处各拼一次名字）。
///
/// ① 未注入缓存目录 ⇒ 报错（方案 §5.2 硬约束：format 不得落项目目录）；
/// ② 取不到 bundle digest ⇒ **报错**，不得退回裸名 —— 裸名会让"换 bundle"复用旧 format
///    （正确性风险，t23 的 V-02）。
pub fn format_cache_path(
    cache_dir: Option<&Path>,
    bundle_digest: Option<&str>,
    format_name: &str,
) -> Result<PathBuf, String> {
    let dir = cache_dir.ok_or_else(|| {
        "库形态未注入 format 缓存目录（方案 §5.2 硬约束：format 必须落产品缓存目录，\
         不得落项目目录）"
            .to_owned()
    })?;
    let digest = bundle_digest.ok_or_else(|| {
        "拿不到 bundle digest（`Bundle::get_digest()` 未取到）⇒ 拒绝用裸名 format 缓存：\
         裸名会在换 bundle 时复用旧 format（V-02）"
            .to_owned()
    })?;
    Ok(dir.join(format_file_name(digest, format_name)))
}


/// `IoProvider` 适配器（自持输出层）。
pub struct TectonicIo {
    /// 项目根：磁盘输入的解析基准，也是只允许写 `tmp/` 的边界。
    project_root: PathBuf,
    /// 输出镜像目录（`tmp/`）：`Some` ⇒ 输出同时落盘，产物落点与子进程档一致（方案 §5.4）。
    mirror_dir: Option<PathBuf>,
    /// 内存直喂输入（主文件 `.tex`、以及我们自己生成的中间文件）。
    injected: HashMap<String, Vec<u8>>,
    /// 支持文件层（宏包/字体/cmap）。`None` = 没有可用 bundle（失败要显式报，不许静默）。
    bundle: Option<Box<dyn Bundle>>,
    /// **bundle digest**（`Bundle::get_digest()`）：format 缓存键（V-02）。`None` = 无 bundle。
    bundle_digest: Option<String>,
    /// format 缓存目录（产品缓存目录下的 `formats/`）。**必须显式注入**：
    /// 上游 `format_cache_path` 默认落**项目目录**（t3 §5.1 / HL-11）⇒ 不注入就会把
    /// 24 MB 的 `.fmt` 扔进用户项目。`None` ⇒ 不落盘（只在内存里用一次）。
    format_cache_dir: Option<PathBuf>,
    shared: SharedCapture,
    /// 本层的输入请求流水（`ram:` / `disk:` / `bundle:` / `mem:`（产物层） / `missing:` / `nobundle:` / `format:`）：
    /// 失败时用它给出"缺什么"的可读证据。与 runner 共享同一份（引擎借用本层后无法再取回）。
    requests: Arc<Mutex<Vec<String>>>,
    /// **协作式取消标志**（V-06）：置位后每个 I/O 入口立刻返回 [`CANCEL_MESSAGE`]。
    cancel: Option<Arc<AtomicBool>>,
    /// **format 趟开关**（上游 `enter_format_mode`/`leave_format_mode`，`src/driver.rs:263-272`）：
    /// 置位期间主输入换成 [`format_primary_source`]（合成的 `\input tectonic-format-latex.tex`），
    /// 且**输出不镜像到 `tmp/`**（format 趟是准备步骤，上游在它结束后清空整个内存层）。
    ///
    /// 为什么用共享 `Arc<AtomicBool>` 而不是 `&mut self` 方法：driver 一旦持有本层，runner 就再也
    /// 拿不到 `&mut`（`CoreBridgeLauncher::new(&mut driver, …)`），而 format 趟与排版趟**必须走
    /// 同一个 driver**（bundle 在 IoProvider 里、`Box<dyn Bundle>` 不可共享）⇒ 只能靠共享标志
    /// 在两次 `process` 之间切换。
    format_pass: Option<Arc<AtomicBool>>,
}

#[cfg(test)]
mod tests;