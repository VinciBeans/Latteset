//! 首启 format 预热子模块（T18：在线源零网络判定）。
//!
//! 自 [`super`]（`bundle.rs`）外移：在线源（`Default` / `http(s)` 显式源）的零网络预热决策
//! （`PrewarmPlan` / `prewarm_plan`）、缓存目录解析（`resolve_cache_dir`）、当前 bundle digest
//! （`current_bundle_digest`）与来源分类/提示文案（`classify` / `missing_package_hint` 等）。
//! 公共项经 `bundle.rs` 根 `pub use` 再导出，`crate::bundle::<item>` 与 `latteset_tectonic`
//! 的再导出路径保持不变；`classify` / `path_to_file_url` 因 `open_bundle` 跨模块使用设为 `pub(crate)`。

use super::{BundleSource, bundle_digest, default_bundle_url, open_bundle};
use std::path::{Path, PathBuf};

// ===================== 首启 format 预热：在线源的零网络判定（T18 修复） =====================
//
// 背景（阶段③ T18 缺陷）：`network-bundle` 特性打开时，上游 `detect_bundle` 对 http(s) 源
// **无条件**构造 `BundleCache`；缓存里没有记录时 `BundleCache::new` 会 `get_digest()` **联网**
// （本机实测 ~8s，还会建 `data/<hash>/` 目录）。启动预热必须避开这条路径。
//
// 缓存布局（上游 `tectonic_bundles-0.4.2/src/cache.rs`）：
// - `<cache>/hashes/<sanitize(url)>`：digest 文本（64 hex）；
// - `<cache>/hashes/<…>.lock`：上次检查时间（秒）；超过 7 天上游会重新联网刷新 digest；
// - `<cache>/data/<digest>/…`：按需下载/解包的文件。
// 这里只**读**这些标记：满足"hash 有 + lock 未过期 + data 非空"才算本地可用 ⇒ 只许读缓存预热。

/// 在线 bundle 缓存的有效期：与上游 `BundleCache::new` 一致（`Duration::days(7)`）。
const ONLINE_CACHE_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// 首启 format 预热的**计划**（纯决策；不产生任何磁盘写）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrewarmPlan {
    /// 不预热（没有本地 bundle / 在线 bundle 的本地缓存不可用）。
    Skip,
    /// 预热；`only_cached` = 打开 bundle 时**只许读缓存**（在线源为 `true`）。
    Prewarm { only_cached: bool },
}

/// 在线源解析出**传给上游 `detect_bundle` 的那个 URL**；本地源/`None` 返回 `None`。
///
/// 必须与 `open_bundle` 实际传入的字符串**完全一致**：缓存键是上游 `sanitize(location)`，
/// 而 location 就是 URL 原文；`Default` 用 [`crate::bundle::default_bundle_url`]。
fn online_bundle_url(source: &BundleSource) -> Option<String> {
    match source {
        BundleSource::Default => Some(default_bundle_url()),
        BundleSource::Explicit(s) => {
            let is_online = {
                let t = s.trim_start().to_ascii_lowercase();
                t.starts_with("http://") || t.starts_with("https://")
            };
            is_online.then(|| s.clone())
        }
        BundleSource::Shipped(_) | BundleSource::None => None,
    }
}

/// 在线 bundle 的本地缓存是否**可用且未过期**（**零网络、零写**：只读 `hashes/` 与 `data/`）。
///
/// 判据见 [`online_bundle_cached_digest`]：拿得到 digest 即 ready。
pub fn online_bundle_cache_ready(cache_dir: &Path, url: &str) -> bool {
    online_bundle_cached_digest(cache_dir, url).is_some()
}

