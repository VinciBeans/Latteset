//! 首启 format 预热（自 runner.rs 逐字外移）。
//!
//! 职责：应用首启后台预热生成 `.fmt`（只跑 initex + dump，成功才原子落进产品缓存、失败静默），
//! 以及编译入口对预热闸门的等待（`wait_for_prewarm`）。

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use latteset_core::scheduler::{CompileProgress, NoProgress};
use tectonic_bridge_core::{CoreBridgeLauncher, MinimalDriver};
use tectonic_bundles::Bundle;
use tectonic_engine_xetex::{TexEngine, TexOutcome};
use tracing::{debug, info};

use crate::bundle::{BundleSource, bundle_digest, open_bundle};
use crate::io::{TectonicIo, new_capture};
use crate::status::ProgressStatus;

use super::take_dumped_format;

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
pub(crate) enum GatePhase {
    Idle,
    Running,
    Done,
    Failed,
}

pub(crate) struct PrewarmGate {
    pub(crate) phase: Mutex<GatePhase>,
    pub(crate) cv: Condvar,
}

static PREWARM_GATE: OnceLock<Arc<PrewarmGate>> = OnceLock::new();

pub(crate) fn prewarm_gate() -> &'static Arc<PrewarmGate> {
    PREWARM_GATE.get_or_init(|| Arc::new(PrewarmGate {
        phase: Mutex::new(GatePhase::Idle),
        cv: Condvar::new(),
    }))
}

/// 编译入口等预热收尾：预热正在生成同一份 format 时先等它结束，再判定缓存命中
/// （否则首编会把"预热正在生成"看成"没有缓存"，白跑一趟 initex）。
///
/// 没有预热发生过（`OnceLock` 未初始化）⇒ 立即返回，零开销。
pub(crate) fn wait_for_prewarm() {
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
