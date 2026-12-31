//! `merge`/`apply_patch` 的回归测试（设置合并与局部更新，modules.md §6）。
//!
//! （模块拆分：自 merge.rs 内联 `mod tests` 逐字外移，逻辑与断言不变；
//!   与 `synctex/resolve_tests.rs` 同款先例。）
use super::merge::{apply_patch, merge};
use super::{ProjectOverrides, Settings, SettingsPatch};
use crate::settings::model::{
    CompileOverrides, CompileSettings, Notice, NoticeLevel, ENGINE_UNIFIED_NOTICE_ID,
    SCHEMA_VERSION,
};
use crate::types::CompileMode;
use std::path::PathBuf;

fn global() -> Settings {
    Settings {
        schema_version: SCHEMA_VERSION,
        compile: CompileSettings {
            mode: CompileMode::Continuous,
            debounce_ms: 500,
            timeout_secs: 120,
            new_file_wizard: true,
        },
        tectonic: Default::default(),
        ui: Default::default(),
        notices: Vec::new(),
        root_file: None,
    }
}

/// 主题走 patch：只改 `ui.theme`，且**默认值是 Light**（升级后外观不变）。
#[test]
fn apply_patch_theme_only_touches_ui() {
    use crate::settings::model::UiTheme;
    let mut s = global();
    assert_eq!(s.ui.theme, UiTheme::Light, "默认必须是浅色：升级不该静默换外观");
    apply_patch(
        &mut s,
        &SettingsPatch {
            theme: Some(UiTheme::Dark),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    assert_eq!(s.ui.theme, UiTheme::Dark);
    assert_eq!(s.compile.timeout_secs, 120, "其余字段不动");
    // 不带 theme 的 patch 不改它
    apply_patch(&mut s, &SettingsPatch { timeout_secs: Some(60), ..Default::default() }).unwrap();
    assert_eq!(s.ui.theme, UiTheme::Dark);
}

/// 旧 settings.json（没有 `ui` 键）仍要能读 —— 否则升级即丢配置。
#[test]
fn settings_without_ui_key_deserializes() {
    let json = r#"{"schema_version":1,"compile":{"mode":"continuous","debounce_ms":500,
        "timeout_secs":120,"engine":"xelatex"},"root_file":null}"#;
    let s: Settings = serde_json::from_str(json).expect("缺 ui 键必须能读");
    assert_eq!(s.ui.theme, crate::settings::model::UiTheme::Light);
}

/// `compile.new_file_wizard` 是后加的键：旧文件里没有它也要能读，且按**默认开**补齐
/// ——否则升级那一刻整个 settings.json 解析失败（roadmap ㊺ §6.13.1-A）。
#[test]
fn settings_without_wizard_key_defaults_to_on() {
    let json = r#"{"schema_version":1,"compile":{"mode":"continuous","debounce_ms":500,
        "timeout_secs":120,"engine":"xelatex"},"root_file":null}"#;
    let s: Settings = serde_json::from_str(json).expect("缺 new_file_wizard 键必须能读");
    assert!(s.compile.new_file_wizard, "缺键 = 默认开（新手第一条路要有人领）");
    assert!(Settings::default().compile.new_file_wizard);
}

