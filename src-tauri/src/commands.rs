//! 命令面实现（modules.md §8）：DTO 进出、无业务逻辑。
//!
//! 安全底线（设计决策 D8）：路径类参数一律校验在项目根内
//! （自建命令没有 Tauri 权限模型兜底，必须自守）。

use latteset_infra::storage::SettingsStorage;
use serde::Serialize;
use specta::Type;
use std::path::{Path, PathBuf};
use tauri::State;
use latteset_core::compose::compile_request_manual;
use latteset_core::newfile::{DocKind, DocLanguage};
use latteset_core::project::{
    is_tex_file, resolve_in_project, resolve_project_root, PathError,
    ProjectState, RootResolution,
};
use latteset_core::settings::{ProjectOverrides, Settings};
use latteset_core::types::{FileContent, OutlineNode, ProjectInfo};
use latteset_core::project::FileSystem;
use latteset_core::scheduler::SchedulerHandle;
use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;
use tokio::sync::RwLock;
use tracing::{debug, info};

pub(crate) mod settings;
pub(crate) mod theme;
pub(crate) mod synctex;
pub(crate) mod licenses;
pub(crate) mod files;
pub(crate) mod math;
pub use theme::apply_window_theme;

/// 命令错误契约：{ code, message }（modules.md §4 错误模型）。
#[derive(Debug, Error, Serialize, Type)]
#[serde(tag = "code", content = "message")]
pub enum CmdError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Internal(String),
}

impl From<std::io::Error> for CmdError {
    fn from(e: std::io::Error) -> Self {
        CmdError::Internal(e.to_string())
    }
}

/// 应用状态（Tauri managed state，§1 全局状态清单）。
pub struct AppState {
    pub fs: Arc<dyn FileSystem>,
    pub scheduler: SchedulerHandle,
    pub sync: Arc<dyn latteset_core::synctex::SyncTexProvider>,
    pub project: Arc<RwLock<Option<ProjectState>>>,
    pub settings: Arc<RwLock<Settings>>,
    pub overrides: Arc<RwLock<ProjectOverrides>>,
    pub storage: Arc<SettingsStorage>,
    pub watch: latteset_infra::watch::WatchHandle,
    pub app: tauri::AppHandle,
    /// 大纲增量缓存（roadmap ⑦a）：按内容指纹复用未变化文件的扫描结果 + 记住打开缓冲。
    /// 单写者（命令面）；项目根变化时 core 内部自动作废，无需外部清理。
    pub outline: tokio::sync::Mutex<latteset_core::outline::OutlineCache>,
}

/// 路径策略（D8）在 core `project::paths`：命令面只负责把失败原因翻译成对外错误契约。
fn path_error(e: PathError, path: &Path, what: &str) -> CmdError {
    match e {
        PathError::NotFound => CmdError::NotFound(format!("{what}不存在：{}", path.display())),
        PathError::RootUnavailable => {
            CmdError::Internal(format!("项目根不可访问：{}", path.display()))
        }
        PathError::Outside => CmdError::Invalid(format!("{what}在项目外：{}", path.display())),
        PathError::NotADirectory => CmdError::Invalid(format!("不是目录：{}", path.display())),
    }
}

/// 路径校验（D8）：canonicalize 后必须落在项目根内（IO 走 FileSystem trait，不碰 OS API）。
async fn validate_in_project(state: &AppState, path: &Path) -> Result<PathBuf, CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    resolve_in_project(state.fs.as_ref(), &project.root, path)
        .await
        .map_err(|e| path_error(e, path, "路径"))
}

/// 根文件探测（modules.md §3.4）：收集 .tex → 读内容 → 候选收敛。
///
/// 抽成独立函数供两处复用：`open_project`（无覆盖时）与 `update_settings`
/// （清除 root_file 覆盖时回到"自动探测"语义——必须与重新打开项目的结果一致）。
async fn detect_root(
    state: &AppState,
    root: &Path,
) -> Result<RootResolution, CmdError> {
    // IO 编排在 core（`project::detect_root`），命令面只做错误翻译——watch 的热更新路径共用同一份实现
    latteset_core::project::detect_root(state.fs.as_ref(), root)
        .await
        .map_err(|e| CmdError::Internal(format!("扫描项目失败：{e}")))
}

/// 当前项目信息（`get_project` 与 `open_project` 共用）。
fn project_info(project: &ProjectState, root_candidates: Vec<PathBuf>) -> ProjectInfo {
    ProjectInfo {
        root: project.root.clone(),
        root_file: project.root_file.clone(),
        root_candidates,
    }
}

// ---------------------------------------------------------------- 项目

