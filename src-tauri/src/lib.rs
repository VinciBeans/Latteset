// Latteset 应用壳（ADR-0006：仅接线，业务逻辑在 latteset-core）。

mod commands;
mod events;
mod runner;
mod startup;
use startup::{
    apply_saved_theme, dispatch_prewarm, init_tracing, manage_app_state, spawn_project_watcher,
    start_compile_scheduler,
};

use events::{
    CompileErrorsEvent, CompileNoticeEvent, CompilePreviewEvent, CompileProgressEvent,
    CompileStatusEvent, ErrorsUpdatedEvent, FilesChangedEvent, PdfUpdatedEvent,
    SettingsChangedEvent, TauriProgress,
};
use latteset_core::settings::Settings;
use latteset_infra::{fs::TokioFs, storage::SettingsStorage};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // T18 启动分段测量的起点：进程进入 run() 的第一行（后续分段见 setup / RunEvent::Ready）。
    let startup_t0 = std::time::Instant::now();
    let builder = build_specta_builder();

    // 生成 TS 绑定（调试构建每次启动时刷新 src/bindings.ts）
    export_ts_bindings(&builder);

    // MCP Bridge 插件（仅调试构建）：供 tauri server MCP（driver_session / webview_* / ipc_* / read_logs）
    // 连接到本应用。仅 debug build 注册，不进入生产（插件自身也是 debug-only）。
    let app_builder = build_app_builder();

    app_builder
        .plugin(tauri_plugin_log::Builder::new().skip_logger().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            // T18 启动分段：setup 段起点（setup 内所有装配工作）。
            let setup_t0 = std::time::Instant::now();
            run_setup(app, &builder, startup_t0, setup_t0);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |_app_handle, event| {
            // webview 就绪：进程启动后的关键可见节点（之后才是前端首帧可编辑/首编）。
            if matches!(event, tauri::RunEvent::Ready) {
                tracing::info!(
                    startup_ms = startup_t0.elapsed().as_millis() as u64,
                    "startup 分段：webview Ready（进程→Ready）"
                );
            }
        });
}

/// setup 闭包内的全部装配（`run` 原子拆分：自原 setup 闭包逐字外提，
/// 调用顺序与日志顺序和原来一致；各分段细节见对应辅助函数）。
fn run_setup(
    app: &tauri::App,
    builder: &tauri_specta::Builder<tauri::Wry>,
    startup_t0: std::time::Instant,
    setup_t0: std::time::Instant,
) {
    builder.mount_events(app);

    // 日志：tracing（结构化）+ plugin-log 仅作通道（skip_logger）
    init_tracing();

    // ---- 基础设施装配（ADR-0010：具体实现在 latteset-infra，本层只注入 trait 位）----
    let fs: Arc<dyn latteset_core::project::FileSystem> = Arc::new(TokioFs);
    // SyncTeX：**默认自解析**（`.synctex.gz` 自己解），不依赖系统 `synctex` 二进制 ——
    // 那个二进制来自 TeX Live，而 ⑫ 的业务前提是"干净 Windows 机器零预装可用"。
    // `LATTESET_SYNCTEX=cli` 可切回系统二进制（A/B 复核用，见 infra::synctex::default_provider）。
    let sync: Arc<dyn latteset_core::synctex::SyncTexProvider> =
        latteset_infra::synctex::default_provider();

    // 全局设置目录（app_config_dir）
    let config_dir = app.path().app_config_dir().expect("无法解析应用配置目录");
    // 目录创建不在这里做：监视/写入都在基础设施层，谁用谁负责（ADR-0010）
    let global_settings_path = config_dir.join("settings.json");
    let storage = Arc::new(SettingsStorage::new(global_settings_path));

    // 编译进行中的流式反馈（阶段 2）：页进度 + 编译中的错误，直接走 tauri 事件
    let progress: Arc<dyn latteset_core::scheduler::CompileProgress> = Arc::new(TauriProgress {
        app: app.handle().clone(),
    });
    // 共享状态（设置要在 runner 之前建：薄壳每趟读它决定 bundle/cache）
    let project: Arc<RwLock<Option<latteset_core::project::ProjectState>>> =
        Arc::new(RwLock::new(None));
    let settings: Arc<RwLock<Settings>> = Arc::new(RwLock::new(tauri::async_runtime::block_on(
        storage.load_global(fs.as_ref()),
    )));
    // 标题栏定色赶在窗口画出来之前（动机见 apply_saved_theme）。
    apply_saved_theme(app, &settings);
    let overrides: Arc<RwLock<latteset_core::settings::ProjectOverrides>> =
        Arc::new(RwLock::new(Default::default()));

    // 装配点（阶段② D1）：只装一个内嵌 runner，每趟编译读一次设置（详见 start_compile_scheduler）。
    let (scheduler, resource_cache, resource_bundle) =
        start_compile_scheduler(app, &fs, &settings, progress);

    // 监视任务（事件出口与运行时句柄由本层注入，infra 不认识 Tauri）
    let watch_handle = spawn_project_watcher(
        app, config_dir, &project, &settings, &scheduler, &storage, &fs, &overrides,
    );
    tracing::info!(
        startup_ms = startup_t0.elapsed().as_millis() as u64,
        watch_ms = setup_t0.elapsed().as_millis() as u64,
        "startup 分段：watcher 已启动"
    );

    // ---- T18 首启 format 预热（产品决定 2026-11-20：`.fmt` 不随包，首启后台生成；策略详见 dispatch_prewarm）----
    tracing::info!(
        startup_ms = startup_t0.elapsed().as_millis() as u64,
        setup_ms = setup_t0.elapsed().as_millis() as u64,
        "startup 分段：setup 完成"
    );
    // 预热输入必须在 `app.manage` 之前算好（settings 的 Arc 随后被移交给 AppState）；
    // 与缓存 GC 共用同一份资源解析结果（T22 B3）。
    let prewarm_inputs: Option<(latteset_tectonic::BundleSource, PathBuf)> = resource_cache
        .clone()
        .map(|cache| (resource_bundle.clone(), cache));

    manage_app_state(
        app,
        fs,
        scheduler,
        sync,
        project,
        settings,
        overrides,
        storage,
        watch_handle,
    );

    dispatch_prewarm(prewarm_inputs);
    tracing::info!(
        startup_ms = startup_t0.elapsed().as_millis() as u64,
        "startup 分段：setup 末尾（后台预热已派发）"
    );
}

