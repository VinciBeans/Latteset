//! 项目命令（模块拆分：自 commands.rs 逐字外移）。
//!
//! 打开项目（`open_project`）与查询当前项目信息（`get_project`）。共享助手
//! `detect_root`（settings 域 `update_settings` 亦复用）与 `path_error` 留在 commands
//! 根模块，本模块经 `super::` 取用；`project_info` 为项目域专属助手，随命令同迁。
//! 根文件探测/路径校验口径在 core（与 headless CLI/MCP 共用），命令面只做 DTO 进出与错误翻译。

use super::{detect_root, path_error, AppState, CmdError};
use latteset_core::project::{is_tex_file, resolve_in_project, resolve_project_root, ProjectState};
use latteset_core::types::ProjectInfo;
use latteset_infra::storage::SettingsStorage;
use std::path::PathBuf;
use tauri::State;
use tracing::info;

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
