//! 启动装配动作（模块拆分：自 lib.rs 逐字外移）。
//!
//! `run_setup`（lib.rs）编排的本组动作：初始化日志、装配编译回路（runner/调度器/资源解析）、
//! 应用已存主题、拉起项目 watcher、登记 AppState、缓存 GC 与首启预热。
//! 入口 `run` 与编排 `run_setup` 留在 lib.rs。
use crate::commands::{self, AppState};
use crate::events::{build_emitter, TauriSink};
use latteset_core::scheduler::{Scheduler, SchedulerHandle};
use latteset_core::settings::Settings;
use latteset_infra::storage::SettingsStorage;
use latteset_infra::watch::{spawn_watcher, WatchHandle, WatchState};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;
/// 装配点（阶段② D1：「薄壳 + 每趟读设置」）：只装一个内嵌 runner。
/// 它**每趟编译**读一次 `settings.tectonic` 的 bundle/cache 重建 `TectonicLibRunner`
/// ⇒ 资源设置改完即生效、不需要重启；形态唯一（内嵌 Tectonic，ADR-0015 决策 2），
/// 没有形态分支、没有子进程回退。
///
/// bundle 默认值（ADR-0016 候选 A）：**随安装包分发的内置精简集**优先（离线可用）；
/// 缺失/损坏时显式报错 + "修复安装 / 显式切在线"，**不静默改用网络**（决策 2）。
///
/// 返回调度器句柄与资源解析结果（缓存 GC 与首启预热共用后者，T22 B3）。
///
/// src-tauri `run` 原子拆分：自 setup 闭包逐字外提（资源解析 / runner / 缓存 GC / 调度器启动）。
pub(crate) fn start_compile_scheduler(
    app: &tauri::App,
    fs: &Arc<dyn latteset_core::project::FileSystem>,
    settings: &Arc<RwLock<Settings>>,
    progress: Arc<dyn latteset_core::scheduler::CompileProgress>,
) -> (
    SchedulerHandle,
    Option<PathBuf>,
    latteset_tectonic::BundleSource,
) {
    let shipped_bundle = commands::shipped_bundle_path(app.handle());
    warn_missing_shipped_bundle(&shipped_bundle);
    // ---- 资源解析（T22 B3：runner / 缓存 GC / 首启预热共用同一口径）----
    // cache：显式设置 > `LATTESET_TECTONIC_CACHE` > 宿主 app_cache_dir；
    // bundle：显式设置 > 环境变量 > 随包内置精简集 > 在线兜底。
    // 三处各写一遍曾导致 GUI 的 GC 用了 `app_cache_dir()` 而 runner/预热用设置值
    // ⇒ 用户自定义 cache_dir 时 GC 清不到（B3 缺陷）；统一到壳里的这一次解析。
    let (resource_cache, resource_bundle) =
        resolve_tectonic_resources(settings, &shipped_bundle, app.path().app_cache_dir().ok());
    let runner = commands::build_compile_runner(
        fs.clone(),
        progress,
        settings.clone(),
        app.path().app_cache_dir().ok(),
        shipped_bundle.clone(),
    );
    spawn_cache_gc(resource_cache.clone(), resource_bundle.clone());
    // 调度器（D1：actor，状态收容 task 内；emitter 接 tauri 事件）
    // setup 闭包不是 tokio 上下文：用 tauri 的 runtime（任何线程可用）
    let emitter = build_emitter(app.handle());
    let (scheduler, scheduler_task) = Scheduler::create(runner, emitter);
    tauri::async_runtime::spawn(scheduler_task.run());
    (scheduler, resource_cache, resource_bundle)
}

/// 资源解析（T22 B3）：cache = 显式设置 > `LATTESET_TECTONIC_CACHE` > 宿主 app_cache_dir；
/// bundle = 显式设置 > 环境变量 > 随包内置精简集 > 在线兜底。
fn resolve_tectonic_resources(
    settings: &Arc<RwLock<Settings>>,
    shipped_bundle: &Option<PathBuf>,
    app_cache_dir: Option<PathBuf>,
) -> (Option<PathBuf>, latteset_tectonic::BundleSource) {
    let (explicit_cache, explicit_bundle) = settings
        .try_read()
        .ok()
        .map(|s| (s.tectonic.cache_dir.clone(), s.tectonic.bundle.clone()))
        .unwrap_or((None, None));
    let cache = latteset_tectonic::resolve_cache_dir(
        explicit_cache,
        latteset_tectonic::cache_dir_from_env(),
        app_cache_dir,
    );
    let explicit = latteset_tectonic::explicit_bundle(explicit_bundle.as_deref());
    let env = std::env::var_os(latteset_tectonic::BUNDLE_ENV)
        .map(|_| latteset_tectonic::bundle_from_env());
    let bundle = latteset_tectonic::resolve_source(explicit, env, shipped_bundle.as_deref());
    (cache, bundle)
}