/// 在线 bundle 本地缓存里的 digest（**只读、零网络、零写**；拿不到 ⇒ `None`）。
///
/// 判据与上游 `BundleCache::new` 的读法一致：hash 文件是 64 位 hex digest；`.lock` 是检查时间
/// （秒）且距今 ≤ 7 天；`data/<digest>/` 存在且非空。任何一项不满足 ⇒ `None`。
pub fn online_bundle_cached_digest(cache_dir: &Path, url: &str) -> Option<String> {
    let location = tectonic_io_base::app_dirs::sanitize(url);
    let hash_file = cache_dir.join("hashes").join(&location);
    let raw = std::fs::read_to_string(&hash_file).ok()?;
    let digest = raw.trim();
    if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let lock_file = hash_file.with_extension("lock");
    let checked_at = std::fs::read_to_string(&lock_file)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now.saturating_sub(checked_at) > ONLINE_CACHE_TTL_SECS {
        return None;
    }
    let data_dir = cache_dir.join("data").join(digest);
    let data_present = data_dir.is_dir()
        && std::fs::read_dir(&data_dir).map(|mut it| it.next().is_some()).unwrap_or(false);
    data_present.then(|| digest.to_ascii_lowercase())
}

/// 缓存目录的**唯一解析口径**（runner / 首启预热 / 缓存 GC 共用，T22 B3）：
/// **显式设置 > `LATTESET_TECTONIC_CACHE` > 宿主默认（`app_cache_dir`）**。
///
/// 放在本 crate 而不是外壳：三处调用点各写一遍曾导致 GUI 的 GC 用了 `app_cache_dir()`
/// 而 runner/预热用设置值 ⇒ 用户自定义 `cache_dir` 时 GC 清不到（反之还可能清错）。
pub fn resolve_cache_dir(
    explicit: Option<PathBuf>,
    env: Option<PathBuf>,
    host_default: Option<PathBuf>,
) -> Option<PathBuf> {
    explicit.or(env).or(host_default)
}

/// 当前**实际会用的** bundle digest（缓存 GC 用：保护"目标 bundle"的缓存，T22 B3）。
///
/// - 本地源（随包精简集 / 本地目录 / 本地文件）：`open_bundle` + `bundle_digest`（**纯本地读**）；
/// - 在线源（`Default` / `http(s)` 显式源）：只读本地缓存标记（[`online_bundle_cached_digest`]），
///   **零网络**；缓存不可用 ⇒ `None`；
/// - `None` / bundle 缺失或损坏 / 取不到 digest ⇒ `None`。
///
/// 调用方（GC）在 `None` 时**不得清理缓存**（解析不出当前 bundle 就保守不动，避免误删）。
pub fn current_bundle_digest(source: &BundleSource, cache_dir: &Path) -> Option<String> {
    if let Some(url) = online_bundle_url(source) {
        return online_bundle_cached_digest(cache_dir, &url);
    }
    match source {
        BundleSource::None => None,
        _ => {
            let mut bundle = open_bundle(source, false, Some(cache_dir.to_path_buf())).ok().flatten()?;
            bundle_digest(&mut *bundle).ok()
        }
    }
}

/// 首启 format 预热的决策（纯函数；只读磁盘、不写不联网）。
///
/// - 本地源（随包精简集 / 本地目录 / 本地文件）⇒ 主动预热（`only_cached=false`）；
/// - 在线源（[`crate::bundle::BundleSource::Default`] / `http(s)` 显式源）⇒ **只有本地缓存可用且未过期**才预热，
///   且只许读缓存（`only_cached=true`，启动期不联网）；
/// - [`crate::bundle::BundleSource::None`] / 在线源冷缓存 ⇒ [`PrewarmPlan::Skip`]。
pub fn prewarm_plan(source: &BundleSource, cache_dir: &Path) -> PrewarmPlan {
    if let Some(url) = online_bundle_url(source) {
        return if online_bundle_cache_ready(cache_dir, &url) {
            PrewarmPlan::Prewarm { only_cached: true }
        } else {
            PrewarmPlan::Skip
        };
    }
    match source {
        BundleSource::None => PrewarmPlan::Skip,
        _ => PrewarmPlan::Prewarm { only_cached: false },
    }
}

