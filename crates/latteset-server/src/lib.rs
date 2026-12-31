//! Latteset 无 GUI 交互层（roadmap ⑥）：**headless 服务 + CLI + MCP**。
//!
//! 目标：让 harness / Agent 不经 GUI 直接驱动「读 → 改 → 编译验证 → 修」闭环（用法见 [cli.md]）。
//!
//! 设计要点（命令面与 [cli-mcp-plan.md] §1/§2 一致；落地时的三处偏差见该文 §4，旧编号对照见 §6）：
//!
//! 1. **一次性命令语义**：本进程不 spawn watcher、不跑 scheduler actor——`compile` 直接实例化
//!    [`TectonicLibRunner`]（内嵌 Tectonic 是**唯一引擎形态**，ADR-0015 决策 2）跑一趟并**同步返回结果**。
//!    AI 要的是"跑一次、拿结果"，不需要合并队列/防抖；代价是**没有超时重试/手动终止**——
//!    超时与取消走**协作式取消**（置标志后引擎在下一个 I/O 回调处中止；内嵌形态没有子进程可树杀），
//!    AI 场景可接受。
//! 2. **状态是"会话内"的**：`status`/`errors` 返回**本进程最近一次**编译结果（MCP server 常驻时
//!    就是本次会话）。*偏差*：原计划 P0-1 想让 GUI 侧也写一份快照，但 GUI 有事件流、且 CLI 是
//!    独立进程读不到那份内存——所以快照只放在这里，GUI 与 core 均零改动。
//! 3. **耗时在调用处测**：`elapsed_ms` 由本层用 `Instant` 计时。*偏差*：不给 `CompileOutcome` 加字段
//!    （那会牵动 core 全部构造点与测试），收益相同。
//! 4. **路径/SyncTeX 策略共用 core**：`pdf_path_for_root` / `resolve_inverse`（含 ㉒ 的生成产物回落）
//!    都在 `latteset_core::synctex`，GUI 命令面与这里调同一份，避免行为漂移（原计划 P0-3）。
//! 5. **临时文件目录约定**：与 GUI 相同——中间文件 `tmp/`、PDF 副本在项目根、`.synctex.gz` 在 `tmp/`。
//!    **同一项目不要同时用 GUI 和 CLI 编译**（两路编译器会抢 `tmp/`；见 docs/cli.md「已知限制」）。
//!
//! [cli-mcp-plan.md]: ../../docs/archive/cli-mcp-plan.md
//! [cli.md]: ../../docs/cli.md

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use latteset_core::outline::{load_cached, normalize_path, OutlineInput};
use latteset_core::project::{
    detect_root, is_tree_excluded, resolve_creatable_in_project, resolve_in_project, resolve_project_root,
    FileSystem, ProjectState,
};
use latteset_core::scheduler::CompileRunner;
use latteset_core::settings::{Settings, TectonicSettings};
use latteset_core::synctex::{pdf_path_for_root, resolve_inverse, synctex_data_path, SourcePosition,
    SyncTexPosition, SyncTexProvider};
use latteset_core::types::{
    CompileKind, CompileOutcome, CompileRequest, ErrorEntry, OutlineNode,
};
use latteset_infra::fs::TokioFs;
use latteset_infra::storage::SettingsStorage;
use latteset_tectonic::TectonicLibRunner;

pub mod mcp;

mod session_compile;
mod session_files;
mod session_project;
mod session_synctex;

/// 服务错误：`{code, message}`，与 GUI 命令面的 `CmdError` 同形（Agent 只需处理一套错误形状）。
#[derive(Debug, Clone, thiserror::Error, Serialize)]
#[serde(tag = "code", content = "message")]
pub enum ServerError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Internal(String),
}

impl ServerError {
    pub fn exit_code(&self) -> i32 {
        match self {
            // 用法/环境类问题（路径不存在、未打开项目…）与内部错误都算失败；agent 看 JSON 里的 code
            ServerError::NotFound(_) | ServerError::Invalid(_) => 2,
            ServerError::Internal(_) => 3,
        }
    }
}

/// 公式预览（roadmap ㊸ 切片 2 的 headless 入口；GUI 的悬停浮层在切片 3 接同一套 core/infra）。
#[derive(Debug, Clone, Serialize)]
pub struct MathPreview {
    pub ok: bool,
    /// 本次调用的墙钟。**首次**（冷）与**同一公式二次**（走 runner 的 A 闸门）差别很大。
    pub elapsed_ms: u64,
    /// 缓存键 = `<项目>/tmp/snippet/<键>/` 的目录名（`core::snippet::snippet_key`）。
    pub key: String,
    /// 片段产物（`<项目>/tmp/snippet/<键>/main.pdf`）。
    pub pdf_path: Option<String>,
    /// `auto` = 悬停即编译；`button` = 首次片段编译 > 3 s（多为冷启动/首次 bundle 缓存），该项目退回按钮式。
    pub mode: String,
    /// 失败原因（**不留白**：公式排不出来时给一句话）。
    pub message: Option<String>,
}