/// **标题栏定色赶在窗口画出来之前**：前端要等 WebView 起来 + 一次 IPC 往返才知道主题，
/// 只靠那条路，深色用户每次启动会先看到一条白标题栏（实测）。这里直接读磁盘设置，
/// `system` 交给系统跟（`set_theme(None)`）。
pub(crate) fn apply_saved_theme(app: &tauri::App, settings: &Arc<RwLock<Settings>>) {
    let theme = settings.try_read().map(|s| s.ui.theme).unwrap_or_default();
    if let Some(w) = app.get_webview_window("main") {
        commands::apply_window_theme(&w, theme);
    }
}

/// 内置精简宏包集缺失检查（ADR-0016 决策 2）：只显式报错、提示修复安装/显式切在线，
/// **不静默改用网络**。
fn warn_missing_shipped_bundle(shipped_bundle: &Option<PathBuf>) {
    if let Some(path) = shipped_bundle {
        if !path.exists() {
            tracing::error!(
                path = %path.display(),
                "内置精简宏包集缺失：安装包应带 tectonic-bundle.zip；不会自动切换到在线宏包集（ADR-0016 决策 2；需用户在设置里显式选择）"
            );
        }
    }
}

/// 监视任务装配：事件出口与运行时句柄由本层注入，infra 不认识 Tauri。
pub(crate) fn spawn_project_watcher(
    app: &tauri::App,
    config_dir: PathBuf,
    project: &Arc<RwLock<Option<latteset_core::project::ProjectState>>>,
    settings: &Arc<RwLock<Settings>>,
    scheduler: &SchedulerHandle,
    storage: &Arc<SettingsStorage>,
    fs: &Arc<dyn latteset_core::project::FileSystem>,
    overrides: &Arc<RwLock<latteset_core::settings::ProjectOverrides>>,
) -> WatchHandle {
    let watch_state = Arc::new(WatchState {
        project: project.clone(),
        settings: settings.clone(),
        scheduler: scheduler.clone(),
        storage: storage.clone(),
        // 外部改 settings.json 后要重解析 root_file（roadmap ㉑）→ 需要读盘能力
        fs: fs.clone(),
        overrides: overrides.clone(),
        sink: Arc::new(TauriSink {
            app: app.handle().clone(),
        }),
        rt: tauri::async_runtime::handle().inner().clone(),
    });
    spawn_watcher(config_dir, watch_state)
}

/// 共享状态注入 Tauri 管理位（AppState 的字段与原来逐字一致）。
pub(crate) fn manage_app_state(
    app: &tauri::App,
    fs: Arc<dyn latteset_core::project::FileSystem>,
    scheduler: SchedulerHandle,
    sync: Arc<dyn latteset_core::synctex::SyncTexProvider>,
    project: Arc<RwLock<Option<latteset_core::project::ProjectState>>>,
    settings: Arc<RwLock<Settings>>,
    overrides: Arc<RwLock<latteset_core::settings::ProjectOverrides>>,
    storage: Arc<SettingsStorage>,
    watch: WatchHandle,
) {
    app.manage(AppState {
        fs,
        scheduler,
        sync,
        project,
        settings,
        overrides,
        storage,
        watch,
        app: app.handle().clone(),
        outline: tokio::sync::Mutex::new(latteset_core::outline::OutlineCache::new()),
    });
}

/// 日志初始化：tracing 结构化日志（debug=DEBUG / release=INFO）；plugin-log 仅作通道（skip_logger）。
/// src-tauri `run` 原子拆分①：自 setup 闭包逐字外提（零依赖）。
pub(crate) fn init_tracing() {
    #[cfg(debug_assertions)]
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_target(false)
        .init();
    #[cfg(not(debug_assertions))]
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .init();
}

