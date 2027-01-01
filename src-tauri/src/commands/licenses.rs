//! 第三方许可材料命令（模块拆分：自 commands.rs 逐字外移）。
//!
//! About 入口打开随安装包分发的第三方许可材料：`Notices` 打开声明正文，
//! `Sources` 打开 GPL 字体 Corresponding Source 目录。目标路径由安装资源目录
//! + 固定文件名算出（D8「能免则免用户输入路径」），只读、不接受前端路径；
//! 缺失时给可行动错误（重装 / 手动路径），不静默失败。

use super::{AppState, CmdError};
use std::path::{Path, PathBuf};
use tauri::State;

/// 第三方许可材料的**安装包资源**根目录（`bundle.resources` 把 `src-tauri/resources/licenses`
/// 映射到安装目录 `licenses/`，见 `tauri.conf.json` 与 `docs/dev/tectonic-licensing.md` §8.4）。
///
/// 前端**不硬编码路径**：目录由安装形态决定，由这条命令解析后交给系统打开。
/// 开发构建（`tauri dev`）不铺 `bundle.resources` ⇒ 回退仓库内同名的资源树，
/// 让 About 入口在真机上可点开验证；发布构建缺资源**显式报错**，不静默。
fn licenses_root(app: &tauri::AppHandle) -> Result<PathBuf, CmdError> {
    use tauri::Manager;
    let installed = app
        .path()
        .resource_dir()
        .ok()
        .map(|r| r.join("licenses"));
    if let Some(p) = installed.as_ref().filter(|p| p.is_dir()) {
        return Ok(p.clone());
    }
    #[cfg(debug_assertions)]
    {
        let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("licenses");
        if dev.is_dir() {
            return Ok(dev);
        }
    }
    Err(CmdError::NotFound(format!(
        "找不到随安装包分发的许可材料目录（预期：{}）。安装包可能不完整或被清理；请重新安装 Latteset。",
        installed
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "<资源目录>/licenses".into())
    )))
}

/// `kind` → 许可材料落点（相对 `licenses/` 的**固定文件名**，只有这两种）。
/// 纯映射：路径不来自前端，前端只传"看哪一个"。
fn license_target(licenses_root: &Path, kind: &str) -> Result<(PathBuf, &'static str), CmdError> {
    match kind {
        "notices" => Ok((
            licenses_root.join("THIRD-PARTY-NOTICES.md"),
            "第三方许可声明",
        )),
        "sources" => Ok((licenses_root.join("sources"), "字体源码目录")),
        other => Err(CmdError::Invalid(format!(
            "未知的许可材料类型：{other}（可选 notices / sources）"
        ))),
    }
}

/// 打开随安装包分发的第三方许可材料（About 入口）：`Notices` 打开声明正文，
/// `Sources` 打开 GPL 字体 Corresponding Source 目录。
///
/// **只读、不接受路径**：目标由安装资源目录 + 固定文件名算出（D8 的"能免则免用户输入路径"）。
/// 缺失时给可行动错误（重装 / 手动路径），不静默失败。
#[tauri::command]
#[specta::specta]
pub fn open_licenses(kind: String, state: State<'_, AppState>) -> Result<(), CmdError> {
    let root = licenses_root(&state.app)?;
    let (target, label) = license_target(&root, &kind)?;
    if !target.exists() {
        return Err(CmdError::NotFound(format!(
            "找不到{label}：{}。安装包可能不完整或被清理；请重新安装 Latteset（许可材料随安装包分发，位于安装目录 licenses/ 下）。",
            target.display()
        )));
    }
    match tauri_plugin_opener::open_path(&target, None::<&str>) {
        Ok(()) => Ok(()),
        Err(open_err) => {
            // `.md` 在部分 Windows 上没有关联程序：退回"在文件管理器中定位"（用户仍可双击打开），
            // 只有连文件管理器都起不来才报错 —— 不把失败吞掉。
            tauri_plugin_opener::reveal_item_in_dir(&target).map_err(|reveal_err| {
                CmdError::Internal(format!(
                    "无法打开{label}（{}）：{open_err}；在文件管理器中定位也失败（{reveal_err}）。请手动打开该路径。",
                    target.display()
                ))
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 许可材料入口只接受两个固定 kind，且**不接受前端给路径**（未知 kind 显式 Invalid）。
    #[test]
    fn license_target_maps_known_kinds_only() {
        let root = Path::new(r"C:\app\licenses");
        assert_eq!(
            license_target(root, "notices").unwrap().0,
            root.join("THIRD-PARTY-NOTICES.md")
        );
        assert_eq!(
            license_target(root, "sources").unwrap().0,
            root.join("sources")
        );
        for kind in ["", "notices.md", r"C:\app\licenses\sources", "../sources"] {
            let err = license_target(root, kind).unwrap_err();
            assert!(
                matches!(err, CmdError::Invalid(_)),
                "未知 kind 必须是 Invalid（拒绝任意路径），实际：{err:?}"
            );
        }
    }
}