/// 编译报告（`compile` 的返回体，也是 `status`/`errors` 的数据源）。
#[derive(Debug, Clone, Serialize)]
pub struct CompileReport {
    /// `success` / `failed` / `timeout` / `aborted` / `io_error`
    pub status: String,
    /// 失败细类（内容错误/超时/已终止）；成功为 null。
    pub failure: Option<String>,
    /// 结构化错误（内容错误时来自 `.log` 解析 + 诊断）。
    pub errors: Vec<ErrorEntry>,
    /// PDF 产物路径（成功时）。
    pub pdf_path: Option<String>,
    /// 墙钟耗时（毫秒）——AI 可据此判断项目规模/是否超时。
    pub elapsed_ms: u64,
    /// 引擎名：**恒为** `tectonic`（[`latteset_core::types::ENGINE_ID`]；ADR-0015 之后引擎不再可选，
    /// 字段保留是为了既有 JSON 契约不破）。
    pub engine: String,
    pub root_file: String,
    /// 本次实际强度：`full`（重跑循环跑到中间产物稳定）或 `quick`（草稿态：预算内没收敛，
    /// 或文档需要 biber/makeindex/glossaries 这类本引擎不跑的外部工具 ⇒ 引用/索引可能落后）。
    pub kind: String,
    /// 请求的是 `Quick`，但**实际**跑成了 Full ⇒ true。内嵌 runner 的 `Quick` 请求也走收敛判定：
    /// 在编辑触发档的预算内跑到稳定就按**实际结果**报 `Full`（前端据此不亮「引用待更新」）。
    /// 判据只有一条：`请求 Quick ∧ 上报 Full`（字段名沿用既有 JSON 契约，不改名）。
    pub upgraded_from_quick: bool,
}

/// 打开项目的结果。
#[derive(Debug, Clone, Serialize)]
pub struct ProjectReport {
    pub root: String,
    pub root_file: Option<String>,
    pub root_candidates: Vec<String>,
    pub settings: Settings,
}

/// 一个 headless 会话：进程内持有项目/设置/最近编译结果。
///
/// 单线程使用（CLI 每个进程只跑一条命令；MCP server 串行处理请求），故不需要锁——
/// 这也让"每条命令都是显式、可预测的"这一点保持简单。
pub struct Session {
    fs: Arc<dyn FileSystem>,
    sync: Arc<dyn SyncTexProvider>,
    storage: Arc<SettingsStorage>,
    project: Option<ProjectState>,
    settings: Settings,
    last: Option<CompileReport>,
    /// 传给 runner 的超时（秒）；来自生效设置。
    timeout_secs: u64,
    /// 大纲增量缓存（roadmap ⑦a）：MCP server 常驻时复用未变化文件的扫描结果；
    /// 项目根变化由 core 内部自动作废。CLI 每进程一条命令，等于不复用（无害）。
    outline_cache: latteset_core::outline::OutlineCache,
}

impl Session {
    /// 构造会话：`config_dir` 传**与 GUI 相同的**应用配置目录（Windows 下 `%APPDATA%\com.latteset.app`）。
    pub fn new(config_dir: PathBuf) -> Self {
        let fs: Arc<dyn FileSystem> = Arc::new(TokioFs);
        let storage = Arc::new(SettingsStorage::new(config_dir.join("settings.json")));
        Self {
            fs,
            // SyncTeX 默认**自解析**（与 GUI 侧同一个工厂，避免两条入口行为漂移）：
            // 不依赖系统 `synctex` 二进制（它来自 TeX Live）。`LATTESET_SYNCTEX=cli` 可切回。
            sync: latteset_infra::synctex::default_provider(),
            storage,
            project: None,
            settings: Settings::default(),
            last: None,
            timeout_secs: 120,
            outline_cache: latteset_core::outline::OutlineCache::new(),
        }
    }

    /// 用系统默认位置构造（Windows/macOS/Linux 对齐 Tauri 的 `app_config_dir`）。
    pub fn with_default_config() -> Self {
        Self::new(default_config_dir())
    }

    pub fn fs(&self) -> Arc<dyn FileSystem> {
        self.fs.clone()
    }

    fn project_or_err(&self) -> Result<&ProjectState, ServerError> {
        self.project
            .as_ref()
            .ok_or_else(|| ServerError::Invalid("尚未打开项目：先执行 project_open".into()))
    }

}