/// 默认（网络兜底）bundle 打不开时的**可行动出路**（阶段② D2：默认 bundle = 联网取包，
/// 它是产品默认路径，失败时必须指向用户能操作的地方，不能只说"打开失败"）。
///
/// 三条出口：设置面板「引擎 → 宏包集来源」、环境变量、以及"本地目录需自带 SHA256SUM"的格式要求
/// （设置面板可直接填 `E:\…`；环境变量/命令行要写 `file:///…` 或相对路径，见 [`classify`]）。
pub const DEFAULT_BUNDLE_HINT: &str =
    "在线完整宏包集需要联网获取：① 检查网络/代理；② 或改用本地目录宏包集 —— 在「设置 → 引擎 → \
     宏包集来源」选「本地目录宏包集」并填文件夹路径（E:\\bundles\\tex、E:/bundles/tex 或相对路径都可以；\
     路径含空格、中文也支持；目录需自带 SHA256SUM）。命令行用户另可用环境变量 \
     LATTESET_TECTONIC_BUNDLE=<相对路径 或 file:///绝对路径>。";

/// 随安装包分发的内置精简宏包集缺失/损坏时的**可行动出路**（ADR-0016 决策 2：不静默回退）。
///
/// 三档语义（与 ADR-0016 候选 A 一致）：
/// - 产品默认 = 内置精简集（离线可用，覆盖代表性文档集）；
/// - 在线完整 bundle = 用户**显式**选择（联网；覆盖全部 TeX Live 常用包）；
/// - 本地目录宏包集 = 用户/内网自备（需自带 SHA256SUM）。
pub const SHIPPED_BUNDLE_HINT: &str =
    "内置精简宏包集（安装包自带）缺失或损坏：① 重新安装或修复安装 Latteset；\
     ② 或在「设置 → 引擎 → 宏包集来源」显式选「在线完整宏包集」（需联网，覆盖更全）\
     或「本地目录宏包集」（自备，需自带 SHA256SUM）。不会自动切换到在线宏包集，需要你在设置里显式选择。";

/// 缺宏包/文件的**产品级补包出路**（内置精简集只覆盖代表性文档集，不是完整 TeX Live）。
///
/// 放在本 crate：这是"bundle 来源语义"的一部分；core 诊断只负责认错，产品出路由包里的话术给。
/// 调用方（GUI/server）把它接到缺包诊断的 hint 上，不新造一套检测。
pub fn missing_package_hint(missing: &str) -> String {
    format!(
        "Latteset 随包的是内置精简宏包集（覆盖常用文档集），不是完整 TeX Live ⇒ 缺 {missing} 时：\
         ① 在「设置 → 引擎 → 宏包集来源」切到「在线完整宏包集」（需联网）后重新编译；\
         ② 或把该宏包补进本地目录宏包集（目录需自带 SHA256SUM，改完把来源指到它）；\
         ③ 若是模板自带文件，确认「打开项目」选的是模板根目录。"
    )
}


