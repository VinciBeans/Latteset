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

pub(crate) mod gc;
pub use gc::{CACHE_KEEP_ENV, CacheGcReport, cache_keep_from_env, gc_cache};
pub(crate) mod prewarm;
pub use prewarm::{
    current_bundle_digest, missing_package_hint, online_bundle_cache_ready,
    online_bundle_cached_digest, prewarm_plan, resolve_cache_dir, PrewarmPlan,
    DEFAULT_BUNDLE_HINT, SHIPPED_BUNDLE_HINT,
};
use prewarm::{classify, path_to_file_url};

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

#[cfg(test)]
mod tests;