/// 组装编译 runner（headless 的**装配点**，与 `src-tauri/src/runner.rs` 的 GUI 薄壳同口径）。
///
/// 引擎唯一 = Tectonic **内嵌**（ADR-0015 决策 2）：这里只构造 [`TectonicLibRunner`]，
/// 不再有"子进程 / 库内嵌"二选一，也没有 feature 门槛。
///
/// **资源优先级（R4 / D4）= 显式设置 > 环境变量 > 宿主默认**（与 GUI、`docs/dev/modules.md` 一致）：
/// - **bundle**：`settings.tectonic.bundle` 非空 → `LATTESET_TECTONIC_BUNDLE` → 上游默认（网络兜底，
///   `network-bundle` 由 manifest 打开）；
/// - **缓存目录**：`settings.tectonic.cache_dir` 非空 → `LATTESET_TECTONIC_CACHE` →
///   配置目录同级的 `cache`（`<config 父目录>/cache`）。
///
/// 缓存目录不注入会把 ~24 MB 的 `.fmt` 扔进用户项目（方案 §5.2 / HL-11 硬约束），所以兜底必须是
/// **产品缓存目录**而不是项目目录。
fn build_runner(
    fs: Arc<dyn FileSystem>,
    progress: Arc<dyn latteset_core::scheduler::CompileProgress>,
    tectonic: &TectonicSettings,
) -> Arc<dyn CompileRunner> {
    let mut lib = TectonicLibRunner::new(fs, progress);
    let cache = latteset_tectonic::resolve_cache_dir(
        tectonic.cache_dir.clone(),
        latteset_tectonic::cache_dir_from_env(),
        host_cache_dir(),
    );
    if let Some(cache) = cache {
        lib = lib.with_cache_dir(cache);
    }
    let bundle = latteset_tectonic::explicit_bundle(tectonic.bundle.as_deref())
        .unwrap_or_else(latteset_tectonic::bundle_from_env);
    Arc::new(lib.with_bundle(bundle))
}

/// 宿主默认缓存目录：配置目录（`<…>/com.latteset.app`）的同级 `cache`。
///
/// 与 GUI 的 `app_cache_dir()` 是两条路径（headless 不引 tauri），但**语义相同**：产品缓存目录，
/// 不落项目目录。取不到父目录时返回 `None`（runner 会显式报"未注入 format 缓存目录"）。
fn host_cache_dir() -> Option<PathBuf> {
    default_config_dir().parent().map(|p| p.join("cache"))
}

/// 引擎名 = core 的 [`latteset_core::types::ENGINE_ID`]（**唯一副本**；ADR-0015 之后只有一个引擎）。
fn engine_name() -> &'static str {
    latteset_core::types::ENGINE_ID
}

/// 编译强度字面量 = core 的 [`CompileKind::as_str`]（同上：别两处各写一遍）。
fn kind_name(k: CompileKind) -> String {
    k.as_str().to_string()
}

fn path_err(e: latteset_core::project::PathError, path: &Path, what: &str) -> ServerError {
    use latteset_core::project::PathError;
    match e {
        PathError::NotFound => ServerError::NotFound(format!("{what}不存在：{}", path.display())),
        PathError::RootUnavailable => {
            ServerError::Internal(format!("项目根不可访问：{}", path.display()))
        }
        PathError::Outside => ServerError::Invalid(format!("{what}在项目外：{}", path.display())),
        PathError::NotADirectory => ServerError::Invalid(format!("不是目录：{}", path.display())),
    }
}

/// 与 GUI 相同的应用配置目录（Tauri `app_config_dir`）：
/// Windows `%APPDATA%\<identifier>`、macOS `~/Library/Application Support/<identifier>`、
/// Linux `$XDG_CONFIG_HOME/<identifier>`（无则 `~/.config/<identifier>`）。
///
/// 环境变量 `LATTESET_CONFIG_DIR` 可覆盖（测试/CI 用；GUI 侧无此变量，因此不影响一致性）。
pub fn default_config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("LATTESET_CONFIG_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    const ID: &str = "com.latteset.app";
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join(ID);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support").join(ID);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg).join(ID);
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(".config").join(ID);
        }
    }
    PathBuf::from(".").join(ID)
}

/// 只影响未指定 `--project` 的情况：把相对路径解析成绝对路径（避免 cwd 漂移）。
pub fn absolutize(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p)
    }
}

/// 供 CLI/MCP 共用的"未打开项目时自动打开"辅助。
pub async fn ensure_open(session: &mut Session, project: Option<&Path>) -> Result<ProjectReport, ServerError> {
    match project {
        Some(p) => session.open_project(&absolutize(p)).await,
        None => {
            let cwd = std::env::current_dir().map_err(|e| ServerError::Internal(format!("取当前目录失败：{e}")))?;
            session.open_project(&cwd).await
        }
    }
}

#[cfg(test)]
mod tests;
