//! 设置存储（modules.md §6）：全局 settings.json + 项目 .latteset/settings.json。
//!
//! - 原子写：临时文件 + rename（防崩溃截断）；
//! - 自写盘过滤：写入时记录内容 hash，watch 事件比对后消费（设计决策 D6）；
//! - **v1 → v2 → v3 迁移**（ADR-0015）：旧文件读入时**逐级**改写并如实告知——
//!   * v1 → v2：`compile.engine` 不再有对应字段（旧值忽略）；
//!   * v2 → v3（ADR-0015 决策 2）：形态收成内嵌唯一，`tectonic` 里的形态位被删除。
//!   原文按**迁移源版本**留备份（`settings.json.v1.bak` / `.v2.bak`，已有不覆盖），
//!   v3 追加一次性提示（见 [`migrate_global_value`]）。

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use latteset_core::project::FileSystem;
use latteset_core::settings::{
    merge, sanitize_overrides, validate, ProjectOverrides, SCHEMA_VERSION, Settings,
};
use tracing::{error, info, warn};

mod migrate;
pub use migrate::{backup_path, corrupt_backup_path, migrate_global_value, Migration};

pub struct SettingsStorage {
    /// 全局设置文件路径（app_config_dir/settings.json）。
    global_path: PathBuf,
    /// 最近一次写入的内容 hash（自写盘过滤，D6）。
    last_write: Mutex<HashMap<PathBuf, u64>>,
}
impl SettingsStorage {
    pub fn new(global_path: PathBuf) -> Self {
        // 启动时唯一需要检查的地方：已删除的环境变量（`LATTESET_TEX_ENGINES` /
        // `LATTESET_TECTONIC_LIB`）。放在这里是因为 `SettingsStorage::new` 在两个入口的装配期
        // 都会走到，而 infra 没有更早的启动钩子。
        crate::warn_removed_env_overrides();
        Self {
            global_path,
            last_write: Mutex::new(HashMap::new()),
        }
    }

    pub fn global_path(&self) -> &Path {
        &self.global_path
    }

    fn hash(content: &str) -> u64 {
        let mut h = DefaultHasher::new();
        content.hash(&mut h);
        h.finish()
    }

    /// 读取全局设置；缺失 → 默认值并落盘；损坏 → **先备份原文**再回退默认值
    /// （错误记录，不阻塞启动）；解析成功但范围非法（如手工/陈旧 timeout_secs=1）→ 回退默认，
    /// 避免越界值被直接使用。
    ///
    /// v1 → v2 → v3 的迁移在 [`Self::parse_global`] 里完成（含备份与落盘）。
    pub async fn load_global(&self, fs: &dyn FileSystem) -> Settings {
        let text = match fs.read_to_string(&self.global_path).await {
            Ok(t) => t,
            Err(_) => {
                let d = Settings::default();
                self.save_global(&d).await;
                return d;
            }
        };
        match self.parse_global(&text).await {
            Ok(s) if validate(&s).is_ok() => s,
            Ok(_) => {
                error!("全局设置范围非法，使用默认值");
                let d = Settings::default();
                self.save_global(&d).await;
                d
            }
            Err(e) => {
                error!("全局设置损坏，使用默认值：{e}");
                // 回退默认前把原文留一份（review E5 ②）：不备份就等于把用户手写的设置
                // （root_file、超时等）连同损坏一起静默丢掉。已有备份则不覆盖。
                self.backup_corrupt().await;
                let d = Settings::default();
                self.save_global(&d).await;
                d
            }
        }
    }

