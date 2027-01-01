//! 设置存储的 v1 → v2 → v3 迁移判定与备份路径助手（自 [`super`]（`storage.rs`）逐字外移）。
//!
//! [`migrate_global_value`] 与备份路径助手是纯函数 / 数据 struct，不依赖 `SettingsStorage`
//! 状态；经 `storage.rs` 的 `pub use` 再导出，公共路径 `crate::storage::migrate_global_value`
//! 等保持不变（ADR-0015）。

use latteset_core::settings::{
    Notice, NoticeLevel, ENGINE_UNIFIED_NOTICE_ID, ENGINE_UNIFIED_NOTICE_MESSAGE,
    FORM_EMBEDDED_NOTICE_ID, FORM_EMBEDDED_NOTICE_MESSAGE, SCHEMA_VERSION,
    SUBPROCESS_FORM_REMOVED_NOTICE_ID, SUBPROCESS_FORM_REMOVED_NOTICE_MESSAGE,
};
use std::path::{Path, PathBuf};

/// v1 → v2 的版本门槛（v2 步只处理 `version < 2` 或残留 `compile.engine`）。
const V2: u32 = 2;

/// 一次迁移的结果：要追加的一次性提示 + 迁移源版本（决定备份名）。
///
/// 为什么需要多条提示：v2 → v3 有两条（形态固定的通用告知 + 子进程旧用户的专属警告），
/// 而一次迁移只落一次盘，所以提示必须成批返回。`backup_from` 取**最早一级**的源版本：
/// v1 文件一次升到 v3 时留的是那份 v1 原文（`.v1.bak`），不会凭空生出一份 `.v2.bak`。
#[derive(Debug)]
pub struct Migration {
    /// 要追加的提示（调用方按 `id` 去重后落盘）。
    pub notices: Vec<Notice>,
    /// 迁移源版本：`settings.json` → `settings.json.v{from}.bak`。
    pub backup_from: u32,
}

/// v1 → v2 → v3 迁移判定（ADR-0015）：**原地**改写 JSON，返回要追加的一次性提示与备份版本。
///
/// 两级判据（任一即迁移，可同时触发）：
/// - **v1 → v2**：`schema_version < 2`，或还存在 `compile.engine` 键；
/// - **v2 → v3**：`schema_version < 3`，或还存在 `tectonic` 的旧形态位键。
///
/// 迁移动作：版本写成 3、删掉 `compile.engine`、删掉旧形态位（旧值**静默忽略**，不作为错误
/// ——ADR-0015 第 3 条）。v3 提示：`form-embedded-v3`（info，恒加）+ `subprocess-form-removed-v3`
/// （warning，仅当旧形态位显式为"子进程档"= `false`——那是唯一可能依赖"引擎调本机 biber"的人，
/// ADR-0015 第 4 条不静默降级）。
///
/// **幂等**：版本已是 3 且没有旧键时返回 `None`，一个字节都不改。
///
/// 为什么是 `pub`：`watch.rs` 的热更新解析路径也要走同一份判定。两处各写一份会漂移——一处迁移、
/// 一处不迁移 ⇒ 用户手改 `settings.json` 后提示又冒出来，或者版本永远停在旧值。
pub fn migrate_global_value(value: &mut serde_json::Value) -> Option<Migration> {
    let version = value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32;
    let has_legacy_engine = value
        .get("compile")
        .and_then(|c| c.get("engine"))
        .is_some();
    let legacy_form = value
        .get("tectonic")
        .and_then(|t| t.get("lib_form"))
        .and_then(serde_json::Value::as_bool);

    let needs_v2 = version < V2 || has_legacy_engine;
    let needs_v3 = version < SCHEMA_VERSION || legacy_form.is_some();
    if !needs_v2 && !needs_v3 {
        return None;
    }

    let mut notices = Vec::new();
    if needs_v2 {
        notices.push(Notice {
            id: ENGINE_UNIFIED_NOTICE_ID.to_owned(),
            level: NoticeLevel::Info,
            message: ENGINE_UNIFIED_NOTICE_MESSAGE.to_owned(),
        });
    }
    if needs_v3 {
        notices.push(Notice {
            id: FORM_EMBEDDED_NOTICE_ID.to_owned(),
            level: NoticeLevel::Info,
            message: FORM_EMBEDDED_NOTICE_MESSAGE.to_owned(),
        });
        if legacy_form == Some(false) {
            notices.push(Notice {
                id: SUBPROCESS_FORM_REMOVED_NOTICE_ID.to_owned(),
                level: NoticeLevel::Warning,
                message: SUBPROCESS_FORM_REMOVED_NOTICE_MESSAGE.to_owned(),
            });
        }
    }

    // 备份名取**最早一级**的源版本：v1 一次升到 v3 也只留一份 v1 原文
    // （缺版本号的极老文件按 v1 处理，与既有口径一致）。
    let backup_from = if needs_v2 { version.max(1) } else { version };

    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "schema_version".to_owned(),
            serde_json::Value::from(SCHEMA_VERSION),
        );
        if let Some(compile) = obj.get_mut("compile").and_then(serde_json::Value::as_object_mut) {
            compile.remove("engine");
        }
        if let Some(tectonic) = obj.get_mut("tectonic").and_then(serde_json::Value::as_object_mut) {
            tectonic.remove("lib_form");
        }
    }
    Some(Migration { notices, backup_from })
}

/// 迁移原文备份路径：`settings.json` → `settings.json.v{from_version}.bak`。
///
/// 按**迁移源版本**命名：v1 原文留 `.v1.bak`、v2 原文留 `.v2.bak`（契约的一部分，排障要看
/// "升级前是什么"）。同一文件逐级迁移只留最早那份原文——它就是升级前的磁盘形态。
pub fn backup_path(global_path: &Path, from_version: u32) -> PathBuf {
    global_path.with_extension(format!("json.v{from_version}.bak"))
}

/// 解析失败（文件损坏）时的原文备份路径：`settings.json` → `settings.json.corrupt.bak`。
pub fn corrupt_backup_path(global_path: &Path) -> PathBuf {
    global_path.with_extension("json.corrupt.bak")
}
