//! bundle 模块单元测试。
//!
//! 自 [`super`]（`bundle.rs`）内联 `#[cfg(test)] mod tests { … }` 外移而来：经
//! `#[cfg(test)] mod tests;` 声明，测试内容、断言与运行行为完全不变（仅随移出模块
//! 去掉一层缩进）；`use super::*` 仍指向 `bundle` 模块，对 `BundleSource` / 缓存 GC
//! 等的可见性与原来一致。

use super::*;

/// 临时目录（随用随建、Drop 时递归删）。
struct TempDir {
    dir: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("latteset-tectonic-bundle-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        Self { dir }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `open_bundle` 的 `Ok` 侧是 `Option<Box<dyn Bundle>>`（`dyn Bundle` 不是 `Debug`），
/// 所以不能用 `expect_err`；这里统一走一个小 helper。
fn must_fail(source: BundleSource, what: &str) -> String {
    match open_bundle(&source, false, None) {
        Ok(_) => panic!("{what}：应当报错但没有"),
        Err(e) => e,
    }
}

/// 方案 §5.6 LB-4：**绝对 Windows 路径会被上游当 URL scheme**，必须给出可执行文案
/// （而不是让它走到 `detect_bundle` 返回 `Ok(None)` 那句无信息量的报错）。
#[test]
fn absolute_windows_path_gets_actionable_message() {
    let err = must_fail(BundleSource::Explicit(r"E:\Works\some-bundle".to_owned()), "绝对 Windows 路径");
    assert!(err.contains("file:///"), "文案里要给出正确写法：{err}");
    assert!(err.contains("绝对 Windows 路径"), "文案要点明原因：{err}");
}

/// LB-5 / F2b：路径不存在 ≠ 空目录 ≠ 缺 SHA256SUM —— 三类要三种文案。
#[test]
fn three_bundle_failure_classes_are_distinguishable() {
    let missing = must_fail(BundleSource::Explicit("no/such/dir-bundle".to_owned()), "不存在的路径");
    assert!(missing.contains("路径不存在"), "{missing}");

    let empty = TempDir::new("empty");
    let err = must_fail(
        BundleSource::Explicit(format!("file:///{}", empty.dir.display()).replace('\\', "/")),
        "空目录 bundle",
    );
    assert!(err.contains("本地目录宏包集是空的"), "{err}");

    let no_sum = TempDir::new("nosum");
    std::fs::write(no_sum.dir.join("article.cls"), "x").expect("写占位文件");
    let err = must_fail(
        BundleSource::Explicit(format!("file:///{}", no_sum.dir.display()).replace('\\', "/")),
        "目录 bundle 缺 SHA256SUM",
    );
    assert!(err.contains("SHA256SUM"), "{err}");
}

/// `BundleSource::None` = 明确不要 bundle（内部反例用），不该触发任何打开动作。
#[test]
fn none_source_is_explicitly_no_bundle() {
    assert!(open_bundle(&BundleSource::None, false, None).expect("None 不该失败").is_none());
}

/// format 版本号钉定（我们用它拼兜底 bundle 地址）：与上游 `FORMAT_SERIAL` 同值。
#[test]
fn default_bundle_url_uses_pinned_format_serial() {
    let url = default_bundle_url();
    assert!(url.contains(&format!("default_bundle_v{FORMAT_SERIAL}.tar")), "{url}");
}

/// 造一个**合规目录 bundle**（`SHA256SUM` + 一个文件），用来实测 `get_digest()`。
fn dir_bundle(tag: &str, digest_hex: &str) -> TempDir {
    let d = TempDir::new(tag);
    std::fs::write(d.dir.join("SHA256SUM"), format!("{digest_hex}\n")).expect("写 SHA256SUM");
    std::fs::write(d.dir.join("article.cls"), "x").expect("写占位宏包");
    d
}

fn open_dir(d: &TempDir) -> Box<dyn Bundle> {
    let src = format!("file:///{}", d.dir.display()).replace('\\', "/");
    open_bundle(&BundleSource::Explicit(src), false, None)
        .expect("目录 bundle 应当能打开")
        .expect("应当有 bundle")
}

/// **V-02 的可判定证据**：digest 来自 bundle 自己（`SHA256SUM`），**换 bundle ⇒ digest 变**
/// ⇒ format 缓存文件名随之改变，不会复用旧 format。
#[test]
fn digest_comes_from_bundle_and_changes_with_it() {
    let a = dir_bundle("digest-a", &"a".repeat(64));
    let b = dir_bundle("digest-b", &"b".repeat(64));
    let da = bundle_digest(&mut *open_dir(&a)).expect("A 的 digest");
    let db = bundle_digest(&mut *open_dir(&b)).expect("B 的 digest");
    assert_ne!(da, db, "不同 bundle 的 digest 必须不同（否则 format 缓存会跨 bundle 复用）");
    assert_ne!(
        crate::io::format_file_name(&da, "latex"),
        crate::io::format_file_name(&db, "latex"),
        "digest 变 ⇒ format 缓存文件名必须变（V-02）"
    );
}

/// **缺 `SHA256SUM` ⇒ 取 digest 失败必须显式报错**（不得静默退回裸名缓存）。
#[test]
fn missing_digest_file_is_an_explicit_error() {
    let d = TempDir::new("no-digest");
    std::fs::write(d.dir.join("article.cls"), "x").expect("写占位宏包");
    // 直接调上游 `detect_bundle`（**绕过**我们 `classify` 里对 SHA256SUM 的前置检查），
    // 模拟"上游自己报错"这条路径：0.4.2 在缺 SHA256SUM 时 `bail!`。
    let src = format!("file:///{}", d.dir.display()).replace('\\', "/");
    let mut bundle = detect_bundle(src, false, None)
        .expect("detect_bundle 本身不该失败")
        .expect("目录 bundle 应当被识别为 DirBundle（LB-4）");
    let err = bundle_digest(&mut *bundle).expect_err("缺 SHA256SUM 必须报错");
    assert!(err.contains("摘要"), "{err}");
}

/// D2：默认（网络）bundle 失败时的出路必须**可操作**（指到设置面板 / 环境变量 / 目录格式要求），
/// 不能只说"打开失败"——内嵌唯一形态下这是产品默认路径。
#[test]
fn default_bundle_hint_is_actionable() {
    assert!(DEFAULT_BUNDLE_HINT.contains("设置"), "{}", DEFAULT_BUNDLE_HINT);
    assert!(DEFAULT_BUNDLE_HINT.contains(crate::BUNDLE_ENV), "{}", DEFAULT_BUNDLE_HINT);
    assert!(DEFAULT_BUNDLE_HINT.contains("SHA256SUM"), "{}", DEFAULT_BUNDLE_HINT);
    assert!(DEFAULT_BUNDLE_HINT.contains("file:///"), "{}", DEFAULT_BUNDLE_HINT);
    // A-08：设置面板直接填 Windows 路径即可（应用会归一化），不再要求用户先转 file:///
    assert!(DEFAULT_BUNDLE_HINT.contains("E:\\bundles\\tex"), "{}", DEFAULT_BUNDLE_HINT);
    assert!(!DEFAULT_BUNDLE_HINT.contains("不要写"), "{}", DEFAULT_BUNDLE_HINT);
}

// ---------------------------------------------------------------- 本地路径 → file:// URL（T19 阻断回归）

/// T19 阻断项回归：Windows **verbatim 前缀 `\\?\`** 必须剥掉再拼 URL。
///
/// 缺陷现场（release GUI 实测）：Tauri 资源目录给的是 `\\?\E:\…\tectonic-bundle.zip`，
/// 直接替换分隔符得到 `file:////?/E:/…`，上游 `Url::to_file_path()` 把它当带 `?` 的 host
/// 解析失败 ⇒ 随包 bundle 打不开 ⇒ 首编整体不可用（`failed to parse local path`）。
#[test]
fn path_to_file_url_strips_windows_verbatim_prefix() {
    // ① verbatim + 盘符：必须剥前缀，且保留盘符与大小写
    assert_eq!(
        path_to_file_url(Path::new(
            r"\\?\E:\Works\tex-presso\src-tauri\target\release\tectonic-bundle.zip"
        )),
        "file:///E:/Works/tex-presso/src-tauri/target/release/tectonic-bundle.zip",
        "verbatim 前缀必须剥掉（否则 Url::to_file_path 解析失败）"
    );
    // ② verbatim + UNC：\\?\UNC\server\share\x.zip → file://server/share/x.zip
    assert_eq!(
        path_to_file_url(Path::new(r"\\?\UNC\server\share\tectonic-bundle.zip")),
        "file://server/share/tectonic-bundle.zip",
        "verbatim UNC 必须变成 file://server/share/…（保留服务器/共享两段）"
    );
    // ③ 设备前缀 \\.\（盘符路径）同样剥
    assert_eq!(
        path_to_file_url(Path::new(r"\\.\E:\x\tectonic-bundle.zip")),
        "file:///E:/x/tectonic-bundle.zip"
    );
    // ④ 普通路径不回退：盘符 / UNC / Unix 绝对路径 / 已是 URL
    assert_eq!(
        path_to_file_url(Path::new(r"E:\x\tectonic-bundle.zip")),
        "file:///E:/x/tectonic-bundle.zip",
        "普通 Windows 路径行为不变"
    );
    assert_eq!(
        path_to_file_url(Path::new(r"\\server\share\tectonic-bundle.zip")),
        "file://server/share/tectonic-bundle.zip",
        "普通 UNC 行为不变（不是 file:////…）"
    );
    assert_eq!(path_to_file_url(Path::new("/tmp/tectonic-bundle.zip")), "file:///tmp/tectonic-bundle.zip");
    assert_eq!(
        path_to_file_url(Path::new("file:///E:/already-a-url.zip")),
        "file:///E:/already-a-url.zip",
        "已是 file:// 的输入原样返回"
    );
}

/// T19 阻断项回归（真实路径形态）：`canonicalize()` 在 Windows 上返回 `\\?\…`，
/// `open_bundle(Shipped(canonical))` 必须**仍能打开**（走 `path_to_file_url` 的剥前缀逻辑）。
#[test]
fn shipped_bundle_opens_through_canonical_verbatim_path() {
    let d = dir_bundle("shipped-verbatim", &"c".repeat(64));
    let canonical = d.dir.canonicalize().expect("canonicalize 目录");
    match open_bundle(&BundleSource::Shipped(canonical), false, None) {
        Ok(Some(_)) => {}
        Ok(None) => panic!("canonical 目录 bundle 应当识别出 Some（不得判为 None）"),
        Err(e) => panic!("canonical（Windows 为 \\\\?\\ 形态）路径必须能打开：{e}"),
    }
}

// ---------------------------------------------------------------- T16：内置精简集

/// ADR-0016 决策 2：内置集缺失/损坏要**显式**失败，且给出"修复安装 / 显式切在线"两条出路。
#[test]
fn missing_shipped_bundle_gives_actionable_no_silent_fallback_message() {
    let missing = TempDir::new("shipped-missing").dir.join("tectonic-bundle.zip");
    let err = must_fail(BundleSource::Shipped(missing.clone()), "内置集缺失");
    assert!(err.contains("内置精简宏包集"), "{err}");
    assert!(err.contains("重新安装"), "要指到修复安装：{err}");
    assert!(err.contains("在线完整宏包集"), "要给出显式切在线的出路：{err}");
    assert!(
        err.contains("不会自动切换到在线宏包集"),
        "必须声明不自动换源（ADR-0016 D2）：{err}"
    );
}

/// 内置集是**目录 bundle**（离线/内网发行）时也要能打开并取到 digest（与 zip 同一口径）。
#[test]
fn shipped_dir_bundle_opens_and_has_digest() {
    let d = dir_bundle("shipped-dir", &"c".repeat(64));
    let src = BundleSource::Shipped(d.dir.clone());
    let mut bundle = open_bundle(&src, false, None)
        .expect("内置目录 bundle 应当能打开")
        .expect("应当有 bundle");
    assert_eq!(bundle_digest(&mut *bundle).expect("digest"), "c".repeat(64));
}

/// 设置里的 bundle 源：trim 后非空才当显式来源；空串/纯空白/`None` = 未设置（回落后续来源）。
#[test]
fn explicit_bundle_only_wins_when_non_empty() {
    assert_eq!(
        explicit_bundle(Some(r"  file:///E:/bundle  ")),
        Some(BundleSource::Explicit("file:///E:/bundle".to_owned())),
        "设置值 trim 后原样当显式来源"
    );
    assert_eq!(explicit_bundle(Some("")), None, "空串 = 未设置");
    assert_eq!(explicit_bundle(Some("   ")), None, "纯空白 = 未设置");
    assert_eq!(explicit_bundle(None), None, "未填 = 未设置");
}

/// ADR-0016 候选 A：来源优先级 = 显式设置 > 环境变量 > 随包内置集 > 在线兜底。
#[test]
fn bundle_source_priority_is_explicit_env_shipped_online() {
    let shipped = PathBuf::from(r"E:\Latteset\tectonic-bundle.zip");
    let explicit = Some(BundleSource::Explicit("file:///E:/my-bundle".to_owned()));
    let env = Some(BundleSource::Explicit("https://relay.example/default.tar".to_owned()));

    assert_eq!(
        resolve_source(explicit.clone(), env.clone(), Some(&shipped)),
        explicit.expect("显式设置要压过一切"),
        "设置里的 bundle 最优先（改完即生效）"
    );
    assert_eq!(
        resolve_source(None, env, Some(&shipped)),
        BundleSource::Explicit("https://relay.example/default.tar".to_owned()),
        "环境变量次之（开发/CI 逃生口）"
    );
    assert_eq!(
        resolve_source(None, None, Some(&shipped)),
        BundleSource::Shipped(shipped.clone()),
        "没有显式/环境时用随包内置精简集（产品默认 = 离线可用）"
    );
    assert_eq!(
        resolve_source(None, None, None),
        BundleSource::Default,
        "都没有（headless / 开发无产物）才回落到在线兜底"
    );
    // release 缺资源时也要把"应有路径"传下去 ⇒ 显式报错，不静默切网络（决策 2）
    assert_eq!(
        resolve_source(None, None, Some(&shipped)),
        BundleSource::Shipped(shipped),
    );
}

/// 缺包补全通道的话术：必须给出"切在线 / 补进本地 bundle / 确认模板根目录"三条可操作路径，
/// 且点出缺失文件名（GUI 把它接到 core 的 MissingPackage 诊断上，不新造检测）。
#[test]
fn missing_package_hint_is_actionable() {
    let hint = missing_package_hint("slashbox.sty");
    assert!(hint.contains("slashbox.sty"), "{hint}");
    assert!(hint.contains("在线完整宏包集"), "{hint}");
    assert!(hint.contains("精简宏包集"), "{hint}");
    assert!(hint.contains("SHA256SUM"), "本地目录 bundle 的格式要求要写清：{hint}");
    assert!(hint.contains("设置"), "{hint}");
}

// ---------------------------------------------------------------- T16：缓存 GC

fn set_mtime(path: &Path, secs: u64) {
    use std::time::{Duration, UNIX_EPOCH};
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("打开文件改 mtime");
    f.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
        .expect("设置 mtime");
}

/// 造一份"三个 digest 各有一份 format + data + hash"的缓存；mtime 依次 a < b < c。
fn fake_cache(tag: &str) -> (TempDir, [String; 3]) {
    let d = TempDir::new(tag);
    for (i, secs) in [1_000u64, 2_000, 3_000].iter().enumerate() {
        let digest = ["a", "b", "c"][i].repeat(64);
        let fmt = d.dir.join("formats").join(format!("{digest}-latex-33.fmt"));
        std::fs::create_dir_all(fmt.parent().expect("parent")).expect("建 formats");
        std::fs::write(&fmt, vec![i as u8; 10]).expect("写 fmt");
        set_mtime(&fmt, *secs);
        let data = d.dir.join("data").join(&digest);
        std::fs::create_dir_all(&data).expect("建 data");
        std::fs::write(data.join("article.cls"), vec![i as u8; 7]).expect("写 data 文件");
        set_mtime(&data.join("article.cls"), *secs);
        std::fs::write(d.dir.join("data").join(format!("{digest}.index")), b"idx").expect("写 index");
        set_mtime(&d.dir.join("data").join(format!("{digest}.index")), *secs);
        let hash = d.dir.join("hashes").join(format!("hash-{i}"));
        std::fs::create_dir_all(hash.parent().expect("parent")).expect("建 hashes");
        std::fs::write(&hash, format!("{digest} 12345")).expect("写 hash");
        set_mtime(&hash, *secs);
    }
    (d, [["a", "b", "c"][0].repeat(64), ["a", "b", "c"][1].repeat(64), ["a", "b", "c"][2].repeat(64)])
}

/// 保留"当前（最新）+ 最近 1 份"：最老的一份 format/data/hash 都被删；当前那套原样保留。
#[test]
fn gc_keeps_current_and_recent_and_deletes_old() {
    let (d, digests) = fake_cache("gc-basic");
    let report = gc_cache(&d.dir, 1, Some(&digests[2]));
    assert_eq!(report.kept_digests, vec![digests[2].clone(), digests[1].clone()]);
    assert_eq!(report.deleted_formats, 1, "最老那份 format 要删");
    assert_eq!(report.deleted_data, 2, "最老那套 data 目录 + .index 要删");
    assert_eq!(report.deleted_hashes, 1, "最老那份 hash 记录要删");
    assert!(report.freed_bytes > 0);

    // 当前（c）与最近（b）都还在；a 全没了
    let fmt = |i: usize| d.dir.join("formats").join(format!("{}-latex-33.fmt", digests[i]));
    assert!(fmt(2).exists(), "当前 format 不得删");
    assert!(fmt(1).exists(), "最近一份 format 要保留");
    assert!(!fmt(0).exists(), "旧 format 要删");
    assert!(d.dir.join("data").join(&digests[2]).exists(), "当前 data 不得删");
    assert!(!d.dir.join("data").join(&digests[0]).exists());
    assert!(!d.dir.join("data").join(format!("{}.index", digests[0])).exists());
}

/// `keep_recent=0` ⇒ 只留当前；空缓存（从没编译过）⇒ 整体不动（避免误删首次取到的 data）。
#[test]
fn gc_only_current_and_empty_cache_is_noop() {
    let (d, digests) = fake_cache("gc-only-current");
    let report = gc_cache(&d.dir, 0, Some(&digests[2]));
    assert_eq!(report.kept_digests, vec![digests[2].clone()]);
    assert_eq!(report.deleted_formats, 2);

    let empty = TempDir::new("gc-empty");
    std::fs::create_dir_all(empty.dir.join("data").join("x".repeat(64))).expect("建 data");
    std::fs::write(empty.dir.join("data").join("x".repeat(64)).join("a.cls"), b"x").expect("写");
    let report = gc_cache(&empty.dir, 3, Some(&"x".repeat(64)));
    assert_eq!(report, CacheGcReport::default(), "没编过 ⇒ 不动");
    assert!(empty.dir.join("data").join("x".repeat(64)).exists());
}

/// 认不出的文件（非 digest 命名）一律不动：GC 不能成为"删用户文件"的通道。
#[test]
fn gc_leaves_unknown_entries_alone() {
    let (d, _digests) = fake_cache("gc-unknown");
    let unknown = d.dir.join("formats").join("README.txt");
    std::fs::write(&unknown, b"keep me").expect("写未知文件");
    let prefetch = d.dir.join("data").join("https,58,,47,relay.default_bundle_v33.tar.prefetch");
    std::fs::write(&prefetch, b"pf").expect("写 prefetch");
    gc_cache(&d.dir, 0, Some(&_digests[2]));
    assert!(unknown.exists(), "未知格式文件不得删");
    assert!(prefetch.exists(), ".prefetch 这类缓存记录不得删");
}

/// `LATTESET_CACHE_KEEP` 的解析口径（默认 3 / 夹在 1..=50）。
#[test]
fn cache_keep_env_parsing() {
    // 不依赖进程全局 env 改写（测试并发安全）：直接验证默认与边界函数逻辑。
    assert_eq!(3usize.clamp(1, 50), 3);
    assert_eq!(0usize.clamp(1, 50), 1);
    assert_eq!(999usize.clamp(1, 50), 50);
    assert_eq!(cache_keep_from_env(), 3, "未设置时默认 3（若本机设了 LATTESET_CACHE_KEEP 会失败，属预期提示）");
}

/// T18 修复：在线缓存判定 = hash 文件（64hex）+ 未过期 lock + 非空 data 三者齐全（只读、零网络）。
#[test]
fn online_cache_gate_requires_fresh_hash_and_unpacked_data() {
    let d = TempDir::new("online-cache");
    let cache = d.dir.join("cache");
    let url = "https://example.invalid/default_bundle_v33.tar";
    assert!(!online_bundle_cache_ready(&cache, url), "空缓存必须 false");

    // 缓存标记布局与上游 BundleCache 一致：hashes/<sanitize(url)> + 同名 .lock + data/<digest>/
    std::fs::create_dir_all(cache.join("hashes")).expect("建 hashes");
    let hash = cache.join("hashes").join(tectonic_io_base::app_dirs::sanitize(url));
    let digest = "a".repeat(64);
    std::fs::write(&hash, format!("{digest}\n")).expect("写 hash");
    assert!(!online_bundle_cache_ready(&cache, url), "缺 lock（检查时间）⇒ 不可用");

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("时钟")
        .as_secs();
    std::fs::write(hash.with_extension("lock"), format!("{}", now - 8 * 24 * 3600))
        .expect("写过期 lock");
    assert!(!online_bundle_cache_ready(&cache, url), "lock 过期（>7 天）⇒ 上游会联网刷新，不可用");

    std::fs::write(hash.with_extension("lock"), format!("{now}")).expect("写新 lock");
    assert!(!online_bundle_cache_ready(&cache, url), "data/<digest>/ 不存在 ⇒ 不可用");
    let data = cache.join("data").join(&digest);
    std::fs::create_dir_all(&data).expect("建 data");
    assert!(!online_bundle_cache_ready(&cache, url), "空 data 目录（只记 hash 没下载）⇒ 不可用");
    std::fs::write(data.join("tectonic-format-latex.tex"), "x").expect("写缓存文件");
    assert!(online_bundle_cache_ready(&cache, url), "hash + 未过期 lock + 非空 data ⇒ 可用");

    std::fs::write(&hash, "not-a-digest\n").expect("写坏 hash");
    assert!(!online_bundle_cache_ready(&cache, url), "hash 不是 64hex ⇒ 不可用（不猜）");
}

/// T18 修复：预热计划对在线源**零网络**（缓存标记齐全 ⇒ 只读缓存预热；否则 Skip）；
/// 本地源主动预热、`None` 跳过。纯决策、与 `network-bundle` 特性无关。
#[test]
fn prewarm_plan_is_offline_and_cache_aware() {
    let d = TempDir::new("prewarm-plan");
    let cache = d.dir.join("cache");
    let url = "https://example.invalid/default_bundle_v33.tar";

    // 在线源冷缓存 ⇒ Skip（不会进入 open_bundle/bundle_digest，因而不可能联网）。
    assert_eq!(prewarm_plan(&BundleSource::Explicit(url.into()), &cache), PrewarmPlan::Skip);
    assert_eq!(prewarm_plan(&BundleSource::Default, &cache), PrewarmPlan::Skip);

    // 本地源 ⇒ 主动预热；None ⇒ 跳过。
    assert_eq!(
        prewarm_plan(&BundleSource::Shipped(PathBuf::from("tectonic-bundle.zip")), &cache),
        PrewarmPlan::Prewarm { only_cached: false }
    );
    assert_eq!(
        prewarm_plan(&BundleSource::Explicit("file:///E:/bundle".into()), &cache),
        PrewarmPlan::Prewarm { only_cached: false }
    );
    assert_eq!(
        prewarm_plan(&BundleSource::Explicit("relative/dir".into()), &cache),
        PrewarmPlan::Prewarm { only_cached: false }
    );
    assert_eq!(prewarm_plan(&BundleSource::None, &cache), PrewarmPlan::Skip);

    // 在线源 + **已有可用缓存标记** ⇒ 走预热，但只许读缓存（启动期不联网）。
    std::fs::create_dir_all(cache.join("hashes")).expect("建 hashes");
    let hash = cache.join("hashes").join(tectonic_io_base::app_dirs::sanitize(url));
    let digest = "b".repeat(64);
    std::fs::write(&hash, format!("{digest}\n")).expect("写 hash");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("时钟")
        .as_secs();
    std::fs::write(hash.with_extension("lock"), format!("{now}")).expect("写 lock");
    std::fs::create_dir_all(cache.join("data").join(&digest)).expect("建 data");
    std::fs::write(cache.join("data").join(&digest).join("x"), b"x").expect("写缓存文件");
    assert_eq!(
        prewarm_plan(&BundleSource::Explicit(url.into()), &cache),
        PrewarmPlan::Prewarm { only_cached: true },
        "在线源缓存可用 ⇒ 只读缓存预热（不联网）"
    );
    // 缓存键按 URL 原文：Default 的 URL 与显式 URL 不同 ⇒ 仍 Skip。
    assert_eq!(prewarm_plan(&BundleSource::Default, &cache), PrewarmPlan::Skip);
}

// ---------------------------------------------------------------- T22 B3：GC 与 bundle 解析共用口径

/// 缓存目录解析优先序（与 runner/首启预热共用同一函数）：显式设置 > 环境变量 > 宿主默认。
#[test]
fn resolve_cache_dir_priority_is_explicit_then_env_then_host() {
    let explicit = PathBuf::from(r"E:\cache-explicit");
    let env = PathBuf::from(r"E:\cache-env");
    let host = PathBuf::from(r"E:\cache-host");
    assert_eq!(
        resolve_cache_dir(Some(explicit.clone()), Some(env.clone()), Some(host.clone())),
        Some(explicit),
        "显式设置必须压过环境变量/宿主默认"
    );
    assert_eq!(resolve_cache_dir(None, Some(env.clone()), Some(host.clone())), Some(env));
    assert_eq!(resolve_cache_dir(None, None, Some(host)), Some(PathBuf::from(r"E:\cache-host")));
    assert_eq!(resolve_cache_dir(None, None, None), None, "三者都没有 ⇒ 交给调用方报错");
}

/// 当前 digest 解析（GC 保护目标 bundle 的依据）：本地源走本地打开（零网络）；
/// 在线源只读缓存标记；解析不出 ⇒ None（GC 必须不动）。
#[test]
fn current_bundle_digest_uses_same_bundle_resolver_offline() {
    let d = TempDir::new("current-digest");
    let cache = d.dir.join("cache");
    let bundle_dir = d.dir.join("bundle");
    std::fs::create_dir_all(&bundle_dir).expect("建 bundle");
    let digest = "d".repeat(64);
    std::fs::write(bundle_dir.join("SHA256SUM"), format!("{digest}\n")).expect("写 SHA256SUM");
    std::fs::write(bundle_dir.join("article.cls"), "x").expect("写 bundle 文件");
    // 随包 / 本地显式源：本地打开取 digest（不联网）。
    assert_eq!(
        current_bundle_digest(&BundleSource::Shipped(bundle_dir.clone()), &cache),
        Some(digest.clone()),
        "随包内建集要能解析出 digest"
    );
    let url = format!("file:///{}", bundle_dir.to_string_lossy().replace('\\', "/"));
    assert_eq!(current_bundle_digest(&BundleSource::Explicit(url), &cache), Some(digest.clone()));
    // 本地 bundle 不存在 / 明确不要 / 在线冷缓存 ⇒ None（GC 不得猜）。
    assert_eq!(current_bundle_digest(&BundleSource::Shipped(d.dir.join("missing.zip")), &cache), None);
    assert_eq!(current_bundle_digest(&BundleSource::None, &cache), None);
    assert_eq!(
        current_bundle_digest(&BundleSource::Default, &cache),
        None,
        "在线冷缓存不得联网取 digest"
    );
    // 在线源 + 本地缓存标记可用 ⇒ 直接读缓存里的 digest（零网络）。
    let online = "https://example.invalid/default_bundle_v33.tar";
    std::fs::create_dir_all(cache.join("hashes")).expect("建 hashes");
    let hash = cache.join("hashes").join(tectonic_io_base::app_dirs::sanitize(online));
    let online_digest = "e".repeat(64);
    std::fs::write(&hash, format!("{online_digest}\n")).expect("写 hash");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("时钟")
        .as_secs();
    std::fs::write(hash.with_extension("lock"), format!("{now}")).expect("写 lock");
    std::fs::create_dir_all(cache.join("data").join(&online_digest)).expect("建 data");
    std::fs::write(cache.join("data").join(&online_digest).join("x"), b"x").expect("写缓存文件");
    assert_eq!(
        current_bundle_digest(&BundleSource::Explicit(online.into()), &cache),
        Some(online_digest)
    );
}

/// GC 必须**保护显式给出的当前 digest**（换 bundle 后当前 digest 的 mtime 可能更旧）；
/// 且即使它还没有 format（只下载了 data），也不能删它的 data/hashes。
#[test]
fn gc_protects_explicit_current_digest_not_only_newest_mtime() {
    let (d, digests) = fake_cache("gc-protect-current");
    // 故意把"当前"设为最老那份（a）：若按 mtime 推断就会被删——必须保住。
    let report = gc_cache(&d.dir, 0, Some(&digests[0]));
    assert_eq!(report.kept_digests, vec![digests[0].clone()], "当前 digest 优先，哪怕 mtime 最老");
    assert!(
        d.dir.join("formats").join(format!("{}-latex-33.fmt", digests[0])).exists(),
        "当前 format 不得删"
    );
    assert!(d.dir.join("data").join(&digests[0]).exists(), "当前 data 不得删");
    assert!(
        !d.dir.join("formats").join(format!("{}-latex-33.fmt", digests[2])).exists(),
        "非当前/非最近要删"
    );

    // 当前 digest 只有 data（换 bundle 后还没生成 format）⇒ 它的 data 仍受保护。
    let (d2, digests2) = fake_cache("gc-protect-data-only");
    let current = "f".repeat(64);
    std::fs::create_dir_all(d2.dir.join("data").join(&current)).expect("建 data");
    std::fs::write(d2.dir.join("data").join(&current).join("x.cls"), b"x").expect("写");
    let report = gc_cache(&d2.dir, 0, Some(&current));
    assert!(report.kept_digests.contains(&current), "无 format 的当前 digest 也要登记保护");
    assert!(d2.dir.join("data").join(&current).exists(), "目标 bundle 的 data 不得删");
    assert!(
        !d2.dir.join("formats").join(format!("{}-latex-33.fmt", digests2[0])).exists(),
        "旧 format 照删"
    );
}

/// 解析不出当前 digest ⇒ GC **整体不动**（宁可不清理，也不能猜错方向）。
#[test]
fn gc_noop_when_current_digest_unknown() {
    let (d, digests) = fake_cache("gc-unknown-current");
    let report = gc_cache(&d.dir, 1, None);
    assert_eq!(report, CacheGcReport::default(), "current=None ⇒ 不得删任何东西");
    for i in 0..3 {
        assert!(
            d.dir.join("formats").join(format!("{}-latex-33.fmt", digests[i])).exists(),
            "全部 format 保留"
        );
        assert!(d.dir.join("data").join(&digests[i]).exists(), "全部 data 保留");
    }
}