/// T16 / T22 B3 缓存 GC：启动时（此时还没有编译在跑）按"当前 digest + 最近 N"清掉旧
/// format/data/hash。**当前 digest 由同一 bundle 解析器给出**（随包/显式/在线各自的
/// digest；在线只读缓存、零网络）；解析不出 ⇒ `gc_cache` 整体不动（宁可不清理，也不猜）。
/// 上限可配：LATTESET_CACHE_KEEP（默认 3，见 latteset-tectonic::cache_keep_from_env）。
///
/// src-tauri `run` 原子拆分②：自 setup 闭包逐字外提（零 app 依赖；cache/bundle 由调用侧 clone 传入）。
fn spawn_cache_gc(
    resource_cache: Option<PathBuf>,
    resource_bundle: latteset_tectonic::BundleSource,
) {
    if let Some(cache) = resource_cache {
        let keep = latteset_tectonic::cache_keep_from_env();
        let bundle = resource_bundle;
        std::thread::spawn(move || {
            let current = latteset_tectonic::current_bundle_digest(&bundle, &cache);
            if current.is_none() {
                tracing::debug!("缓存 GC：解析不出当前 bundle digest ⇒ 本次不动缓存（保守）");
            }
            let report = latteset_tectonic::gc_cache(&cache, keep, current.as_deref());
            if report.deleted_formats + report.deleted_data + report.deleted_hashes > 0 {
                tracing::info!(
                    deleted_formats = report.deleted_formats,
                    deleted_data = report.deleted_data,
                    deleted_hashes = report.deleted_hashes,
                    freed_bytes = report.freed_bytes,
                    kept = ?report.kept_digests,
                    current_digest = ?current,
                    "缓存 GC 完成（保留当前 digest + 最近 N；LATTESET_CACHE_KEEP）"
                );
            }
        });
    } else {
        tracing::debug!("没有缓存目录 ⇒ 跳过缓存 GC");
    }
}

/// 首启 format 预热派发（T18）：对 prewarm_inputs 做 match——Some 则 spawn_blocking 后台预热、None 则跳过。
/// 失败静默、不影响启动与首编；与用户首编的互斥在 latteset-tectonic::runner 的预热闸门（wait_for_prewarm）里。
///
/// 目的：把 ~1s 的冷缓存首编等待藏到"用户打开项目/打字"期间。策略与 runner 的 bundle
/// 解析同源（设置 > 环境 > 内置精简集 > 在线兜底）；**只在本地 bundle 可开、或在线
/// bundle 的缓存已有 digest 时**才预热（启动期不联网）。
///
/// 日志分段：`进程 → setup 完成 → webview Ready`（setup/Ready 两处 info）；
/// `open_project / 首帧可编辑 / 首编完成` 属前端时间点，由 GUI 验收（T19）测，不在此伪造。
///
/// src-tauri `run` 原子拆分③：自 setup 闭包逐字外提（零 app 依赖；prewarm_inputs 由调用侧传入）。
pub(crate) fn dispatch_prewarm(prewarm_inputs: Option<(latteset_tectonic::BundleSource, PathBuf)>) {
    match prewarm_inputs {
        Some((bundle, cache)) => {
            let prewarm_started = std::time::Instant::now();
            tauri::async_runtime::spawn_blocking(move || {
                let outcome = latteset_tectonic::runner::prewarm_format(&bundle, &cache);
                let prewarm_ms = prewarm_started.elapsed().as_millis() as u64;
                match outcome {
                    latteset_tectonic::runner::PrewarmOutcome::Generated => {
                        tracing::info!(prewarm_ms, "startup 分段：首启 format 预热完成")
                    }
                    latteset_tectonic::runner::PrewarmOutcome::AlreadyCached => {
                        tracing::debug!(prewarm_ms, "startup 分段：format 预热命中已有缓存")
                    }
                    latteset_tectonic::runner::PrewarmOutcome::SkippedNoBundle => {
                        tracing::debug!(
                            prewarm_ms,
                            "startup 分段：没有可用的本地/已缓存 bundle，跳过预热（不联网）"
                        )
                    }
                    latteset_tectonic::runner::PrewarmOutcome::Failed(msg) => {
                        tracing::warn!(
                            prewarm_ms,
                            %msg,
                            "startup 分段：format 预热失败（静默：首编会自行生成）"
                        )
                    }
                }
            });
        }
        None => tracing::debug!("startup 分段：没有缓存目录，跳过 format 预热"),
    }
}
