//! 设置合并与局部更新（modules.md §6）。

use super::model::{ProjectOverrides, Settings, SettingsPatch, TectonicSettings};
use std::path::PathBuf;

/// 项目覆盖全局：字段级 Option 语义，缺失继承全局（modules.md §6 merge 算法）。
///
/// 纯函数：不修改入参，返回新值。
pub fn merge(global: &Settings, overrides: &ProjectOverrides) -> Settings {
    let mut s = global.clone();
    if let Some(compile) = &overrides.compile {
        if let Some(v) = compile.mode {
            s.compile.mode = v;
        }
        if let Some(v) = compile.debounce_ms {
            s.compile.debounce_ms = v;
        }
        if let Some(v) = compile.timeout_secs {
            s.compile.timeout_secs = v;
        }
    }
    if let Some(v) = &overrides.root_file {
        s.root_file = Some(v.clone());
    }
    s
}

/// 局部更新：只改 patch 里的键，其余不动；更新后整体校验（modules.md §6）。
///
/// 失败时**不修改** `settings`（先应用到副本，校验通过才写回）。
pub fn apply_patch(settings: &mut Settings, patch: &SettingsPatch) -> Result<(), Vec<String>> {
    let mut next = settings.clone();
    if let Some(v) = patch.mode {
        next.compile.mode = v;
    }
    if let Some(v) = patch.debounce_ms {
        next.compile.debounce_ms = v;
    }
    if let Some(v) = patch.timeout_secs {
        next.compile.timeout_secs = v;
    }
    if let Some(v) = patch.new_file_wizard {
        next.compile.new_file_wizard = v;
    }
    // 一次性提示 dismiss（按 id 移除）：空串 / 未知 id 都无害——设置面可能连点两次，
    // 不能因为"这条已经没了"而报错。
    if let Some(id) = &patch.dismiss_notice {
        next.notices.retain(|n| n.id != *id);
    }
    if let Some(v) = &patch.root_file {
        next.root_file = v.clone();
    }
    // Tectonic 资源（全局；空串 = 清除，见 `SettingsPatch` 的字段说明）
    if let Some(v) = &patch.bundle {
        // 归一化在前、校验在后：用户给的 `E:\…` 在这里被补成 `file:///E:/…`，于是 validate 里
        // "绝对 Windows 路径"那条只剩兜底作用（拦绕过 patch 的写入，如手改 settings.json）。
        next.tectonic.bundle =
            Some(TectonicSettings::normalize_bundle(v)).filter(|s| !s.is_empty());
    }
    if let Some(v) = &patch.cache_dir {
        next.tectonic.cache_dir = Some(PathBuf::from(v.trim())).filter(|p| !p.as_os_str().is_empty());
    }
    // 界面（roadmap ⑩）：全局，无项目覆盖
    if let Some(v) = patch.theme {
        next.ui.theme = v;
    }
    super::validate::validate(&next)?;
    *settings = next;
    Ok(())
}
