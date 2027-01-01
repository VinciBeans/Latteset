//! bundle 源解析与分类失败文案（方案 §3.4 第 2 步、§5.6 的 LB-1..LB-5）。
//!
//! 上游口径：`tectonic_bundles::detect_bundle(source, only_cached, custom_cache_dir)`
//! （`crates/bundles/src/lib.rs:234-288`，CLI 用同一个函数 `src/bin/tectonic/compile.rs:193`）。
//! 三条实测坑（t5 §3.2，由本模块在调用**之前**补上分类文案）：
//! 1. **绝对 Windows 路径会被当成 URL scheme**：`E:\...` 判不出来 ⇒ 必须 `file:///E:/...`
//!    或**相对路径**（`docs/archive/tectonic-library-plan.md` §5.6 LB-4）；
//! 2. **空目录 bundle 静默 open 成功但 0 文件** ⇒ 必须自己判空；
//! 3. 路径不存在 / 空目录 / 非 bundle，上游**同一句**错误 ⇒ 我们按三类给不同文案（LB-5 / F2b/F2c）。

use std::path::{Path, PathBuf};

use tectonic_bundles::{Bundle, detect_bundle};

/// 本 crate 钉定的 format 版本号（= 上游 `FORMAT_SERIAL`）。
///
/// 证据：本机实测默认缓存里是 `...-latex-33.fmt`（`formats/6ffe0558…-latex-33.fmt`），
/// 与 `src/io/format_cache.rs:53-61` 的命名口径一致；上游 `tectonic` 0.17.0 的
/// `FORMAT_SERIAL` 同值。它只用于 [`default_bundle_url`] 的兜底地址拼装。
pub const FORMAT_SERIAL: u32 = 33;

/// bundle 来源（与上游 `-b <url|path>` 同口径，方案 §5.6）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundleSource {
    /// 兜底默认 bundle（`{prefix}/default_bundle_v{FORMAT_SERIAL}.tar`，上游 `lib.rs:301-330`）。
    Default,
    /// 显式来源：URL（`https://…` / `file:///…`）或相对路径。
    Explicit(String),
    /// **随安装包分发的内置精简宏包集**（ADR-0016 候选 A：`<资源目录>/tectonic-bundle.zip`）。
    ///
    /// 与 [`BundleSource::Default`] 的区别是**默认语义**：GUI 装配点把"设置未填"解析成这个来源
    /// （产品默认 = 离线可用的内置集）；`Default`（在线完整 bundle）只在用户**显式**选择或
    /// headless（无资源目录）时出现。内置集缺失/损坏时**不得**静默改用网络（ADR-0016 决策 2）：
    /// 由 [`SHIPPED_BUNDLE_HINT`] 给"修复安装 / 显式切在线"的可操作文案。
    Shipped(PathBuf),
    /// 不要 bundle（只测引擎路径/反例用）。
    None,
}

impl Default for BundleSource {
    fn default() -> Self {
        BundleSource::Default
    }
}

/// 兜底 bundle 地址（与上游同一函数，避免我们手抄 URL）。
pub fn default_bundle_url() -> String {
    tectonic_bundles::get_fallback_bundle_url(FORMAT_SERIAL)
}

/// bundle 来源的完整优先级（ADR-0016 候选 A；纯函数，GUI 装配点每趟编译调一次）：
///
/// **显式设置 > 环境变量 > 随包内置精简集 > 在线兜底**
///
/// - `explicit`：设置面里填的值；
/// - `env`：`LATTESET_TECTONIC_BUNDLE` 存在时解析出的来源（含 `none`/`default` 等特殊值）；
/// - `shipped`：内置精简集的**应有路径**（release 下即使文件缺失也传 `Some` ⇒ 显式报错，
///   不静默改用网络，ADR-0016 决策 2）；`None` = 本环境没有内置集（headless / 开发无产物）。
///
/// 放在本 crate 而不是外壳：优先级是产品语义，且这里能被 `cargo test` 覆盖（外壳的
/// `cargo test` 在本机跑不起来，见 docs/dev/testing.md 的已知边界）。
pub fn resolve_source(
    explicit: Option<BundleSource>,
    env: Option<BundleSource>,
    shipped: Option<&Path>,
) -> BundleSource {
    if let Some(b) = explicit {
        return b;
    }
    if let Some(b) = env {
        return b;
    }
    if let Some(p) = shipped {
        return BundleSource::Shipped(p.to_path_buf());
    }
    BundleSource::Default
}

