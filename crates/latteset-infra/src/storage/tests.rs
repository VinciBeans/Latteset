//! storage 模块单元测试。
//!
//! 自 [`super`]（`storage.rs`）内联 `#[cfg(test)] mod tests { … }` **逐字**外移而来：
//! 经 `#[cfg(test)] mod tests;` 声明，测试内容、断言与运行行为完全不变；`use super::*`
//! 仍指向 `storage` 模块，对 `SettingsStorage` / 迁移助手等的可见性与原来一致。

    use super::*;
    use crate::fs::TokioFs;
    use latteset_core::settings::model::CompileOverrides;
    use latteset_core::settings::TectonicSettings;
    use latteset_core::settings::{
        NoticeLevel, ENGINE_UNIFIED_NOTICE_ID, ENGINE_UNIFIED_NOTICE_MESSAGE,
        FORM_EMBEDDED_NOTICE_ID, FORM_EMBEDDED_NOTICE_MESSAGE, SUBPROCESS_FORM_REMOVED_NOTICE_ID,
        SUBPROCESS_FORM_REMOVED_NOTICE_MESSAGE,
    };

    /// 每个用例一个独立临时目录（含 `<pid>`，避免并行测试互相踩）。
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("latteset-storage-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// v1 设置（带 `engine` 与旧形态位）——升级前磁盘上的真实形态。
    const V1_JSON: &str = r#"{
  "schema_version": 1,
  "compile": {
    "mode": "on_save",
    "debounce_ms": 400,
    "timeout_secs": 77,
    "engine": "xelatex",
    "new_file_wizard": false
  },
  "tectonic": {
    "lib_form": true
  },
  "root_file": "main.tex"
}"#;

    /// v2 设置且形态位 `true`（库内嵌档）：阶段① 会落盘的形状，含资源设置。
    const V2_JSON_LIB_TRUE: &str = r#"{
  "schema_version": 2,
  "compile": {
    "mode": "on_save",
    "debounce_ms": 400,
    "timeout_secs": 77,
    "new_file_wizard": false
  },
  "tectonic": {
    "lib_form": true,
    "bundle": "file:///E:/Works/bundle",
    "cache_dir": null
  },
  "root_file": "main.tex"
}"#;

    /// v2 设置且形态位 `false`（子进程档）：唯一需要额外"子进程形态已删除"警告的老用户。
    const V2_JSON_LIB_FALSE: &str = r#"{
  "schema_version": 2,
  "compile": {
    "mode": "continuous",
    "debounce_ms": 500,
    "timeout_secs": 120,
    "new_file_wizard": true
  },
  "tectonic": {
    "lib_form": false,
    "bundle": null,
    "cache_dir": null
  },
  "root_file": null
}"#;

    /// v3 设置（当前形状）：不该被迁移触碰。
    const V3_JSON: &str = r#"{
  "schema_version": 3,
  "compile": {
    "mode": "continuous",
    "debounce_ms": 500,
    "timeout_secs": 120,
    "new_file_wizard": true
  },
  "tectonic": {
    "bundle": null,
    "cache_dir": null
  },
  "root_file": null
}"#;

    #[test]
    fn effective_merges_overrides() {
        let g = Settings::default();
        let mut o = ProjectOverrides::default();
        o.compile = Some(CompileOverrides {
            timeout_secs: Some(60),
            ..Default::default()
        });
        let s = SettingsStorage::effective(&g, &o);
        assert_eq!(s.compile.timeout_secs, 60);
        // 未覆盖字段继承全局
        assert_eq!(s.compile.debounce_ms, g.compile.debounce_ms);
    }

    /// 项目覆盖文件固定在 `<项目根>/.latteset/settings.json`。
    ///
    /// 断言必须平台中立：Unix 上 `\` **不是**路径分隔符，拿 `C:\` 字面量与
    /// join 结果比较会在 Linux CI 上必红（`C:\proj/.latteset/settings.json`
    /// ≠ `C:\proj\.latteset\settings.json`）。Windows 绝对根的"反斜杠原样保留"
    /// 单独用 `#[cfg(windows)]` 断言。
    #[test]
    fn project_overrides_path_is_dot_latteset_settings() {
        let root = Path::new("proj");
        assert_eq!(
            project_overrides_path(root),
            root.join(".latteset").join("settings.json")
        );

        #[cfg(windows)]
        assert_eq!(
            project_overrides_path(Path::new(r"C:\proj")),
            PathBuf::from(r"C:\proj\.latteset\settings.json")
        );
    }

    // ---- v1 → v2 → v3 迁移（ADR-0015）----

    /// v1 一次升到 v3：版本 3、旧 engine 与旧形态位被忽略、v1 原文备份、追加 v3 提示、其余设置不变。
    ///
    /// V1_JSON 的形态位是 `true`（库内嵌档）⇒ **不该**收到"子进程形态已删除"警告。
    #[tokio::test]
    async fn migrates_v1_with_engine_and_keeps_other_settings() {
        let dir = temp_dir("migrate");
        let path = dir.join("settings.json");
        std::fs::write(&path, V1_JSON).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded.schema_version, SCHEMA_VERSION);
        assert_eq!(SCHEMA_VERSION, 3, "阶段②的当前版本");
        assert_eq!(loaded.compile.mode, latteset_core::types::CompileMode::OnSave);
        assert_eq!(loaded.compile.debounce_ms, 400, "其余字段必须原样保留");
        assert_eq!(loaded.compile.timeout_secs, 77);
        assert!(!loaded.compile.new_file_wizard);
        assert_eq!(loaded.tectonic, TectonicSettings::default(), "旧文件没给资源，迁移后仍是默认");
        assert_eq!(
            loaded.root_file.as_deref(),
            Some(Path::new("main.tex")),
            "root_file 覆盖要保持"
        );

        // 一次性提示：v1 升 v3 恰好两条（引擎统一 + 形态固定），id/级别/文案固定
        assert_eq!(loaded.notices.len(), 2, "{:?}", loaded.notices);
        assert_eq!(loaded.notices[0].id, ENGINE_UNIFIED_NOTICE_ID);
        assert_eq!(loaded.notices[0].level, NoticeLevel::Info);
        assert_eq!(loaded.notices[0].message, ENGINE_UNIFIED_NOTICE_MESSAGE);
        assert_eq!(loaded.notices[1].id, FORM_EMBEDDED_NOTICE_ID);
        assert_eq!(loaded.notices[1].level, NoticeLevel::Info);
        assert_eq!(loaded.notices[1].message, FORM_EMBEDDED_NOTICE_MESSAGE);
        assert!(
            loaded.notices.iter().all(|n| n.id != SUBPROCESS_FORM_REMOVED_NOTICE_ID),
            "形态位 true（库内嵌档）不该收到子进程警告：{:?}",
            loaded.notices
        );

        // 原文件已备份（内容 = 迁移前的 v1 原文，文件名按迁移源版本 `settings.json.v1.bak`）
        let backup = backup_path(&path, 1);
        assert_eq!(
            backup.file_name().and_then(|n| n.to_str()),
            Some("settings.json.v1.bak"),
            "备份文件名是契约的一部分"
        );
        assert!(backup.exists(), "必须留 settings.json.v1.bak");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), V1_JSON);
        assert!(
            !backup_path(&path, 2).exists(),
            "v1 一次升到 v3 只留一份原文备份（不凭空生出 .v2.bak）"
        );

        // 落盘文件已是 v3、没有 engine / 旧形态位、带两条提示
        let persisted = std::fs::read_to_string(&path).unwrap();
        assert!(!persisted.contains("\"engine\""), "落盘后不应再有 engine 键：{persisted}");
        assert!(!persisted.contains("\"lib_form\""), "落盘后不应再有旧形态位：{persisted}");
        let rewritten: Settings = serde_json::from_str(&persisted).unwrap();
        assert_eq!(rewritten.schema_version, 3);
        assert_eq!(rewritten.notices.len(), 2);
        assert_eq!(rewritten.compile.timeout_secs, 77);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 迁移**幂等**：再读一次不重复加提示、不再改文件（备份保持原文）。
    #[tokio::test]
    async fn migration_is_idempotent() {
        let dir = temp_dir("migrate-idempotent");
        let path = dir.join("settings.json");
        std::fs::write(&path, V1_JSON).unwrap();
        let s = SettingsStorage::new(path.clone());

        let first = s.load_global(&TokioFs).await;
        let after_first = std::fs::read_to_string(&path).unwrap();
        let second = s.load_global(&TokioFs).await;
        let after_second = std::fs::read_to_string(&path).unwrap();

        assert_eq!(first.notices, second.notices, "第二次读不得追加提示");
        assert_eq!(second.notices.len(), 2);
        assert_eq!(after_first, after_second, "v3 已是幂等，不该再改写文件");
        assert_eq!(std::fs::read_to_string(backup_path(&path, 1)).unwrap(), V1_JSON);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v3 且无旧键：**一个字节都不改**、不备份、不加提示。
    #[tokio::test]
    async fn v3_settings_are_untouched() {
        let dir = temp_dir("v3-clean");
        let path = dir.join("settings.json");
        std::fs::write(&path, V3_JSON).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert!(loaded.notices.is_empty(), "v3 文件不该冒提示：{:?}", loaded.notices);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), V3_JSON, "v3 文件不该被重写");
        assert!(!backup_path(&path, 1).exists(), "不需要迁移就不备份 v1");
        assert!(!backup_path(&path, 2).exists(), "不需要迁移就不备份 v2");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v2（形态位 `true` = 库内嵌档）→ v3：只加"形态已固定"一条 info，资源设置原样保留。
    #[tokio::test]
    async fn migrates_v2_lib_true_without_subprocess_warning() {
        let dir = temp_dir("migrate-v2-lib-true");
        let path = dir.join("settings.json");
        std::fs::write(&path, V2_JSON_LIB_TRUE).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded.schema_version, 3);
        assert_eq!(loaded.compile.timeout_secs, 77, "其余字段必须原样保留");
        assert_eq!(
            loaded.tectonic.bundle.as_deref(),
            Some("file:///E:/Works/bundle"),
            "资源设置要保留"
        );
        assert_eq!(loaded.notices.len(), 1, "{:?}", loaded.notices);
        assert_eq!(loaded.notices[0].id, FORM_EMBEDDED_NOTICE_ID);
        assert!(
            loaded.notices.iter().all(|n| n.id != SUBPROCESS_FORM_REMOVED_NOTICE_ID),
            "库内嵌档不该收到子进程警告：{:?}",
            loaded.notices
        );

        // 备份按迁移源版本命名：v2 原文 → settings.json.v2.bak
        let backup = backup_path(&path, 2);
        assert_eq!(
            backup.file_name().and_then(|n| n.to_str()),
            Some("settings.json.v2.bak"),
            "v2 → v3 的备份名是契约的一部分"
        );
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), V2_JSON_LIB_TRUE);
        assert!(!backup_path(&path, 1).exists(), "v2 迁移不该留 v1 备份");

        let persisted = std::fs::read_to_string(&path).unwrap();
        assert!(!persisted.contains("\"lib_form\""), "落盘后不应再有旧形态位：{persisted}");
        let rewritten: Settings = serde_json::from_str(&persisted).unwrap();
        assert_eq!(rewritten.schema_version, 3);
        assert_eq!(rewritten.notices.len(), 1);

        // 幂等：再读一次不追加、不改写
        let again = s.load_global(&TokioFs).await;
        assert_eq!(again.notices, loaded.notices);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), persisted);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v2（形态位 `false` = 子进程档）→ v3：额外追加 **warning**（不静默降级，ADR-0015 第 4 条）。
    #[tokio::test]
    async fn migrates_v2_subprocess_user_with_warning() {
        let dir = temp_dir("migrate-v2-subprocess");
        let path = dir.join("settings.json");
        std::fs::write(&path, V2_JSON_LIB_FALSE).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded.schema_version, 3);
        assert_eq!(loaded.notices.len(), 2, "{:?}", loaded.notices);
        assert_eq!(loaded.notices[0].id, FORM_EMBEDDED_NOTICE_ID);
        assert_eq!(loaded.notices[0].level, NoticeLevel::Info);
        assert_eq!(loaded.notices[1].id, SUBPROCESS_FORM_REMOVED_NOTICE_ID);
        assert_eq!(loaded.notices[1].level, NoticeLevel::Warning);
        assert_eq!(
            loaded.notices[1].message, SUBPROCESS_FORM_REMOVED_NOTICE_MESSAGE,
            "子进程老用户要看到「不再调用本机 biber」这句"
        );
        assert_eq!(
            std::fs::read_to_string(backup_path(&path, 2)).unwrap(),
            V2_JSON_LIB_FALSE
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `schema_version` 缺失（极老文件）：按 v1 处理——能读、不丢字段、升到 3。
    #[tokio::test]
    async fn missing_schema_version_is_treated_as_v1() {
        let dir = temp_dir("no-version");
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            r#"{"compile":{"mode":"on_save","debounce_ms":300,"timeout_secs":60},"root_file":null}"#,
        )
        .unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded.schema_version, 3, "缺键按 v1 迁移到当前版本");
        assert_eq!(loaded.compile.debounce_ms, 300, "缺版本号不影响其余字段");
        // 旧文件没有形态位 ⇒ 只有引擎统一 + 形态固定两条，不追加子进程警告
        assert_eq!(loaded.notices.len(), 2, "{:?}", loaded.notices);
        assert!(backup_path(&path, 1).exists(), "缺版本号按 v1 命名备份");
        let rewritten: Settings = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(rewritten.schema_version, 3);
        assert_eq!(rewritten.compile.timeout_secs, 60);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v1 且**越界**：先迁移（留备份），再按既有语义回退默认并落盘。
    #[tokio::test]
    async fn out_of_range_v1_migrates_then_falls_back_to_default() {
        let dir = temp_dir("migrate-range");
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            r#"{"schema_version":1,"compile":{"mode":"continuous","debounce_ms":50,"timeout_secs":1,"engine":"xelatex"},"root_file":null}"#,
        )
        .unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded, Settings::default(), "越界应回退默认");
        let rewritten: Settings = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
            .expect("回退后落盘内容应可解析");
        assert_eq!(rewritten, Settings::default(), "回退后应落盘默认值");
        assert!(backup_path(&path, 1).exists(), "迁移过的文件仍应留备份");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// review E5 ①：**已有 `settings.json.v1.bak` 时不得覆盖**。
    ///
    /// 场景：迁移走两次（文件只读导致第一次没落盘 → 下次启动重走；或用户手工改回旧版本）。
    /// 无条件 `copy` 会把最早那份原始备份换成本次内容 ⇒ 最早原文永久丢失。
    #[tokio::test]
    async fn existing_v1_backup_is_not_overwritten() {
        let dir = temp_dir("bak-keep");
        let path = dir.join("settings.json");
        let backup = backup_path(&path, 1);
        // 用户已有的原始备份（第一次迁移留下的最早原文）
        let earliest = r#"{"schema_version":1,"compile":{"timeout_secs":11,"engine":"xelatex"},"root_file":"最早的根文件.tex"}"#;
        std::fs::write(&backup, earliest).unwrap();
        // 现在的 settings.json 又是一份 v1（内容不同）
        std::fs::write(&path, V1_JSON).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded.schema_version, SCHEMA_VERSION, "仍应完成迁移");
        assert_eq!(loaded.compile.timeout_secs, 77);
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            earliest,
            "已有的 v1 备份是最早原文，不能被本次迁移覆盖"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// review E5 ①：**已有 `settings.json.v2.bak` 时同样不得覆盖**（v2 → v3 这一级）。
    ///
    /// v1 备份与 v2 备份是两份独立的原文（版本不同、命名不同），互不影响。
    #[tokio::test]
    async fn existing_v2_backup_is_not_overwritten() {
        let dir = temp_dir("bak-v2-keep");
        let path = dir.join("settings.json");
        let backup = backup_path(&path, 2);
        let earliest =
            r#"{"schema_version":2,"compile":{"timeout_secs":11},"tectonic":{"lib_form":false},"root_file":"最早的根文件.tex"}"#;
        std::fs::write(&backup, earliest).unwrap();
        std::fs::write(&path, V2_JSON_LIB_FALSE).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded.schema_version, 3, "仍应完成迁移");
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            earliest,
            "已有的 v2 备份是最早原文，不能被本次迁移覆盖"
        );
        assert!(!backup_path(&path, 1).exists(), "v2 → v3 不该顺手造 v1 备份");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// review E5 ②：**UTF-8 BOM** 的 v1 文件（Windows 记事本"UTF-8"另存默认带 BOM）。
    ///
    /// 修前：`serde_json` 见到 BOM 直接解析失败 ⇒ 静默重置为默认值、不留备份，
    /// 用户手写的 root_file / 超时全部丢失。修后：先剥 BOM 再解析（备份保留原始字节）。
    #[tokio::test]
    async fn bom_prefixed_v1_migrates_without_losing_settings() {
        let dir = temp_dir("bom");
        let path = dir.join("settings.json");
        let original = format!("\u{feff}{V1_JSON}");
        std::fs::write(&path, &original).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded.schema_version, SCHEMA_VERSION, "带 BOM 也必须能迁移");
        assert_eq!(loaded.compile.timeout_secs, 77, "用户设置不许被重置：{loaded:?}");
        assert_eq!(
            loaded.root_file.as_deref(),
            Some(Path::new("main.tex")),
            "root_file 覆盖不许丢"
        );
        assert_eq!(loaded.notices.len(), 2, "{:?}", loaded.notices);
        assert_eq!(loaded.notices[0].id, ENGINE_UNIFIED_NOTICE_ID);
        assert_eq!(loaded.notices[1].id, FORM_EMBEDDED_NOTICE_ID);
        // 备份保留**原始字节**（含 BOM）：排障要看的就是磁盘上原本的样子
        assert_eq!(std::fs::read_to_string(backup_path(&path, 1)).unwrap(), original);
        // 落盘文件是合法 v3（可以被严格解析，且不再带 BOM / 旧形态位）
        let persisted = std::fs::read_to_string(&path).unwrap();
        assert!(!persisted.starts_with('\u{feff}'), "落盘文件不该带 BOM");
        assert!(!persisted.contains("\"lib_form\""), "落盘后不应再有旧形态位：{persisted}");
        assert_eq!(serde_json::from_str::<Settings>(&persisted).unwrap().schema_version, 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// review E5 ②：真解析失败（旧枚举值 `mode: "watch"`）⇒ **先备份原文再回退默认**。
    ///
    /// 修前：静默重置默认、无备份 ⇒ 用户手写的 root_file 被覆盖且无从找回。
    /// 备份文件固定 `settings.json.corrupt.bak`，且**不覆盖已有**（同 ①）。
    #[tokio::test]
    async fn corrupt_settings_are_backed_up_before_reset() {
        let dir = temp_dir("corrupt");
        let path = dir.join("settings.json");
        let corrupt = r#"{"schema_version":1,"compile":{"mode":"watch","debounce_ms":400,"timeout_secs":77,"engine":"xelatex"},"root_file":"珍贵的根文件.tex"}"#;
        std::fs::write(&path, corrupt).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded, Settings::default(), "解析失败仍按既有语义回退默认");
        assert_eq!(
            std::fs::read_to_string(corrupt_backup_path(&path)).unwrap(),
            corrupt,
            "损坏原文必须留档（含 root_file）"
        );
        let rewritten: Settings = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
            .expect("回退后应落盘可解析的默认值");
        assert_eq!(rewritten, Settings::default());

        // 再损坏一次（内容不同）：已有 corrupt 备份不被覆盖
        let corrupt2 = r#"{"schema_version":1,"compile":{"mode":"watch"},"root_file":"另一份.tex"}"#;
        std::fs::write(&path, corrupt2).unwrap();
        let _ = s.load_global(&TokioFs).await;
        assert_eq!(
            std::fs::read_to_string(corrupt_backup_path(&path)).unwrap(),
            corrupt,
            "corrupt 备份同样保留最早那份"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 损坏的 **v2** 文件（带旧形态位 + 非法枚举值）：v3 迁移不改变损坏边界——先 `.corrupt.bak`
    /// 留档再回退默认；迁移备份（`.v2.bak`）不产生（文本都没解析成功，不能拿它当"原文"）。
    #[tokio::test]
    async fn corrupt_v2_settings_are_backed_up_before_reset() {
        let dir = temp_dir("corrupt-v2");
        let path = dir.join("settings.json");
        let corrupt = r#"{"schema_version":2,"compile":{"mode":"watch"},"tectonic":{"lib_form":false},"root_file":"珍贵的根文件.tex"}"#;
        std::fs::write(&path, corrupt).unwrap();
        let s = SettingsStorage::new(path.clone());

        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded, Settings::default(), "解析失败仍按既有语义回退默认");
        assert_eq!(
            std::fs::read_to_string(corrupt_backup_path(&path)).unwrap(),
            corrupt,
            "损坏原文必须留档"
        );
        assert!(!backup_path(&path, 2).exists(), "没解析成功就不该产生迁移备份");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// review E5 ③：**迁移落不了盘**（文件只读 / 权限不足）。
    ///
    /// 处置：迁移后的值在**内存**生效（配置不丢）、磁盘原文件保持 v1（用户配置不丢）、
    /// 但**不追加一次性提示**——落不了盘就每次启动都会重走迁移，提示会每次弹一次，纯骚扰。
    /// 失败本身走 `error!/warn!` 日志（可见），不靠 UI 提示。
    ///
    /// 这里用「`settings.json.tmp` 是个目录」让原子写的临时文件写不进去——跨平台可复现，
    /// 且正好打在 `atomic_write` 的真实失败点上。
    #[tokio::test]
    async fn unwritable_settings_keeps_notice_out_and_does_not_lose_config() {
        let dir = temp_dir("readonly");
        let path = dir.join("settings.json");
        std::fs::write(&path, V1_JSON).unwrap();
        // 原子写的临时文件路径被目录占住 → write 必失败（与只读文件的失败路径相同）
        std::fs::create_dir_all(path.with_extension("json.tmp")).unwrap();
        let s = SettingsStorage::new(path.clone());

        let first = s.load_global(&TokioFs).await;
        assert_eq!(first.schema_version, SCHEMA_VERSION, "迁移后的值要在内存生效");
        assert_eq!(first.compile.timeout_secs, 77, "配置不许丢：{first:?}");
        assert!(
            first.notices.is_empty(),
            "落不了盘就不该弹一次性提示（否则每次启动弹一次）：{:?}",
            first.notices
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            V1_JSON,
            "写不进去时磁盘原文件保持 v1（不丢用户配置）"
        );

        // 第二次启动：行为一致（不重复提示、不再覆盖备份）
        let second = s.load_global(&TokioFs).await;
        assert!(second.notices.is_empty(), "{:?}", second.notices);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), V1_JSON);
        assert_eq!(
            std::fs::read_to_string(backup_path(&path, 1)).unwrap(),
            V1_JSON,
            "备份保留 v1 原文，且不被第二次迁移覆盖"
        );
        assert!(
            !backup_path(&path, 2).exists(),
            "v1 一次升到 v3 只留一份原文备份"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 只读的 **v2** 文件（v3 步同一条失败路径）：内存按迁移后值生效、不弹提示、磁盘不动。
    #[tokio::test]
    async fn unwritable_v2_settings_keeps_notice_out() {
        let dir = temp_dir("readonly-v2");
        let path = dir.join("settings.json");
        std::fs::write(&path, V2_JSON_LIB_FALSE).unwrap();
        // 原子写的临时文件路径被目录占住 → write 必失败（跨平台可复现）
        std::fs::create_dir_all(path.with_extension("json.tmp")).unwrap();
        let s = SettingsStorage::new(path.clone());

        let first = s.load_global(&TokioFs).await;
        assert_eq!(first.schema_version, 3, "迁移后的值要在内存生效");
        assert_eq!(first.compile.timeout_secs, 120, "配置不许丢：{first:?}");
        assert!(
            first.notices.is_empty(),
            "落不了盘就不该弹一次性提示（否则每次启动弹一次）：{:?}",
            first.notices
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            V2_JSON_LIB_FALSE,
            "写不进去时磁盘原文件保持 v2"
        );
        // 备份仍留（它是迁移的证据，与能否落盘无关）
        assert_eq!(
            std::fs::read_to_string(backup_path(&path, 2)).unwrap(),
            V2_JSON_LIB_FALSE,
            "备份保留 v2 原文"
        );

        // 第二次启动：行为一致（不重复提示、不再覆盖备份）
        let second = s.load_global(&TokioFs).await;
        assert!(second.notices.is_empty(), "{:?}", second.notices);
        assert_eq!(
            std::fs::read_to_string(backup_path(&path, 2)).unwrap(),
            V2_JSON_LIB_FALSE
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// review E5 ③（Windows 真只读文件的同一行为，端到端形态）。
    ///
    /// 只在 Windows 断言：Unix 的 rename 由**目录**权限决定，只读目标文件仍可被原子替换，
    /// 造不出"写失败"。
    #[cfg(windows)]
    #[tokio::test]
    async fn read_only_settings_file_falls_back_without_nagging() {
        let dir = temp_dir("readonly-file");
        let path = dir.join("settings.json");
        std::fs::write(&path, V1_JSON).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms).unwrap();
        let s = SettingsStorage::new(path.clone());

        let first = s.load_global(&TokioFs).await;
        assert_eq!(first.compile.timeout_secs, 77, "只读也要按用户配置在内存生效");
        assert!(first.notices.is_empty(), "只读：不弹一次性提示：{:?}", first.notices);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), V1_JSON, "只读文件不被改写");

        let second = s.load_global(&TokioFs).await;
        assert!(second.notices.is_empty(), "第二次启动同样不弹：{:?}", second.notices);
        assert_eq!(std::fs::read_to_string(backup_path(&path, 1)).unwrap(), V1_JSON);

        // 收尾：恢复可写，否则 remove_dir_all 在 Windows 上删不掉
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 纯函数层面的迁移判定（watch 热更新复用同一份）：两级一起走、只留最早一级的备份名。
    #[test]
    fn migrate_global_value_is_idempotent_and_drops_legacy_keys() {
        let mut v: serde_json::Value = serde_json::from_str(V1_JSON).unwrap();
        let m = migrate_global_value(&mut v).expect("v1 应判定为需要迁移");
        assert_eq!(m.backup_from, 1, "v1 ⇒ 备份名 .v1.bak");
        assert_eq!(m.notices.len(), 2, "{:?}", m.notices);
        assert_eq!(m.notices[0].id, ENGINE_UNIFIED_NOTICE_ID);
        assert_eq!(m.notices[1].id, FORM_EMBEDDED_NOTICE_ID);
        assert_eq!(v.get("schema_version").and_then(|x| x.as_u64()), Some(3));
        assert!(v["compile"].get("engine").is_none(), "engine 键要删掉：{v}");
        assert!(v["tectonic"].get("lib_form").is_none(), "旧形态位要删掉：{v}");

        assert!(migrate_global_value(&mut v).is_none(), "已迁移的值再判一次应为 None");
    }

    /// 纯函数层面：v2 的两个形态位取值 → 提示矩阵与备份版本（`false` 才是子进程老用户）。
    #[test]
    fn migrate_global_value_v2_notice_matrix() {
        // 库内嵌档：只有"形态已固定"一条 info
        let mut v: serde_json::Value = serde_json::from_str(V2_JSON_LIB_TRUE).unwrap();
        let m = migrate_global_value(&mut v).expect("v2 应判定为需要迁移");
        assert_eq!(m.backup_from, 2, "v2 ⇒ 备份名 .v2.bak");
        assert_eq!(m.notices.len(), 1);
        assert_eq!(m.notices[0].id, FORM_EMBEDDED_NOTICE_ID);
        assert_eq!(m.notices[0].level, NoticeLevel::Info);
        assert_eq!(v["tectonic"].get("lib_form"), None, "旧形态位要删掉");

        // 子进程档：再加一条 warning（不静默降级）
        let mut v: serde_json::Value = serde_json::from_str(V2_JSON_LIB_FALSE).unwrap();
        let m = migrate_global_value(&mut v).expect("v2 应判定为需要迁移");
        assert_eq!(m.notices.len(), 2, "{:?}", m.notices);
        assert_eq!(m.notices[1].id, SUBPROCESS_FORM_REMOVED_NOTICE_ID);
        assert_eq!(m.notices[1].level, NoticeLevel::Warning);
        assert_eq!(m.notices[1].message, SUBPROCESS_FORM_REMOVED_NOTICE_MESSAGE);
        assert_eq!(v.get("schema_version").and_then(|x| x.as_u64()), Some(3));
        assert!(v["tectonic"].get("lib_form").is_none());

        // v3 且干净：None（幂等）
        let mut v: serde_json::Value = serde_json::from_str(V3_JSON).unwrap();
        assert!(migrate_global_value(&mut v).is_none(), "v3 干净文件不该判定为需要迁移");
    }

    // ---- 既有行为 ----

    #[tokio::test]
    async fn chinese_config_and_project_paths_round_trip() {
        // 模拟中文 Windows 用户名：app_config_dir 落在 `C:\Users\中文用户\AppData\...`，
        // 项目根也可能含中文。全局设置 + 项目覆盖都必须能原子读写。
        let base = std::env::temp_dir().join(format!("latteset-配置-{}", std::process::id()));
        let config_dir = base.join("用户配置");
        let project_root = base.join("项目").join("中文测试工程");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&project_root).unwrap();

        let s = SettingsStorage::new(config_dir.join("settings.json"));

        // 全局：写 → 读回一致（并验证原子写落盘）
        let mut custom = Settings::default();
        custom.compile.timeout_secs = 77;
        s.save_global(&custom).await;
        assert!(s.global_path().exists(), "中文配置目录应落盘 settings.json");
        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded.compile.timeout_secs, 77);

        // 项目覆盖：写 → 读回一致（中文项目根下的 .latteset/settings.json）
        let mut o = ProjectOverrides::default();
        o.root_file = Some("中文主文件.tex".into());
        s.save_overrides(&project_root, &o).await;
        let override_path = project_overrides_path(&project_root);
        assert!(override_path.exists(), "中文项目根应落盘 .latteset/settings.json");
        let loaded_o = s.load_overrides(&TokioFs, &project_root).await;
        assert_eq!(
            loaded_o.root_file.as_deref(),
            Some(Path::new("中文主文件.tex"))
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 旧项目覆盖里的 `compile.engine`：忽略它、保留同文件的合法覆盖、**不重写项目文件**。
    #[tokio::test]
    async fn load_overrides_ignores_legacy_engine_key() {
        let root = temp_dir("overrides-legacy");
        let path = project_overrides_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = r#"{"compile":{"timeout_secs":60,"engine":"lualatex"},"root_file":"main.tex"}"#;
        std::fs::write(&path, raw).unwrap();
        let s = SettingsStorage::new(root.join("settings.json"));

        let o = s.load_overrides(&TokioFs, &root).await;
        assert_eq!(o.compile.as_ref().unwrap().timeout_secs, Some(60), "合法覆盖要保留");
        assert_eq!(o.root_file.as_deref(), Some(Path::new("main.tex")));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            raw,
            "读覆盖不得重写用户项目文件"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn save_then_self_write_filter_consumes() {
        // 覆盖：写盘（原子写）→ 自写盘 hash 过滤消费一次 → 再次/不同内容为 false
        let dir = temp_dir("self-write");
        let path = dir.join("settings.json");
        let s = SettingsStorage::new(path.clone());
        s.save_global(&Settings::default()).await;
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(s.is_self_write(&path, &text), "首次应命中自写盘 hash");
        assert!(!s.is_self_write(&path, &text), "hash 应被消费一次");
        assert!(!s.is_self_write(&path, "other"), "不同内容不应命中");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn load_global_missing_returns_default_and_persists() {
        let dir = temp_dir("load-missing");
        let path = dir.join("settings.json");
        let s = SettingsStorage::new(path.clone());
        let loaded = s.load_global(&TokioFs).await;
        assert_eq!(loaded, Settings::default());
        assert!(path.exists(), "缺失时应落盘默认值");
        assert!(!backup_path(&path, 1).exists(), "全新装不该有 v1 备份");
        assert!(!backup_path(&path, 2).exists(), "全新装不该有 v2 备份");
        let _ = std::fs::remove_dir_all(&dir);
    }