#[tauri::command]
#[specta::specta]
pub async fn open_project(folder: String, state: State<'_, AppState>) -> Result<ProjectInfo, CmdError> {
    let folder = PathBuf::from(&folder);
    // 校验目录存在且可读（canonicalize + is_dir 均经 FileSystem trait）
    let canonical = resolve_project_root(state.fs.as_ref(), &folder)
        .await
        .map_err(|e| path_error(e, &folder, "目录"))?;

    // 项目设置：覆盖 + 合并（modules.md §6）
    // global 必须读**纯全局**（磁盘 settings.json），不能读 state.settings——后者可能已是
    // 上一个项目合并后的 effective，否则打开第二个项目会继承第一个项目的覆盖值（root_file/mode）。
    // 此处与 update_settings 的 load_global 保持一致（见本文件 update_settings）。
    let overrides = state.storage.load_overrides(state.fs.as_ref(), &canonical).await;
    let global = state.storage.load_global(state.fs.as_ref()).await;
    let settings = SettingsStorage::effective(&global, &overrides);
    *state.overrides.write().await = overrides;
    *state.settings.write().await = settings.clone();

    // 根文件：手动覆盖优先；否则探测（modules.md §3.4）
    let (root_file, root_candidates) = match settings.root_file.clone() {
        Some(override_path) => {
            // 路径安全（D8）：root_file 覆盖解析后必须落在项目根内且为 .tex。
            // 仅 `starts_with` 对含 `..` 的路径不够（词法匹配），须 canonicalize 解析后再判。
            let joined = canonical.join(&override_path);
            let resolved = resolve_in_project(state.fs.as_ref(), &canonical, &joined)
                .await
                .map_err(|e| path_error(e, &override_path, "root_file 指向的文件"))?;
            if !is_tex_file(&resolved) {
                return Err(CmdError::Invalid(format!(
                    "root_file 不是 .tex 文件：{}",
                    override_path.display()
                )));
            }
            // 用户已显式指定 → 不再探测，候选为空
            (Some(resolved), Vec::new())
        }
        None => {
            let resolution = detect_root(&state, &canonical).await?;
            // 路径来自 FileSystem::read_dir / canonicalize——基础设施层已剥离 verbatim 前缀
            (resolution.unique(), resolution.candidates())
        }
    };

    // canonicalize 已在基础设施层剥掉 Windows verbatim 前缀（infra::fs）
    let root = canonical.clone();
    let project = ProjectState {
        root: root.clone(),
        root_file,
    };
    *state.project.write().await = Some(project.clone());
    state.watch.set_project_root(Some(root.clone()));
    info!(
        "打开项目：{}（根文件 {:?}，候选 {} 个）",
        root.display(),
        project.root_file.as_ref().map(|p| p.display().to_string()),
        root_candidates.len()
    );

    Ok(project_info(&project, root_candidates))
}

/// 当前项目信息（只读）：前端在 root_file 变化后重新同步用（roadmap P0-②-1）。
/// `root_candidates` 不在内存里保存，重新探测以获得与 `open_project` 一致的语义。
#[tauri::command]
#[specta::specta]
pub async fn get_project(state: State<'_, AppState>) -> Result<ProjectInfo, CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    // 已手动指定根文件 → 候选为空（与 open_project 一致）；否则重探测
    let root_candidates = if project.root_file.is_some() {
        Vec::new()
    } else {
        detect_root(&state, &project.root).await?.candidates()
    };
    Ok(project_info(&project, root_candidates))
}

// ---------------------------------------------------------------- 大纲

/// 文档大纲（源结构树）：解析在 core `outline` 模块（2026-09-03 从前端下沉）。
///
/// 输入（roadmap ⑦a 起为增量语义）：
/// - `buffers`：**本次新增/变更过**的打开缓冲（未列出的沿用上次上报的内容）——前端只发改动过的，
///   避免每次编译成功都把全部打开文件的全文推一遍（实测 462KB 一档 ≈10ms/文件的往返成本）；
/// - `open_paths`：当前打开的标签（后端据此淘汰已关闭文件的缓冲；不在此列的缓冲回到读盘）；
/// - `files`：无根文件时的兜底文件列表；项目根/根文件取当前项目状态。
///
/// 未变化的文件由 core 的 `OutlineCache` 按内容指纹复用扫描结果——**每次仍重新取内容**
/// （缓冲优先，否则读盘），所以外部改动不会被缓存钉住。
#[tauri::command]
#[specta::specta]
pub async fn get_outline(
    buffers: Vec<FileContent>,
    files: Option<Vec<String>>,
    open_paths: Vec<String>,
    state: State<'_, AppState>,
) -> Result<Vec<OutlineNode>, CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    let mut map = HashMap::with_capacity(buffers.len());
    for fc in &buffers {
        map.insert(latteset_core::outline::normalize_path(&fc.path), fc.content.clone());
    }
    let fallback = files.map(|v| v.into_iter().map(PathBuf::from).collect::<Vec<_>>());
    let mut cache = state.outline.lock().await;
    Ok(latteset_core::outline::load_cached(
        &latteset_core::outline::OutlineInput {
            root: &project.root,
            root_file: project.root_file.as_deref(),
            changed_buffers: &map,
            open_paths: Some(&open_paths),
            fallback_files: fallback.as_deref(),
        },
        &mut cache,
        state.fs.as_ref(),
    )
    .await)
}

