//! 引擎准备与落点计算（自 runner.rs 逐字外移）：`prepare_engine` 等预热、组装预览 painter、开
//! bundle/digest、建 io/driver/status；`EnginePaths`/`compute_engine_paths` 预算全部缓存落点。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use latteset_core::scheduler::CompileProgress;
use latteset_core::types::CompileKind;
use tectonic_bridge_core::MinimalDriver;
use tectonic_bundles::Bundle;

use crate::bundle::{BundleSource, bundle_digest, open_bundle};
use crate::io::{SharedCapture, TectonicIo};
use crate::status::ProgressStatus;

use super::bib_skip::bib_signature_path;
use super::engine_run::{EngineRun, PreparedEngine};
use super::pdf_identity::pdf_identity_cache_path;
use super::prewarm::wait_for_prewarm;

/// ①–⑤：等预热、组装预览 painter、开 bundle/digest、算落点、建 io/driver/status。
/// `open_bundle_with_digest` 的 Err 经 `?` 原样交回，由 `run_engines` 统一映射为 IoError。
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_engine(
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
pub(crate) struct EnginePaths {
    format_cache_dir: Option<PathBuf>,
    pub(crate) format_target: Option<PathBuf>,
    pub(crate) pages_cache: PathBuf,
    pub(crate) pdf_id_cache: PathBuf,
    pub(crate) bib_sig: PathBuf,
    pub(crate) bib_root: PathBuf,
    pub(crate) mirror_dir: PathBuf,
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