    /// 解析全局设置文本，需要时执行 v1 → v2 → v3 迁移（备份原文 + 落盘 + 追加一次性提示）。
    ///
    /// `Err` = 文本不可解析（调用方决定回退默认 / watch 重试）。
    /// 抽成方法是为了让 `load_global`（启动）与 `watch`（热更新）共用同一条迁移路径。
    ///
    /// 三个边界（review E5）：
    /// - **BOM**：Windows 记事本"UTF-8"另存默认带 BOM，直接 `serde_json` 会解析失败 ⇒
    ///   先把 BOM 剥掉再解析（剥的是文本副本，落盘/备份不受影响）。
    /// - **已有备份不覆盖**：迁移可能被走两次（只读文件、崩溃回滚），无条件 `copy` 会把**最早那份
    ///   原始备份**换成本次（可能已被别的工具改过的）内容 ⇒ 最早原文永久丢失。备份名按迁移源版本
    ///   分开（`.v1.bak` / `.v2.bak`），各自"已有不覆盖"。
    /// - **写盘失败**（文件只读/权限）：仍按迁移后的值在内存生效（配置不丢），但**不追加一次性
    ///   提示**——落不了盘 ⇒ 下次启动还会重新迁移，提示就会每次启动弹一次，纯骚扰；
    ///   只打一条 `warn`（可见、每次启动一条，不刷屏）。
    pub async fn parse_global(&self, text: &str) -> Result<Settings, String> {
        // 剥 BOM（`U+FEFF`）：只影响解析视角，不影响备份/落盘的原始字节
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("解析失败：{e}"))?;
        let migration = migrate_global_value(&mut value);
        let mut settings: Settings =
            serde_json::from_value(value).map_err(|e| format!("解析失败：{e}"))?;

        let Some(migration) = migration else {
            return Ok(settings);
        };

