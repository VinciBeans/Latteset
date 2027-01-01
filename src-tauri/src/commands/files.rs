//! 文件操作命令（模块拆分：自 commands.rs 逐字外移）。
//!
//! 项目内文件/目录的浏览与读写：列目录（[`list_dir`]）、读（[`read_file`]）、
//! 保存（[`save_all`]）、新建目录（[`create_dir`]）、删除（[`delete_path`]）、
//! 改名（[`rename_path`]）。路径一律经 D8 校验落在项目根内（`validate_in_project` /
//! `resolve_in_project` / `resolve_creatable_in_project`），命令面只做 DTO 进出与错误翻译。

use super::{path_error, validate_in_project, AppState, CmdError};
use latteset_core::project::{resolve_creatable_in_project, resolve_in_project};
use latteset_core::types::{DirEntryInfo, FileContent};
use std::path::Path;
use tauri::State;
use tracing::{debug, info};

#[tauri::command]
#[specta::specta]
pub async fn list_dir(path: String, state: State<'_, AppState>) -> Result<Vec<DirEntryInfo>, CmdError> {
    let path = validate_in_project(&state, Path::new(&path)).await?;
    let root = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?
        .root;
    // 递归收集（排除 tmp/ 与隐藏项；树需要所有扩展名）
    let mut out = Vec::new();
    let mut stack = vec![path];
    while let Some(dir) = stack.pop() {
        for entry in state.fs.read_dir(&dir).await? {
            if latteset_core::project::is_tree_excluded(&entry.path, &root) {
                continue;
            }
            out.push(DirEntryInfo {
                name: entry
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: entry.path.clone(),
                is_dir: entry.is_dir,
            });
            if entry.is_dir {
                stack.push(entry.path);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- 文件

#[tauri::command]
#[specta::specta]
pub async fn read_file(path: String, state: State<'_, AppState>) -> Result<String, CmdError> {
    let path = validate_in_project(&state, Path::new(&path)).await?;
    match state.fs.read_to_string(&path).await {
        Ok(text) => Ok(text),
        // 非 UTF-8（中文旧文件常见 GBK/GB18030）：给出**能行动**的中文提示——
        // 此前是英文 IO 错误「stream did not contain valid UTF-8」，用户看不懂也不知道怎么办。
        // 之所以不"容错解码后照常打开"：编辑器保存时会把替换字符（U+FFFD）写回磁盘，
        // 等于**静默损坏**用户文件——宁可拒绝打开并说清怎么转码（roadmap ㉓）。
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            Err(CmdError::Invalid(format!(
                "{name} 不是 UTF-8 编码（中文旧文件常见 GBK/GB18030），为避免保存时损坏原文件，编辑器不打开它。\
                 处理办法：用记事本/VS Code 等另存为 UTF-8（或 GB18030 → UTF-8 转换）后再打开"
            )))
        }
        Err(e) => Err(CmdError::from(e)),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn save_all(files: Vec<FileContent>, state: State<'_, AppState>) -> Result<(), CmdError> {
    for f in &files {
        save_content(&state, Path::new(&f.path), &f.content).await?;
    }
    Ok(())
}

async fn save_content(state: &AppState, path: &Path, content: &str) -> Result<(), CmdError> {
    // 目标可能不存在：对父目录 canonicalize 后拼接
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    let target = resolve_creatable_in_project(state.fs.as_ref(), &project.root, path)
        .await
        .map_err(|e| path_error(e, path, "路径"))?;
    state.fs.write(&target, content).await?;
    Ok(())
}

/// 新建**单层**目录（roadmap ㊺，已落地）：软件内建文件夹，不必跳出到资源管理器。
///
/// 路径校验与写文件同一条路（D8：`resolve_creatable_in_project` ⇒ 落点必须在项目根内，
/// 且**父目录已存在**——建多层属于上层策略，前端也不会给出带 `/` 的目录名）。
/// 目标已存在 ⇒ **明确报错**而不是静默成功：静默成功会让用户以为建了一个其实没建的目录。
#[tauri::command]
#[specta::specta]
pub async fn create_dir(path: String, state: State<'_, AppState>) -> Result<(), CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    let target = resolve_creatable_in_project(state.fs.as_ref(), &project.root, Path::new(&path))
        .await
        .map_err(|e| path_error(e, Path::new(&path), "目录"))?;
    match state.fs.create_dir(&target).await {
        Ok(()) => {
            debug!("新建目录：{}", target.display());
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // 提示里用**项目内相对路径**：面板只有 256 px 宽，绝对路径要折三行才看得完
            let shown = target
                .strip_prefix(&project.root)
                .unwrap_or(&target)
                .display()
                .to_string();
            Err(CmdError::Invalid(format!("已存在同名文件或文件夹：{shown}")))
        }
        Err(e) => Err(CmdError::Internal(format!(
            "建目录失败（{}）：{e}",
            target.display()
        ))),
    }
}

// ---------------------------------------------------------------- 删除 / 改名（文件管理补齐）

/// 删除文件或**整个目录**（roadmap ㊼）。
///
/// 安全边界（三条，缺一条就是数据事故）：
/// 1. **必须已存在**且**在项目根内**（`resolve_in_project`，D8）；
/// 2. **不能是项目根本身**（否则一次点击删掉整个项目）；
/// 3. 目录递归删除 —— 前端已弹过二次确认并把"里面有多少东西"讲清楚。
///
/// 删除后项目状态由前端收口（关掉相关标签、根文件被删则重探）。
#[tauri::command]
#[specta::specta]
pub async fn delete_path(path: String, state: State<'_, AppState>) -> Result<(), CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    // 项目根：`resolve_in_project` 内部已经 canonicalize 过一次（失败会给 RootUnavailable），
    // 这里再取一次是为了拿"项目根本身"来做边界比对（禁止删/改项目根）。
    let target = resolve_in_project(state.fs.as_ref(), &project.root, Path::new(&path))
        .await
        .map_err(|e| path_error(e, Path::new(&path), "路径"))?;
    let root = state.fs.canonicalize(&project.root).await?;
    if target == root {
        return Err(CmdError::Invalid("不能删除项目根目录".into()));
    }    let is_dir = state.fs.is_dir(&target).await.unwrap_or(false);
    if is_dir {
        state.fs.remove_dir_all(&target).await?;
    } else {
        state.fs.remove_file(&target).await?;
    }
    info!("已删除{}：{}", if is_dir { "目录" } else { "文件" }, target.display());
    Ok(())
}

/// 改名（roadmap ㊽）：**同目录内**改个名字（不做跨目录移动）。
///
/// 规则：
/// - `from` 必须已存在且在项目根内，且**不是项目根本身**；
/// - `to` 的父目录必须已存在、落在项目根内，且**必须与 `from` 同目录**（v1 不做移动）；
/// - `to` 已存在 ⇒ 明确报错（**不覆盖** —— 覆盖式改名会静默毁掉一个文件）。
///
/// 返回**改名后的绝对路径**：前端要拿它去重映射打开的标签与根文件。
#[tauri::command]
#[specta::specta]
pub async fn rename_path(
    from: String,
    to: String,
    state: State<'_, AppState>,
) -> Result<String, CmdError> {
    let project = state
        .project
        .read()
        .await
        .clone()
        .ok_or_else(|| CmdError::Invalid("尚未打开项目".into()))?;
    let src = resolve_in_project(state.fs.as_ref(), &project.root, Path::new(&from))
        .await
        .map_err(|e| path_error(e, Path::new(&from), "原路径"))?;
    let root = state.fs.canonicalize(&project.root).await?;
    if src == root {
        return Err(CmdError::Invalid("不能给项目根目录改名".into()));
    }
    let dst = resolve_creatable_in_project(state.fs.as_ref(), &root, Path::new(&to))
        .await
        .map_err(|e| path_error(e, Path::new(&to), "新路径"))?;
    if dst.parent() != src.parent() {
        return Err(CmdError::Invalid(
            "改名只能在本目录内（不支持跨目录移动）".into(),
        ));
    }
    if state.fs.exists(&dst).await.unwrap_or(false) {
        let shown = dst.strip_prefix(&root).unwrap_or(&dst).display().to_string();
        return Err(CmdError::Invalid(format!("已存在同名文件或文件夹：{shown}")));
    }
    state.fs.rename(&src, &dst).await?;
    info!("已改名：{} → {}", src.display(), dst.display());
    Ok(dst.to_string_lossy().into_owned())
}