/// 分类失败文案（三类，方案 §5.6 LB-5 / §9 F2b/F2c）。
pub(crate) fn classify(source: &str) -> Option<String> {
    // 网络源 + 本构建没开 `network-bundle` ⇒ 必然失败，且上游的报错不会点出"特性没开"。
    // 这类必须先说清楚，否则用户看到的是"bundle 打开失败"而不知道要配本地 bundle。
    #[cfg(not(feature = "network-bundle"))]
    if source.starts_with("https://") || source.starts_with("http://") {
        return Some(format!(
            "宏包集来源 {source} 是网络地址，但此版本不支持在线宏包集 ⇒ 请改用本地目录宏包集：\
             在「设置 → 引擎 → 宏包集来源」把来源设为「本地目录宏包集」（需自带 SHA256SUM），\
             或设置环境变量 {}=<相对路径 或 file:///绝对路径>",
            crate::BUNDLE_ENV
        ));
    }
    // `file://` 本地源：先做我们的三类前置检查（上游对这三类给同一句话）。
    let path = source.strip_prefix("file:///").or_else(|| source.strip_prefix("file://"));
    let is_abs_windows = source.len() > 2 && source.as_bytes().get(1) == Some(&b':');
    if is_abs_windows && !source.starts_with("file://") {
        return Some(format!(
            "宏包集来源 {source} 是绝对 Windows 路径：在设置面板里直接填文件夹路径即可（应用会自动转换）；\
             作为环境变量或命令行参数使用时请写成 file:///{}（正斜杠）或相对路径",
            source.replace('\\', "/")
        ));
    }
    let path = path.map(PathBuf::from).or_else(|| {
        let p = Path::new(source);
        (!source.contains("://")).then(|| p.to_path_buf())
    })?;
    if !path.exists() {
        return Some(format!("宏包集路径不存在：{}（请确认目录/文件已就位）", path.display()));
    }
    if path.is_dir() {
        let entries = std::fs::read_dir(&path).ok()?.count();
        if entries == 0 {
            return Some(format!(
                "本地目录宏包集是空的：{}（请放入宏包文件与 SHA256SUM）",
                path.display()
            ));
        }
        if !path.join("SHA256SUM").is_file() {
            return Some(format!(
                "本地目录宏包集缺少 SHA256SUM 文件：{}（目录形态必须自带 SHA256SUM）",
                path.display()
            ));
        }
    }
    None
}

/// 本地路径 → 上游 `detect_bundle` 认的 `file:///…` 形态（绝对 Windows 路径直写会被当 URL scheme，
/// 见 [`classify`] 的第 1 条坑）。
///
/// ⚠ **必须剥 Windows verbatim 前缀**：`std::fs::canonicalize` / Tauri 资源解析常给出
/// `\\?\E:\…`（长路径形式）。直接替换分隔符会得到 `file:////?/E:/…`，上游 `Url::to_file_path()`
/// 把它当"带 `?` 的 host 段"解析失败（release GUI 实测：随包 bundle 打不开 ⇒ 首编整体不可用，
/// `failed to parse local path`）。
pub(crate) fn path_to_file_url(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s.starts_with("file://") {
        s.into_owned()
    } else {
        file_url_from_local(&s)
    }
}

/// 本地路径**字符串** → `file://` URL（纯函数，跨平台可测；输入按 Windows 反斜杠/Unix 斜杠都处理）。
///
/// 三类前缀都要处理：
/// - `\\?\E:\…`（verbatim + 盘符）→ `file:///E:/…`；
/// - `\\?\UNC\server\share\…`（verbatim + UNC）→ `file://server/share/…`；
/// - `\\.\E:\…`（设备前缀）→ `file:///E:/…`；
/// 普通盘符路径、Unix 绝对路径、普通 UNC（`\\server\share`）与非 Windows 分支行为不变。
fn file_url_from_local(raw: &str) -> String {
    let s = raw.replace('\\', "/");
    if s.starts_with("file://") {
        return s;
    }
    let strip_prefix_ci = |prefix: &str| -> Option<&str> {
        (s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix))
            .then(|| &s[prefix.len()..])
    };
    // verbatim UNC 要保留"服务器/共享"两段（`//server/share/…`），其余前缀剥掉后得到盘符路径。
    let body = if let Some(rest) = strip_prefix_ci("//?/unc/") {
        format!("//{rest}")
    } else if let Some(rest) = strip_prefix_ci("//?/") {
        rest.to_owned()
    } else if let Some(rest) = strip_prefix_ci("//./") {
        rest.to_owned()
    } else {
        s
    };
    if body.starts_with("//") {
        // UNC（含剥掉 verbatim 后的）：`file:` + `//server/share/…` ⇒ `file://server/share/…`
        format!("file:{body}")
    } else if body.starts_with('/') {
        format!("file://{body}")
    } else {
        format!("file:///{body}")
    }
}