/// bundle 源（设置面 → [`BundleSource`]）：trim 后非空 ⇒ [`BundleSource::Explicit`]；
/// 空串/纯空白/`None` ⇒ `None`（调用方再走 [`resolve_source`] 的环境变量/内置集/在线兜底）。
///
/// GUI 壳与 headless 每趟装配各调一次；解析规则是产品语义，放本 crate 才能被 `cargo test`
/// 覆盖（外壳的 `cargo test` 在本机有 Tauri 工具链边界，见 docs/dev/testing.md）。
pub fn explicit_bundle(raw: Option<&str>) -> Option<BundleSource> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| BundleSource::Explicit(s.to_owned()))
}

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
/// 而 location 就是 URL 原文；`Default` 用 [`default_bundle_url`]。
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
/// - 在线源（[`BundleSource::Default`] / `http(s)` 显式源）⇒ **只有本地缓存可用且未过期**才预热，
///   且只许读缓存（`only_cached=true`，启动期不联网）；
/// - [`BundleSource::None`] / 在线源冷缓存 ⇒ [`PrewarmPlan::Skip`]。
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
fn classify(source: &str) -> Option<String> {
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
fn path_to_file_url(path: &Path) -> String {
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

/// 打开 bundle。返回 `Ok(None)` = 明确不要 bundle；`Err(msg)` = 可读失败文案。
pub fn open_bundle(
    source: &BundleSource,
    only_cached: bool,
    cache_dir: Option<PathBuf>,
) -> Result<Option<Box<dyn Bundle>>, String> {
    // 随安装包分发的内置精简集：先做**显式**前置检查（ADR-0016 决策 2：缺失/损坏不得静默回退网络）。
    if let BundleSource::Shipped(path) = source {
        if !path.exists() {
            return Err(format!("内置精简宏包集文件不存在：{}。{SHIPPED_BUNDLE_HINT}", path.display()));
        }
        let meta = std::fs::metadata(path)
            .map_err(|e| format!("内置精简宏包集读不到（{}）：{e}。{SHIPPED_BUNDLE_HINT}", path.display()))?;
        if meta.is_file() && meta.len() == 0 {
            return Err(format!("内置精简宏包集文件是空的：{}。{SHIPPED_BUNDLE_HINT}", path.display()));
        }
        return match detect_bundle(path_to_file_url(path), only_cached, cache_dir) {
            Ok(Some(b)) => Ok(Some(b)),
            Ok(None) => Err(format!(
                "内置精简宏包集无法识别：{}（安装包自带的 .zip/目录形态不对）。{SHIPPED_BUNDLE_HINT}",
                path.display()
            )),
            Err(e) => Err(format!(
                "内置精简宏包集打开失败（{}）：{e:#}。{SHIPPED_BUNDLE_HINT}",
                path.display()
            )),
        };
    }

    let src = match source {
        BundleSource::None => return Ok(None),
        BundleSource::Default => default_bundle_url(),
        BundleSource::Explicit(s) => s.clone(),
        BundleSource::Shipped(_) => unreachable!("Shipped 已在上面单独处理"),
    };
    if let Some(msg) = classify(&src) {
        return Err(msg);
    }
    match detect_bundle(src.clone(), only_cached, cache_dir) {
        Ok(Some(b)) => Ok(Some(b)),
        Ok(None) => {
            let mut msg = format!(
                "宏包集来源无法识别：{src}。本地目录宏包集请填文件夹路径（如 E:\\bundles\\tex）\
                 或 file:///… 绝对路径；在线完整宏包集需要此版本支持联网获取"
            );
            if matches!(source, BundleSource::Default) {
                msg.push('。');
                msg.push_str(DEFAULT_BUNDLE_HINT);
            }
            Err(msg)
        }
        Err(e) => {
            let mut msg = format!("宏包集打开失败（{src}）：{e:#}");
            // D2：网络兜底是**产品默认路径**，失败时必须给用户可行动的出路（设置面板 / 环境变量）。
            if matches!(source, BundleSource::Default) {
                msg.push('。');
                msg.push_str(DEFAULT_BUNDLE_HINT);
            }
            Err(msg)
        }
    }
}

/// 取 bundle 的 **digest**（V-02：format 缓存键）。
///
/// 为什么必须单独取、且**失败即错**：上游 `Bundle::get_digest()` 是缓存键的来源
/// （`crates/io_base/src/lib.rs:105`；`FormatCache::new(bundle_digest, …)` 见
/// `test_file/tectonic-src/src/io/format_cache.rs:29-34`）。拿不到 digest 时若能退回裸名
/// （`{stem}.fmt`），**换 bundle 就会复用旧 format** —— 那是正确性风险，不是体验问题。
/// 所以这里返回 `Result<String, String>`，调用方（runner）把它变成可见失败。
pub fn bundle_digest(bundle: &mut dyn Bundle) -> Result<String, String> {
    bundle.get_digest().map(|d| d.to_string()).map_err(|e| {
        format!(
            "取 bundle 摘要失败：{e:#}。请检查宏包集是否完整；\
             或在「设置 → 引擎 → 宏包集来源」切到「在线完整宏包集」后重试"
        )
    })
}

// ===================== 缓存 GC（T16 / ADR-0016 决策 5） =====================
//
// 缓存目录结构（`latteset-tectonic` 产品缓存，`<cache>` = 设置的 cache_dir / 宿主 app_cache_dir）：
// - `formats/<digest>-latex-{serial}.fmt`：每份 ≈24.45 MB（V-02：文件名带 bundle digest）；
// - `data/<digest>/` + `data/<digest>.index`：网络 bundle 按需取到的文件与索引（在线 bundle 才有）；
// - `hashes/<url 编码的地址>`：网络 bundle 的"地址 → digest / 校验时间"记录。
//
// 清理口径（任务书 T16 第 5 条 / T22 B3）：**保留当前正在用的 digest + 最近 N 份**，按 mtime 判新旧。
//
// "当前 digest"**不再从"最新 format 的 mtime"推断**（换 bundle 后可能把目标 bundle 的旧缓存清掉），
// 而是由调用方经 [`current_bundle_digest`]（同一 bundle 解析器：随包/显式/在线各自的 digest）显式给出；
// **解析不出时整体不动**（不得猜）。其余保守边界：缓存里没有任何 format ⇒ 不动（避免误删首次取到的
// data/）；认不出命名规则的条目一律不动。GC 只在**应用启动、还没有编译在跑**时调用（src-tauri）。
//
// 上限可配：环境变量 `LATTESET_CACHE_KEEP`（=当前之外再保留几份历史，默认 3，夹在 1..=50）。

/// 缓存保留份数的环境变量（高级配置；默认 3）。
pub const CACHE_KEEP_ENV: &str = "LATTESET_CACHE_KEEP";

/// 读保留份数：默认 3，非法值回落默认，夹在 `1..=50`。
pub fn cache_keep_from_env() -> usize {
    std::env::var(CACHE_KEEP_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(3)
        .clamp(1, 50)
}

/// 一次 GC 的结果（可断言/可日志；`freed_bytes` 为删除文件的字节数合计）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CacheGcReport {
    /// 判定为"当前 + 最近 N"而保留的 digest（按新旧降序）。
    pub kept_digests: Vec<String>,
    pub kept_formats: usize,
    pub deleted_formats: usize,
    pub deleted_data: usize,
    pub deleted_hashes: usize,
    pub freed_bytes: u64,
}

/// 64 位小写/大写 hex digest（bundle digest 的形态；文件名里出现的前缀）。
fn parse_digest_prefix(name: &str) -> Option<String> {
    let first = name.split(['-', '.']).next()?;
    (first.len() == 64 && first.chars().all(|c| c.is_ascii_hexdigit())).then(|| first.to_ascii_lowercase())
}

fn collect_entries(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.filter_map(|e| e.ok()).filter_map(|e| {
        let path = e.path();
        let meta = e.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        Some((path, meta.modified().unwrap_or(std::time::UNIX_EPOCH)))
    })
    .collect()
}

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    std::fs::read_dir(path)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| dir_size(&e.path())).sum())
        .unwrap_or(0)
}

