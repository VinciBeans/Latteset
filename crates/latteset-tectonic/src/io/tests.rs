//! io 层单元测试（模块拆分：自 io.rs 逐字外移，仍为 io 子模块故 `use super::*` 不变）。

    use super::*;
    use std::sync::atomic::Ordering;
    use tectonic_io_base::{IoProvider, OpenResult};

    fn io_with(digest: Option<&str>, cache: Option<PathBuf>) -> TectonicIo {
        TectonicIo::new(
            std::env::temp_dir(),
            None,
            None,
            digest.map(str::to_owned),
            cache,
            new_capture(),
            Arc::new(Mutex::new(Vec::new())),
            None,
        )
    }

    /// 上游口径（`src/io/format_cache.rs:55-58`）：`{digest}-{name}-{FORMAT_SERIAL}.fmt`。
    #[test]
    fn format_file_name_follows_upstream_convention() {
        let name = format_file_name("6ffe0558deadbeef", "latex");
        assert_eq!(name, "6ffe0558deadbeef-latex-33.fmt", "FORMAT_SERIAL 必须是钉定的 33：{name}");
        // 传入 `latex.fmt` 也要归一化到同一名字（上游按 format 名而非文件名拼）
        assert_eq!(format_file_name("6ffe0558deadbeef", "latex.fmt"), name);
    }

    /// V-02：缓存路径**以 bundle digest 为键** —— 换 bundle 必须换文件名（否则复用旧 format）。
    #[test]
    fn format_path_is_digest_scoped() {
        let cache = std::env::temp_dir().join("latteset-tectonic-formats");
        let a = io_with(Some("digest-a"), Some(cache.clone()));
        let b = io_with(Some("digest-b"), Some(cache.clone()));
        let pa = a.format_path("latex").expect("digest-a 应当能算出路径");
        let pb = b.format_path("latex").expect("digest-b 应当能算出路径");
        assert_ne!(pa, pb, "换 bundle 必须换缓存文件名，否则会复用旧 format（V-02）");
        assert_eq!(pa.file_name().unwrap().to_string_lossy(), "digest-a-latex-33.fmt");
        assert_eq!(pa.parent(), Some(cache.as_path()));
    }

    /// V-02：**取不到 digest ⇒ 显式报错**，不得退回裸名（`{stem}.fmt`）。
    #[test]
    fn format_path_refuses_bare_name_without_digest() {
        let cache = std::env::temp_dir().join("latteset-tectonic-formats-nodigest");
        let io = io_with(None, Some(cache));
        let err = io.format_path("latex").expect_err("无 digest 必须报错");
        assert!(err.contains("digest"), "{err}");
        assert!(!io.format_present(), "无 digest 时不能声称缓存命中");
    }

    /// 方案 §5.2 硬约束：未注入缓存目录时**不能**算出一个落在项目目录的路径。
    #[test]
    fn format_path_requires_cache_dir() {
        let io = io_with(Some("digest-a"), None);
        let err = io.format_path("latex").expect_err("未注入缓存目录必须报错");
        assert!(err.contains("format 缓存目录"), "{err}");
    }

    /// 带镜像目录的 io（`tmp/` 落的那些副本）。
    fn io_with_mirror(mirror: PathBuf) -> TectonicIo {
        TectonicIo::new(
            std::env::temp_dir(),
            Some(mirror),
            None,
            Some("digest-a".to_owned()),
            Some(std::env::temp_dir()),
            new_capture(),
            Arc::new(Mutex::new(Vec::new())),
            None,
        )
    }

    /// **上一趟的中间产物可以当输入，但只有"会被回读"的那几类**。
    ///
    /// 这条是 Quick 档不倒退的根据（读得到 `tmp/<stem>.aux`/`.bbl`）；同时它**不**放行
    /// `.pdf`/`.xdv` —— 产物不该被当成输入来源。
    #[test]
    fn previous_intermediates_are_inputs_but_artifacts_are_not() {
        let project = std::env::temp_dir().join("latteset-tectonic-io-prev-proj");
        let tmp = std::env::temp_dir().join("latteset-tectonic-io-prev-tmp");
        for d in [&project, &tmp] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d).expect("建目录");
        }
        std::fs::write(tmp.join("main.aux"), "\\relax\\bibcite{a}{1}").expect("写 aux");
        std::fs::write(tmp.join("main.bbl"), "\\begin{thebibliography}{1}").expect("写 bbl");
        std::fs::write(tmp.join("main.pdf"), "%PDF-1.5").expect("写 pdf");
        std::fs::write(tmp.join("main.xdv"), "xdv").expect("写 xdv");

        let io = TectonicIo::new(
            project.clone(),
            Some(tmp.clone()),
            None,
            Some("digest-a".to_owned()),
            None,
            new_capture(),
            Arc::new(Mutex::new(Vec::new())),
            None,
        );
        assert_eq!(io.disk_path("main.aux"), Some(tmp.join("main.aux")), "上一趟的 aux 必须是合法输入");
        assert_eq!(io.disk_path("main.bbl"), Some(tmp.join("main.bbl")), "上一趟的 bbl 同理");
        assert_eq!(io.disk_path("main.pdf"), None, ".pdf 是产物，不该被当输入（\\includegraphics 会读到它）");
        assert_eq!(io.disk_path("main.xdv"), None, ".xdv 同理");
        assert_eq!(io.disk_path("no-such.aux"), None, "两边都没有就该是缺失");

        // 项目里的同名文件必须**压过** tmp/ 的副本（源永远优先）
        std::fs::write(project.join("main.aux"), "project").expect("写项目 aux");
        assert_eq!(io.disk_path("main.aux"), Some(project.join("main.aux")));
        for d in [&project, &tmp] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// 合成主输入的字面量必须与上游 `enter_format_mode` 一致
    /// （`src/driver.rs:265` 的 `format!("\\input {format_file_name}")`，文件名 = `tectonic-format-{stem}.tex`）。
    #[test]
    fn format_primary_source_matches_upstream_shape() {
        assert_eq!(format_primary_source("latex"), "\\input tectonic-format-latex.tex");
        // format 名带扩展名时要归一化到 stem（上游 `driver.rs:1785-1791` 先取 stem）
        assert_eq!(format_primary_source("latex.fmt"), "\\input tectonic-format-latex.tex");
    }

    /// **format 趟的主输入是合成的 format 源，不是注入的用户文档**。
    ///
    /// 这条是真缺陷的回归守卫：先前 initex 趟拿用户文档当主输入 ⇒ dump 出一个没有 LaTeX 宏的
    /// "format"，缓存目录里没有 `.fmt`，排版趟才炸成 `! Undefined control sequence. \documentclass`。
    #[test]
    fn format_pass_primary_is_the_synthetic_source_not_the_document() {
        let mut io = io_with(Some("digest-a"), Some(std::env::temp_dir()));
        io.inject("main.tex", b"\\documentclass{ctexart}".to_vec());
        let mut status = tectonic_status_base::NoopStatusBackend::default();

        // 未置位（排版趟）：主输入 = 注入的用户文档
        let (h, _) = match io.input_open_primary(&mut status) {
            OpenResult::Ok(h) => (h, ()),
            other => panic!("排版趟应当能拿到主输入：{:?}", matches!(other, OpenResult::NotAvailable)),
        };
        assert_eq!(h.name(), "main.tex", "排版趟的主输入必须是用户文档");

        // 置位（format 趟）：主输入 = 合成的 `\input tectonic-format-latex.tex`
        let flag = Arc::new(AtomicBool::new(true));
        io.set_format_pass(flag.clone());
        assert!(io.in_format_pass());
        let h = match io.input_open_primary(&mut status) {
            OpenResult::Ok(h) => h,
            _ => panic!("format 趟必须能拿到合成主输入"),
        };
        assert_eq!(h.name(), "", "上游 BufferedPrimaryIo 用的是空名字（stdstreams.rs:142-146）");
        let mut buf = String::new();
        use std::io::Read as _;
        let mut h = h;
        h.read_to_string(&mut buf).expect("读合成主输入");
        assert_eq!(buf, "\\input tectonic-format-latex.tex");

        // 放回（排版趟）：又回到用户文档
        flag.store(false, Ordering::Relaxed);
        let h = match io.input_open_primary(&mut status) {
            OpenResult::Ok(h) => h,
            _ => panic!("置位放回后应当又是用户文档"),
        };
        assert_eq!(h.name(), "main.tex");
    }

    /// format 趟的输出（dump 名 `UNUSED.fmt` 是占位）**不得镜像进 `tmp/`**：它不是项目产物，
    /// 上游在 format 趟结束后清空整个内存层（`driver.rs:1840-1841`）。
    #[test]
    fn format_pass_output_is_not_mirrored_to_tmp() {
        let mirror = std::env::temp_dir().join("latteset-tectonic-io-mirror-test");
        let _ = std::fs::remove_dir_all(&mirror);
        std::fs::create_dir_all(&mirror).expect("建镜像目录");

        let flag = Arc::new(AtomicBool::new(true));
        let mut io = io_with_mirror(mirror.clone());
        io.set_format_pass(flag.clone());
        assert!(matches!(io.output_open_name(FORMAT_DUMP_PLACEHOLDER), OpenResult::Ok(_)));
        assert!(
            !mirror.join(FORMAT_DUMP_PLACEHOLDER).exists(),
            "format 趟不得把 dump 镜像到 tmp/（占位名不是项目产物）"
        );

        // 排版趟：正常产物照旧镜像
        flag.store(false, Ordering::Relaxed);
        assert!(matches!(io.output_open_name("main.log"), OpenResult::Ok(_)));
        assert!(mirror.join("main.log").exists(), "排版趟的产物仍要镜像到 tmp/");
        let _ = std::fs::remove_dir_all(&mirror);
    }

    /// V-06 / LIB-9：取消置位后**每个 I/O 入口**都立刻报错（引擎在下一个回调处中止）。
    #[test]
    fn cancelled_io_aborts_at_every_entry_point() {        let flag = Arc::new(AtomicBool::new(false));
        let mut io = io_with(Some("digest-a"), Some(std::env::temp_dir()));
        io.cancel = Some(flag.clone());
        assert!(!io.is_cancelled(), "未置位时不应中止");

        flag.store(true, Ordering::Relaxed);
        let mut status = tectonic_status_base::NoopStatusBackend::default();
        assert!(io.is_cancelled());
        assert!(matches!(io.output_open_name("main.pdf"), OpenResult::Err(_)), "输出入口必须中止");
        assert!(matches!(io.output_open_stdout(), OpenResult::Err(_)), "stdout 入口必须中止");
        assert!(matches!(io.input_open_name("main.tex", &mut status), OpenResult::Err(_)));
        assert!(matches!(io.input_open_primary(&mut status), OpenResult::Err(_)));
        assert!(matches!(io.input_open_format("latex", &mut status), OpenResult::Err(_)));
        assert!(io.write_format("latex", b"x", &mut status).is_err(), "写 format 必须中止");
        assert!(
            matches!(io.input_open_name_with_abspath("main.tex", &mut status), OpenResult::Err(_)),
            "带绝对路径的输入入口必须中止"
        );
    }