/// 生成 TS 绑定（调试构建每次启动时刷新 src/bindings.ts）。
fn export_ts_bindings(builder: &tauri_specta::Builder<tauri::Wry>) {
    #[cfg(debug_assertions)]
    {
        use specta_typescript::Typescript;
        builder
            .export(Typescript::default(), "../src/bindings.ts")
            .expect("导出 TypeScript 绑定失败");
    }
    #[cfg(not(debug_assertions))]
    let _ = builder;
}

/// MCP Bridge 插件（仅调试构建）：供 tauri server MCP 连接到本应用；
/// 仅 debug build 注册，不进入生产（插件自身也是 debug-only）。
fn build_app_builder() -> tauri::Builder<tauri::Wry> {
    #[cfg(debug_assertions)]
    let app_builder = tauri::Builder::default().plugin(tauri_plugin_mcp_bridge::init());
    #[cfg(not(debug_assertions))]
    let app_builder = tauri::Builder::default();
    app_builder
}

/// specta builder：命令 + 事件（modules.md §4 契约的单一事实来源）。
fn build_specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(tauri_specta::collect_commands![
            commands::project::open_project,
            commands::project::get_project,
            commands::files::list_dir,
            commands::files::read_file,
            commands::files::save_all,
            commands::files::create_dir,
            commands::files::delete_path,
            commands::files::rename_path,
            commands::new_file_skeleton,
            commands::get_outline,
            commands::compile_now,
            commands::abort_compile,
            commands::synctex::synctex_forward,
            commands::synctex::synctex_inverse,
            commands::settings::get_settings,
            commands::settings::update_settings,
            commands::theme::set_window_theme,
            commands::math::compile_math,
            commands::licenses::open_licenses,
        ])
        .events(tauri_specta::collect_events![
            CompileStatusEvent,
            CompileProgressEvent,
            CompileErrorsEvent,
            // 编译中的部分 PDF（roadmap ㉞）：与 pdf-updated 分开，中间态不顶权威终态
            CompilePreviewEvent,
            // 能力边界提示（ADR-0015 决策 4）：biber 是外部程序（内嵌引擎不运行外部工具 ⇒ 不会调用
            // biber、引用可能未解析、不生成 `.bbl`；backend=bibtex 走内建 BibtexEngine 不受影响），
            // makeindex/glossaries 不会被自动运行 —— 检出即显式说明，不静默降级
            CompileNoticeEvent,
            ErrorsUpdatedEvent,
            PdfUpdatedEvent,
            FilesChangedEvent,
            SettingsChangedEvent,
        ])
}

#[cfg(test)]
mod tests {
    /// 手动运行导出前端绑定：`cargo test -p latteset -- --ignored export_bindings`
    #[test]
    #[ignore]
    fn export_bindings() {
        use specta_typescript::Typescript;
        super::build_specta_builder()
            .export(Typescript::default(), "../src/bindings.ts")
            .expect("导出 TypeScript 绑定失败");
    }
}