/// 向导开关走 patch：只改它一个（关掉后建文件回到"空文件"行为）。
#[test]
fn apply_patch_toggles_wizard_only() {
    let mut s = global();
    apply_patch(
        &mut s,
        &SettingsPatch {
            new_file_wizard: Some(false),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    assert!(!s.compile.new_file_wizard);
    assert_eq!(s.compile.timeout_secs, 120, "其余字段不动");
    assert_eq!(s.compile.mode, CompileMode::Continuous);
    // 不带这个键的 patch 不改它
    apply_patch(&mut s, &SettingsPatch { timeout_secs: Some(60), ..Default::default() }).unwrap();
    assert!(!s.compile.new_file_wizard, "未被 patch 提及就不该被重置");
}

/// 它是**全局**设置（无项目覆盖）：项目文件里写了也影响不到它。
#[test]
fn wizard_is_not_project_overridable() {
    let mut g = global();
    g.compile.new_file_wizard = false;
    let merged = merge(&g, &ProjectOverrides::default());
    assert!(!merged.compile.new_file_wizard, "项目覆盖不该有它的位置");
}

#[test]
fn merge_empty_overrides_is_identity() {
    let g = global();
    let merged = merge(&g, &ProjectOverrides::default());
    assert_eq!(merged, g);
}

#[test]
fn merge_partial_override_inherits_rest() {
    let g = global();
    let o = ProjectOverrides {
        compile: Some(CompileOverrides {
            mode: Some(CompileMode::OnSave),
            ..CompileOverrides::default()
        }),
        root_file: Some(PathBuf::from("thesis.tex")),
    };
    let merged = merge(&g, &o);
    assert_eq!(merged.compile.mode, CompileMode::OnSave);
    // 未覆盖的键继承全局
    assert_eq!(merged.compile.debounce_ms, 500);
    assert_eq!(merged.compile.timeout_secs, 120);
    assert_eq!(merged.root_file.as_deref(), Some(std::path::Path::new("thesis.tex")));
    // 纯函数：全局未被修改
    assert_eq!(g.compile.mode, CompileMode::Continuous);
    assert_eq!(g.root_file, None);
}

#[test]
fn merge_overrides_all_compile_fields() {
    let o = ProjectOverrides {
        compile: Some(CompileOverrides {
            mode: Some(CompileMode::OnSave),
            debounce_ms: Some(800),
            timeout_secs: Some(60),
        }),
        ..ProjectOverrides::default()
    };
    let merged = merge(&global(), &o);
    assert_eq!(merged.compile.mode, CompileMode::OnSave);
    assert_eq!(merged.compile.debounce_ms, 800);
    assert_eq!(merged.compile.timeout_secs, 60);
}

#[test]
fn apply_patch_sets_only_given_keys() {
    let mut s = global();
    let patch = SettingsPatch {
        timeout_secs: Some(60),
        ..SettingsPatch::default()
    };
    apply_patch(&mut s, &patch).unwrap();
    assert_eq!(s.compile.timeout_secs, 60);
    assert_eq!(s.compile.mode, CompileMode::Continuous); // 未动
    assert_eq!(s.compile.debounce_ms, 500); // 未动
}

#[test]
fn apply_patch_root_file_set_and_clear() {
    let mut s = global();
    apply_patch(
        &mut s,
        &SettingsPatch {
            root_file: Some(Some(PathBuf::from("main.tex"))),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    assert_eq!(s.root_file.as_deref(), Some(std::path::Path::new("main.tex")));
    apply_patch(
        &mut s,
        &SettingsPatch {
            root_file: Some(None),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    assert_eq!(s.root_file, None);
}

#[test]
fn apply_patch_invalid_value_leaves_settings_untouched() {
    let mut s = global();
    let patch = SettingsPatch {
        timeout_secs: Some(9999), // 超界
        ..SettingsPatch::default()
    };
    assert!(apply_patch(&mut s, &patch).is_err());
    assert_eq!(s.compile.timeout_secs, 120); // 原值未动
}

/// 走 patch 的 bundle 一律是**存储形态**：`E:\…` 也存得下。
#[test]
fn apply_patch_normalizes_bundle_to_stored_form() {
    let mut s = global();
    apply_patch(
        &mut s,
        &SettingsPatch {
            bundle: Some(r"E:\Works\bundle".to_owned()),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    assert_eq!(s.tectonic.bundle.as_deref(), Some("file:///E:/Works/bundle"));

    // 空串仍然 = 清除（归一化不能把"清除"变成"设了一个空值"）
    apply_patch(
        &mut s,
        &SettingsPatch {
            bundle: Some("  ".to_owned()),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    assert_eq!(s.tectonic.bundle, None);
}

fn notice(id: &str) -> Notice {
    Notice {
        id: id.to_owned(),
        level: NoticeLevel::Info,
        message: "x".to_owned(),
    }
}

/// `dismiss_notice` 按 id 移除；**空串 / 未知 id 无害**（连点两次不该报错）。
#[test]
fn apply_patch_dismisses_notice_by_id() {
    let mut s = global();
    s.notices = vec![notice(ENGINE_UNIFIED_NOTICE_ID), notice("other")];

    apply_patch(
        &mut s,
        &SettingsPatch {
            dismiss_notice: Some(ENGINE_UNIFIED_NOTICE_ID.to_owned()),
            ..SettingsPatch::default()
        },
    )
    .unwrap();
    assert_eq!(s.notices.len(), 1, "只移除点名的那条：{:?}", s.notices);
    assert_eq!(s.notices[0].id, "other");

    // 再点一次 / 空串 / 未知 id：都不该失败，也不该动别的条目
    for id in [ENGINE_UNIFIED_NOTICE_ID, "", "no-such-notice"] {
        apply_patch(
            &mut s,
            &SettingsPatch {
                dismiss_notice: Some(id.to_owned()),
                ..SettingsPatch::default()
            },
        )
        .expect("dismiss 未知 id 必须无害");
        assert_eq!(s.notices.len(), 1);
    }
    // 不带这个键的 patch 不动提示
    apply_patch(&mut s, &SettingsPatch { timeout_secs: Some(60), ..Default::default() }).unwrap();
    assert_eq!(s.notices.len(), 1);
}

/// 提示是**全局**的：项目覆盖既不能加也不能清（无项目级 notices 字段）。
#[test]
fn notices_are_not_project_overridable() {
    let mut g = global();
    g.notices = vec![notice(ENGINE_UNIFIED_NOTICE_ID)];
    let merged = merge(&g, &ProjectOverrides::default());
    assert_eq!(merged.notices.len(), 1, "项目覆盖不该移除全局提示");
}