        // 迁移后的落盘对象：当前版本 + 一次性提示（按 id 去重，别因重复迁移堆多条）。
        settings.schema_version = SCHEMA_VERSION;
        let mut added_ids = Vec::new();
        for notice in migration.notices {
            if settings.notices.iter().any(|n| n.id == notice.id) {
                continue;
            }
            added_ids.push(notice.id.clone());
            settings.notices.push(notice);
        }
        // 原文件复制一份：用户/排障要能看到"升级前是什么"。失败只警告，不阻塞启动。
        self.backup_migrated(migration.backup_from).await;
        warn!(
            path = %self.global_path.display(),
            backup_from = migration.backup_from,
            "全局设置已迁移到 v{SCHEMA_VERSION}：旧引擎/形态字段已删除，原值被忽略（ADR-0015）"
        );
        let persisted = self.save_global(&settings).await;
        if !persisted {
            // 迁移落不了盘 ⇒ 下轮启动会重走迁移；此时把**本次新增**的提示收回，避免每次启动弹一次。
            // 设置本身不丢：本次会话按迁移后的值生效（旧字段已忽略），磁盘原文件保持原样。
            // 只收本次新增的：文件里原本就有的提示（用户还没 dismiss 的旧提示）不能被连带清掉。
            settings.notices.retain(|n| !added_ids.contains(&n.id));
            warn!(
                path = %self.global_path.display(),
                "全局设置迁移无法落盘（文件只读或权限不足）：本次按迁移后的值在内存生效，磁盘仍是旧版本；\
                 不追加一次性提示以免每次启动重复弹出"
            );
        }
        Ok(settings)
    }

    /// 迁移原文备份（**已有则不覆盖**，review E5 ①）。
    async fn backup_migrated(&self, from_version: u32) {
        let backup = backup_path(&self.global_path, from_version);
        if backup.exists() {
            info!(
                path = %backup.display(),
                "v{from_version} 迁移备份已存在，保留最早那份（不覆盖）"
            );
            return;
        }
        match tokio::fs::copy(&self.global_path, &backup).await {
            Ok(_) => info!(path = %backup.display(), "已备份 v{from_version} 全局设置"),
            Err(e) => warn!(
                path = %backup.display(),
                "备份 v{from_version} 全局设置失败（迁移继续）：{e}"
            ),
        }
    }

    /// 损坏原文备份（**已有则不覆盖**，review E5 ②）。
    async fn backup_corrupt(&self) {
        let backup = corrupt_backup_path(&self.global_path);
        if backup.exists() {
            warn!(path = %backup.display(), "损坏设置的备份已存在，保留最早那份（不覆盖）");
            return;
        }
        match tokio::fs::copy(&self.global_path, &backup).await {
            Ok(_) => warn!(
                path = %backup.display(),
                "全局设置无法解析，已把原文备份为该文件后回退默认值"
            ),
            Err(e) => warn!(path = %backup.display(), "备份损坏的全局设置失败：{e}"),
        }
    }

    /// 原子写全局设置，并记录内容 hash 供自写盘过滤。
    ///
    /// 返回**是否真的落盘**：调用方（迁移路径）据此决定要不要把一次性提示留在内存里
    /// （写不进去就别提示，见 [`Self::parse_global`]）。
    pub async fn save_global(&self, s: &Settings) -> bool {
        let text = match serde_json::to_string_pretty(s) {
            Ok(t) => t,
            Err(e) => {
                error!("全局设置序列化失败：{e}");
                return false;
            }
        };
        let hash = Self::hash(&text);
        if let Err(e) = atomic_write(&self.global_path, &text).await {
            error!(
                path = %self.global_path.display(),
                "全局设置写盘失败（文件可能只读/权限不足）：{e}"
            );
            return false;
        }
        self.last_write
            .lock()
            .unwrap()
            .insert(self.global_path.clone(), hash);
        true
    }

    /// 读取项目覆盖；缺失 → 空覆盖（全继承全局）；损坏 → 忽略覆盖；
    /// 个别字段非法（越界/.. root_file）→ 逐字段清除（sanitize），保留其它合法覆盖（避免连带丢弃）。
    ///
    /// 旧项目文件里的 `compile.engine` **被忽略即可**：不报错、也**不重写用户项目文件**
    /// （只打一条 info，让排障知道这个键已失效）。
    pub async fn load_overrides(&self, fs: &dyn FileSystem, project_root: &Path) -> ProjectOverrides {
        let path = project_overrides_path(project_root);
        match fs.read_to_string(&path).await {
            Ok(text) => {
                if has_legacy_engine_key(&text) {
                    info!(
                        path = %path.display(),
                        "项目设置里的 `compile.engine` 已废弃（引擎已统一为 Tectonic），忽略该键；不重写项目文件"
                    );
                }
                match serde_json::from_str::<ProjectOverrides>(&text) {
                    Ok(mut o) => {
                        sanitize_overrides(&mut o);
                        o
                    }
                    Err(e) => {
                        error!("项目设置损坏，忽略覆盖：{e}");
                        ProjectOverrides::default()
                    }
                }
            }
            Err(_) => ProjectOverrides::default(),
        }
    }

    /// 原子写项目覆盖 + 记录 hash。
    pub async fn save_overrides(&self, project_root: &Path, o: &ProjectOverrides) {
        let path = project_overrides_path(project_root);
        let text = match serde_json::to_string_pretty(o) {
            Ok(t) => t,
            Err(e) => {
                error!("项目设置序列化失败：{e}");
                return;
            }
        };
        let hash = Self::hash(&text);
        if let Err(e) = atomic_write(&path, &text).await {
            error!("项目设置写盘失败：{e}");
            return;
        }
        self.last_write.lock().unwrap().insert(path, hash);
    }

    /// 自写盘过滤（D6）：watch 事件到达时，若内容 hash 与上次写入一致则消费并跳过。
    pub fn is_self_write(&self, path: &Path, content: &str) -> bool {
        let mut map = self.last_write.lock().unwrap();
        let expected = map.remove(path);
        match expected {
            Some(h) => h == Self::hash(content),
            None => false,
        }
    }

    /// 计算有效设置：全局 + 项目覆盖（modules.md §6 merge）。
    pub fn effective(global: &Settings, overrides: &ProjectOverrides) -> Settings {
        merge(global, overrides)
    }
}

/// 项目覆盖文件路径（.latteset/settings.json）。
pub fn project_overrides_path(project_root: &Path) -> PathBuf {
    project_root.join(".latteset").join("settings.json")
}

/// 文本里是否还有已废弃的 `compile.engine` 键（只用于打一条 info，不影响解析）。
fn has_legacy_engine_key(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("compile").and_then(|c| c.get("engine")).cloned())
        .is_some()
}

/// 原子写：临时文件 + rename（防崩溃截断；modules.md §6）。
/// 原子写是基础设施层的专属原语（create_dir_all + rename 组合）：core 的 FileSystem::write
/// 是给上层命令面用的通用写路径，不含"临时文件 + rename"语义，故在此独立实现。
async fn atomic_write(path: &Path, content: &str) -> std::io::Result<()> {
    // 父目录可能不存在（如项目覆盖 .latteset/）：先创建，否则 write 直接失败，
    // 覆盖只留在内存（重启即丢），表现为“设置/清除不持久”。
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = path.with_extension("json.tmp");
    tokio::fs::write(&tmp, content).await?;
    tokio::fs::rename(&tmp, path).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