fn remove_entry(path: &Path, freed: &mut u64) -> bool {
    let size = dir_size(path);
    let ok = if path.is_dir() {
        std::fs::remove_dir_all(path).is_ok()
    } else {
        std::fs::remove_file(path).is_ok()
    };
    if ok {
        *freed += size;
    }
    ok
}

/// 按"**当前 digest** + 最近 N"清理缓存。纯文件系统操作，返回可断言的报告。
///
/// - `current`：当前实际使用的 bundle digest（由 [`current_bundle_digest`] 给出）。
///   **`None` ⇒ 整体不动**（解析不出目标 bundle 时不得猜、不得删）。
/// - `keep_recent`：**当前之外**再保留几份最近的历史（0 = 只留当前）。
/// - 没有任何 format 时整体不动（见上面的口径说明）。
pub fn gc_cache(cache_dir: &Path, keep_recent: usize, current: Option<&str>) -> CacheGcReport {
    let mut report = CacheGcReport::default();
    // 解析不出当前 bundle ⇒ 保守不动（T22 B3：不知道目标 digest 就不删任何东西）。
    let Some(current) = current.map(str::to_ascii_lowercase) else {
        return report;
    };
    let formats_dir = cache_dir.join("formats");
    let format_entries = collect_entries(&formats_dir);

    // 1) 按 digest 聚合并按"该 digest 最新一次使用时间"降序
    let mut by_digest: std::collections::BTreeMap<String, (std::time::SystemTime, Vec<PathBuf>)> =
        std::collections::BTreeMap::new();
    for (path, mtime) in &format_entries {
        let Some(digest) = path.file_name().and_then(|n| n.to_str()).and_then(parse_digest_prefix) else {
            continue; // 认不出的文件（不属于本口径）不动
        };
        let e = by_digest.entry(digest).or_insert((*mtime, Vec::new()));
        if *mtime > e.0 {
            e.0 = *mtime;
        }
        e.1.push(path.clone());
    }
    if by_digest.is_empty() {
        // 没编过：不动，避免误删首次联网取到的 data/
        return report;
    }
    let mut groups: Vec<(String, std::time::SystemTime, Vec<PathBuf>)> = by_digest
        .into_iter()
        .map(|(d, (t, files))| (d, t, files))
        .collect();
    groups.sort_by(|a, b| b.1.cmp(&a.1));
    // 2) 保留顺序 = **当前 digest 优先**，余下的按"最近使用"取 `keep_recent` 份。
    //    ⚠ current 可能没有 format（换 bundle 后只下载了 data/），但仍必须保护它的 data/hashes。
    report.kept_digests.push(current.clone());
    for (digest, _t, _files) in &groups {
        if digest != &current && report.kept_digests.len() < 1 + keep_recent {
            report.kept_digests.push(digest.clone());
        }
    }
    let kept: std::collections::HashSet<String> = report.kept_digests.iter().cloned().collect();

    // 2) formats：删掉非保留 digest 的 .fmt
    for (digest, _t, files) in &groups {
        if kept.contains(digest) {
            report.kept_formats += files.len();
            continue;
        }
        for f in files {
            if remove_entry(f, &mut report.freed_bytes) {
                report.deleted_formats += 1;
            }
        }
    }

    // 3) data/：<digest>/ 目录与 <digest>.index 成对，按同一 digest 判定；认不出的条目（.prefetch/.lock 等）不动
    let data_dir = cache_dir.join("data");
    if let Ok(rd) = std::fs::read_dir(&data_dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(digest) = parse_digest_prefix(&name) else {
                continue;
            };
            if kept.contains(&digest) {
                continue;
            }
            if remove_entry(&e.path(), &mut report.freed_bytes) {
                report.deleted_data += 1;
            }
        }
    }

    // 4) hashes/：文件内容是"地址 → digest 记录"，第一行/前 64 字符就是 digest；只删指向非保留 digest 的
    let hashes_dir = cache_dir.join("hashes");
    if let Ok(rd) = std::fs::read_dir(&hashes_dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let path = e.path();
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Some(first) = text.split_whitespace().next() else {
                continue;
            };
            let Some(digest) = parse_digest_prefix(first) else {
                continue;
            };
            if kept.contains(&digest) {
                continue;
            }
            if remove_entry(&path, &mut report.freed_bytes) {
                report.deleted_hashes += 1;
            }
        }
    }

    report
}


#[cfg(test)]
mod tests;
