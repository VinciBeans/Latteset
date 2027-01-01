//! SyncTeX 命令（模块拆分：自 commands.rs 逐字外移）。
//!
//! 源码 ⇄ PDF 双向跳转：`synctex_forward`（源码位置 → PDF 页/坐标）与
//! `synctex_inverse`（PDF 点击 → 源码位置）。命令面只做 DTO 进出与「同步不可用」
//! 时的文件状态补注（[`sync_unavailable_note`]）；解析策略在 `latteset_core::synctex`
//! （与 headless CLI/MCP 共用一份，避免 GUI 与 CLI 行为漂移）。

use super::{AppState, CmdError};
use latteset_core::project::ProjectState;
use latteset_core::synctex::SourcePosition;
use latteset_core::types::{InverseResultDto, SourcePositionDto, SyncTexTarget};
use std::path::{Path, PathBuf};
use tauri::State;

#[tauri::command]
#[specta::specta]
pub async fn synctex_forward(
    file: String,
    line: u32,
    column: u32,
    state: State<'_, AppState>,
) -> Result<SyncTexTarget, CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    let src = SourcePosition {
        file: PathBuf::from(&file),
        line,
        column: column as i32,
    };
    state
        .sync
        .forward(
            &src,
            &latteset_core::synctex::pdf_path_for_root(&project.root, project.root_file.as_deref()),
        )
        .await
        .map(|p| SyncTexTarget {
            page: p.page,
            x: p.x,
            y: p.y,
        })
        .map_err(|e| CmdError::Internal(e.to_string()))
}

/// PDF 点击 → 源码（roadmap ⑤/㉒）：**只回落到项目内真实源码**。
///
/// 策略本身（就近探测 + 生成产物分类 + 提示文案）在 core [`latteset_core::synctex::resolve_inverse`]，
/// 与 headless CLI/MCP 共用一份（roadmap ⑥-P0-3：避免 GUI 与 CLI 行为漂移）；
/// 这里只做 DTO 映射，并在"完全拿不到映射"时结合文件系统状态补一句更准确的话。
#[tauri::command]
#[specta::specta]
pub async fn synctex_inverse(
    page: u32,
    x: f32,
    y: f32,
    state: State<'_, AppState>,
) -> Result<InverseResultDto, CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    let pdf = latteset_core::synctex::pdf_path_for_root(&project.root, project.root_file.as_deref());
    let resolved =
        latteset_core::synctex::resolve_inverse(state.sync.as_ref(), &project.root, &pdf, page, x, y)
            .await;

    Ok(match resolved.source {
        Some(pos) => InverseResultDto {
            source: Some(SourcePositionDto {
                file: pos.file.to_string_lossy().into_owned(),
                line: pos.line,
                column: pos.column,
            }),
            note: resolved.note,
        },
        None => InverseResultDto {
            source: None,
            // 全落空且是"同步不可用"类失败：用文件系统状态说清是没编译过还是别的原因（不猜）
            note: Some(match resolved.note {
                Some(note) if note.starts_with("同步失败：") => {
                    sync_unavailable_note(&state, &project, &pdf, &note).await
                }
                other => other.unwrap_or_else(|| "此处没有对应的源码位置".to_string()),
            }),
        },
    })
}

/// 同步不可用时的提示：结合文件系统状态说清"是没编译过还是别的原因"（不猜）。
async fn sync_unavailable_note(
    state: &AppState,
    project: &ProjectState,
    pdf: &Path,
    err: &str,
) -> String {
    let synctex =
        latteset_core::synctex::synctex_data_path(&project.root, project.root_file.as_deref());
    if !state.fs.exists(pdf).await.unwrap_or(false) {
        return "同步失败：还没有编译产物，先点「编译」".to_string();
    }
    if !state.fs.exists(&synctex).await.unwrap_or(false) {
        return "同步失败：没有找到 .synctex.gz（编译时未生成同步数据），重新编译一次即可".to_string();
    }
    err.to_string()
}
