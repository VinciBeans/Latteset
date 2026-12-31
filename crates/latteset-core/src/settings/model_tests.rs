//! `model` 的回归测试（默认值契约 / 通知常量 / 补丁语义等）。
//!
//! （模块拆分：自 model.rs 内联 `mod tests` 逐字外移，断言与文案不变；
//!   仿 settings/merge_tests.rs 先例，经 mod.rs 声明。）
use super::model::*;
use crate::types::CompileMode;
use std::path::PathBuf;


    #[test]
    fn defaults_match_design() {
        let s = Settings::default();
        assert_eq!(s.schema_version, SCHEMA_VERSION);
        assert_eq!(SCHEMA_VERSION, 3, "v3 = 形态收成内嵌唯一（ADR-0015 决策 2）");
        assert_eq!(s.compile.mode, CompileMode::Continuous);
        assert_eq!(s.compile.debounce_ms, 500);
        assert_eq!(s.compile.timeout_secs, 120);
        assert_eq!(s.tectonic, TectonicSettings::default(), "默认没有资源覆盖");
        assert!(s.notices.is_empty(), "默认不该带迁移提示");
        assert_eq!(s.root_file, None);
    }

    /// `schema_version` 缺失（极老文件）要能读，且不因缺键而整份丢失。
    #[test]
    fn settings_without_schema_version_still_deserializes() {
        let json = r#"{"compile":{"mode":"continuous","debounce_ms":500,"timeout_secs":120}}"#;
        let s: Settings = serde_json::from_str(json).expect("缺 schema_version 必须能读");
        assert_eq!(s.schema_version, SCHEMA_VERSION, "缺键按当前版本兜底");
        assert_eq!(s.compile.timeout_secs, 120);
    }

    /// 旧 JSON 里的 `compile.engine` 必须**静默忽略**（不加 `deny_unknown_fields`）：
    /// ADR-0015 要求"旧值不作为错误"。
    #[test]
    fn legacy_engine_key_is_ignored_not_rejected() {
        let json = r#"{"schema_version":1,"compile":{"mode":"continuous","debounce_ms":500,
            "timeout_secs":120,"engine":"xelatex"},"root_file":null}"#;
        let s: Settings = serde_json::from_str(json).expect("旧 engine 键必须被忽略");
        assert_eq!(s.compile.timeout_secs, 120);
        // 项目覆盖同理：旧 `compile.engine` 不报错、也不影响合并
        let o: ProjectOverrides = serde_json::from_str(r#"{"compile":{"engine":"lualatex"}}"#)
            .expect("项目覆盖里的旧 engine 必须被忽略");
        assert_eq!(o.compile.unwrap().timeout_secs, None);
    }

    /// v3 删掉了形态位：旧文件里残留的形态位键必须**静默忽略**
    /// （同 `compile.engine`：不加 `deny_unknown_fields`），同段资源照常读出，
    /// 且新写出的 JSON 不再带这个键。
    #[test]
    fn legacy_form_key_is_ignored_not_rejected() {
        let json = r#"{"schema_version":2,"compile":{"mode":"continuous","debounce_ms":500,
            "timeout_secs":120},"tectonic":{"lib_form":true,
            "bundle":"file:///E:/Works/bundle","cache_dir":null},"root_file":null}"#;
        let s: Settings = serde_json::from_str(json).expect("旧形态位必须被忽略");
        assert_eq!(
            s.tectonic.bundle.as_deref(),
            Some("file:///E:/Works/bundle"),
            "同一段里的资源设置要保留"
        );
        let reserialized = serde_json::to_value(&s.tectonic).unwrap();
        assert!(
            reserialized.get("lib_form").is_none(),
            "v3 的 tectonic 不再有形态位：{reserialized}"
        );
    }

    /// `notices` 空表不落盘（老前端不会看到多出来的键），有值时正常往返。
    #[test]
    fn notices_serde_and_skip_when_empty() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(!json.contains("notices"), "空表不该出现在磁盘上：{json}");

        let n = Notice {
            id: ENGINE_UNIFIED_NOTICE_ID.to_owned(),
            level: NoticeLevel::Info,
            message: ENGINE_UNIFIED_NOTICE_MESSAGE.to_owned(),
        };
        let s = Settings { notices: vec![n.clone()], ..Settings::default() };
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.notices, vec![n]);
        // 级别用 snake_case（DTO 口径）
        assert!(json.contains("\"level\":\"info\""), "{json}");
    }

    #[test]
    fn settings_serde_roundtrip() {
        let s = Settings {
            root_file: Some(PathBuf::from("main.tex")),
            ..Settings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn overrides_deserialize_partial_json() {
        // 项目文件只写覆盖的键（modules.md §6）
        let json = r#"{"compile": {"mode": "on_save"}}"#;
        let o: ProjectOverrides = serde_json::from_str(json).unwrap();
        assert_eq!(o.compile.as_ref().unwrap().mode, Some(CompileMode::OnSave));
        assert_eq!(o.compile.as_ref().unwrap().debounce_ms, None);
        assert_eq!(o.root_file, None);
    }

    #[test]
    fn overrides_serde_omits_none_fields() {
        let o = ProjectOverrides::default();
        let json = serde_json::to_string(&o).unwrap();
        assert_eq!(json, "{}");
    }

    #[test]
    fn patch_serde_roundtrip() {
        let p = SettingsPatch {
            timeout_secs: Some(60),
            root_file: Some(Some(PathBuf::from("thesis.tex"))),
            ..SettingsPatch::default()
        };
        let json = serde_json::to_string(&p).unwrap();
        let back: SettingsPatch = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
        // 显式清空：root_file = null
        let clear: SettingsPatch = serde_json::from_str(r#"{"root_file": null}"#).unwrap();
        assert_eq!(clear.root_file, Some(None));
        // 旧前端仍可能发旧形态位键：按未知字段忽略、不报错（v3 已无这个设置）
        let legacy: SettingsPatch =
            serde_json::from_str(r#"{"lib_form":true,"timeout_secs":60}"#).unwrap();
        assert_eq!(legacy.timeout_secs, Some(60), "同批合法键仍要生效");
        assert_eq!(legacy, SettingsPatch { timeout_secs: Some(60), ..Default::default() });
    }

    /// 绝对 Windows 路径要补成上游认的 `file:///` URL（LB-1：否则被当成 scheme `e` 吃掉）。
    #[test]
    fn normalize_bundle_fixes_absolute_windows_paths() {
        for (input, want) in [
            (r"E:\Works\bundle", "file:///E:/Works/bundle"),
            ("E:/Works/bundle", "file:///E:/Works/bundle"),
            // 「复制为路径」会给整串包上引号，且可能带首尾空白
            (r#"  "E:\Works\bundle"  "#, "file:///E:/Works/bundle"),
        ] {
            assert_eq!(TectonicSettings::normalize_bundle(input), want, "输入 {input:?}");
        }
    }

    /// 已经是可行写法的输入必须**原样透传**（不能把 `file:///…` 变成 `file:///file:///…`）。
    #[test]
    fn normalize_bundle_passes_through_viable_forms() {
        for s in [
            "file:///E:/Works/bundle",
            "file:///home/u/bundle",
            "bundles/local",     // 相对路径：上游认的第二种给法
            "https://example.com/bundle.zip",
            "",                  // 空串 = 清除，调用方按空串处理
        ] {
            assert_eq!(TectonicSettings::normalize_bundle(s), s, "{s:?} 不该被改写");
        }
        // 只有盘符、没有分隔符的（`E:`）不算绝对路径，交给 validate/上游报错，不要猜
        assert_eq!(TectonicSettings::normalize_bundle("E:"), "E:");
    }