// ---------------------------------------------------------------- 新建文件

/// 新建 `.tex` 的**最小骨架**（roadmap ㊺ §6.13.1-A）：新手向导选完"语言 × 类型 × 标题"之后，
/// 前端把这段内容交给 `save_all` 落盘。
///
/// 为什么由后端给内容而不是前端拼：这张"语言 × 类型"表在 `core::newfile`（与将来 headless 的
/// 入口共用同一份），前端只传选择值 —— 否则两边各拼一份，早晚会飘。
/// 无副作用、不需要项目上下文，所以它不进 `AppState`。
#[tauri::command]
#[specta::specta]
pub fn new_file_skeleton(lang: DocLanguage, kind: DocKind, title: Option<String>) -> String {
    latteset_core::newfile::document_skeleton(lang, kind, title.as_deref().unwrap_or_default())
}

// ---------------------------------------------------------------- 编译

/// 装配一个编译 runner（**唯一形态 = 内嵌 Tectonic**，ADR-0015 决策 2）。
///
/// 主编译（`lib.rs` setup）与公式预览（[`compile_math`]）共用这一处，避免两处装配口径漂移。
/// 为什么参数是组件而不是 `&AppState`：`lib.rs` 装配主编译 runner 时 `AppState` 还没构造
/// （调度器必须先拿到 runner）。"每趟读设置重建 `TectonicLibRunner`"与 bundle/cache 的优先级
/// 都在 [`crate::runner`] 里，这里只做转发。
pub fn build_compile_runner(
    fs: Arc<dyn FileSystem>,
    progress: Arc<dyn latteset_core::scheduler::CompileProgress>,
    settings: Arc<RwLock<Settings>>,
    app_cache_dir: Option<PathBuf>,
    shipped_bundle: Option<PathBuf>,
) -> Arc<dyn latteset_core::scheduler::CompileRunner> {
    Arc::new(crate::runner::EmbeddedRunner::new(
        fs,
        progress,
        settings,
        app_cache_dir,
        shipped_bundle,
    ))
}

/// 随安装包分发的**内置精简宏包集**路径（ADR-0016 候选 A）。
///
/// `Some(path)` 的两种情形都按"必须用内置集"处理（缺失即显式报错、**不静默改用网络**）：
/// - 安装形态：`<资源目录>/tectonic-bundle.zip` 存在；
/// - release 构建：即使不存在也返回该**应有路径** ⇒ 编译时给"修复安装 / 显式切在线"的文案。
///
/// 开发构建（`tauri dev`）没有资源目录时，回退仓库内的产物/目录（`src-tauri/resources/tectonic-bundle.zip`
/// 或 `test_file/tectonic-bundle`），方便离线验证；都没有 ⇒ `None`（在线兜底，开发逃生口）。
pub fn shipped_bundle_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    use tauri::Manager;
    let expected = app
        .path()
        .resource_dir()
        .ok()
        .map(|r| r.join("tectonic-bundle.zip"));
    if let Some(p) = expected.as_ref().filter(|p| p.exists()) {
        return Some(p.clone());
    }
    #[cfg(debug_assertions)]
    {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let zip = repo.join("resources").join("tectonic-bundle.zip");
        if zip.exists() {
            return Some(zip);
        }
        let dir = repo.join("..").join("test_file").join("tectonic-bundle");
        if dir.exists() {
            return Some(dir);
        }
        let _ = expected;
        return None;
    }
    #[cfg(not(debug_assertions))]
    {
        expected
    }
}

#[tauri::command]
#[specta::specta]
pub async fn compile_now(state: State<'_, AppState>) -> Result<(), CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    let settings = state.settings.read().await.clone();
    let ctx = latteset_core::compose::ComposeContext {
        project: &project,
        settings: &settings,
    };
    match compile_request_manual(ctx) {
        Some(req) => {
            debug!("手动编译: root={}", req.root_file.display());
            state.scheduler.compile(req);
            Ok(())
        }
        None => Err(CmdError::Invalid("未确定根文件，无法编译".into())),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn abort_compile(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.scheduler.abort();
    Ok(())
}

#[cfg(test)]
mod tests;
