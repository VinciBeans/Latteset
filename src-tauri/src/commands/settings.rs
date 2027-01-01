//! 设置命令（模块拆分：自 commands.rs 逐字外移）。
//!
//! [`get_settings`] / [`update_settings`]：读取与局部更新设置。共享助手
//! （[`super::detect_root`]、[`super::path_error`]、[`super::AppState`]、[`super::CmdError`]）
//! 留在 commands 根模块，本模块经 `super::` 取用。

use super::{detect_root, path_error, AppState, CmdError};
use crate::events::SettingsChangedEvent;
use latteset_core::project::{is_tex_file, resolve_in_project};
use latteset_core::settings::{apply_patch, validate_overrides, Settings, SettingsPatch};
use latteset_infra::storage::SettingsStorage;
use std::path::PathBuf;
use tauri::State;
use tauri_specta::Event;
use tracing::debug;

#[tauri::command]
#[specta::specta]
pub async fn get_settings(state: State<'_, AppState>) -> Result<Settings, CmdError> {
    Ok(state.settings.read().await.clone())
}

/// 局部更新（modules.md §6）：mode/debounce/timeout/tectonic → 全局文件；
/// root_file → 项目覆盖文件；随后重算有效设置并广播 settings-changed。
///
/// 补丁**整体透传**给 core 的 [`apply_patch`]：`dismiss_notice` 之类的列表操作没有 DTO 之外的
/// 特殊处理，命令面只负责"root_file 走项目覆盖、其余走全局设置"这一层分流，别在这里再实现一遍。
#[tauri::command]
#[specta::specta]
pub async fn update_settings(
    patch: SettingsPatch,
    state: State<'_, AppState>,
) -> Result<Settings, CmdError> {
    let project = state.project.read().await.clone();

    // 1. root_file 走项目覆盖
    if let Some(new_override) = &patch.root_file {
        let mut overrides = state.overrides.write().await.clone();
        overrides.root_file = new_override.clone();
        validate_overrides(&overrides)
            .map_err(|errs| CmdError::Invalid(errs.join("；")))?;

        // 解析为项目内绝对路径（D8）：失败即拒绝、**不落盘**——否则会存下一个下次打开
        // 必然失败的覆盖值，而用户当场看不到任何反馈（roadmap P0-②-1 顺手修）。
        // 清除覆盖（`null`）→ 回到「自动探测」，与重新打开项目同语义（复用 detect_root）。
        let resolved: Option<PathBuf> = match (new_override, &project) {
            (Some(rel), Some(project)) => {
                let joined = project.root.join(rel);
                let path = resolve_in_project(state.fs.as_ref(), &project.root, &joined)
                    .await
                    .map_err(|e| path_error(e, rel, "root_file 指向的文件"))?;
                if !is_tex_file(&path) {
                    return Err(CmdError::Invalid(format!(
                        "root_file 不是 .tex 文件：{}",
                        rel.display()
                    )));
                }
                Some(path)
            }
            // 无项目打开：只校验形式，覆盖值留待下次 open_project 解析
            (Some(_), None) => None,
            (None, Some(project)) => detect_root(&state, &project.root).await?.unique(),
            (None, None) => None,
        };

        if let Some(project) = &project {
            state.storage.save_overrides(&project.root, &overrides).await;
        }
        *state.overrides.write().await = overrides;

        // 同步**内存**项目状态：此前只更新覆盖与有效设置，`ProjectState.root_file` 保持旧值，
        // 症状是「在设置里指定了根文件 → 编译仍报『未确定根文件，无法编译』」，必须重开项目才生效
        // （roadmap P0-②-1 的阻断项：选择候选后必须当场可用）。
        if project.is_some() {
            let mut guard = state.project.write().await;
            if let Some(current) = guard.as_mut() {
                current.root_file = resolved.clone();
                debug!(
                    "root_file 已同步（内存）：{:?}",
                    current.root_file.as_ref().map(|p| p.display().to_string())
                );
            }
        }
    }

    // 2. 其余字段走全局设置
    //    注意：必须读**纯全局**（磁盘 settings.json），而不能用 state.settings（合并后的
    //    effective）——否则 effective 里的项目覆盖值会被当作“全局”参与 merge 的继承语义，
    //    清除（root_file=null）后生效值仍是旧的（清不掉），正是“覆盖无法清除”的根因。
    let mut global = state.storage.load_global(state.fs.as_ref()).await;
    let mut patch_global = patch.clone();
    patch_global.root_file = None; // root_file 已在上一步处理
    if patch_global != SettingsPatch::default() {
        apply_patch(&mut global, &patch_global)
            .map_err(|errs| CmdError::Invalid(errs.join("；")))?;
        state.storage.save_global(&global).await;
    }

    // 3. 重算有效设置
    let overrides = state.overrides.read().await.clone();
    let effective = SettingsStorage::effective(&global, &overrides);
    *state.settings.write().await = effective.clone();

    let _ = SettingsChangedEvent(effective.clone()).emit(&state.app);
    debug!("设置已更新：{:?}", effective.compile);
    Ok(effective)
}