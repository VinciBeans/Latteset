// runner.rs 的内联单元测试模块（逐字外移至此）。
//
// runner.rs 以 `#[cfg(test)] mod tests;` 声明本子模块；作为 runner 的子模块，沿用
// `use super::*;` 访问父模块项。以下内容自 runner.rs 逐字迁出、保持原缩进未作改动。

    use super::*;

    /// 造一个只带指定输出的捕获表（喂给下面几个纯判据函数）。
    fn capture_with(files: &[(&str, &str)]) -> SharedCapture {
        let c = new_capture();
        {
            let mut g = c.lock().unwrap_or_else(|e| e.into_inner());
            for (name, body) in files {
                g.files.insert((*name).to_owned(), body.as_bytes().to_vec());
            }
        }
        c
    }

    /// 同上，但装**二进制**内容（页哈希那条路要原始字节）。
    fn capture_with_bytes(files: &[(&str, Vec<u8>)]) -> SharedCapture {
        let c = new_capture();
        {
            let mut g = c.lock().unwrap_or_else(|e| e.into_inner());
            for (name, body) in files {
                g.files.insert((*name).to_owned(), body.clone());
            }
        }
        c
    }

    /// 检出信号是 **`.aux` 里的 `\bibdata`**（上游 `is_bibtex_needed`），不是扫源码找 `\cite`。
    ///
    /// 这条同时是 V-03 的回归守卫：先前按源码扫 `\cite` 判，既会漏（`\cite` 只在注释里）又会白跑。
    #[test]
    fn bibtex_is_requested_only_when_the_aux_has_bibdata() {
        // 用了 \bibliography ⇒ aux 里有 \bibdata ⇒ 要跑
        let with_bib = capture_with(&[(
            "main.aux",
            "\\relax\n\\citation{ref1}\n\\bibdata{refs}\n\\bibstyle{plain}\n",
        )]);
        assert_eq!(aux_files_requesting_bibtex(&with_bib, "main.aux"), vec!["main.aux".to_owned()]);

        // `\cite` + `thebibliography`：aux 只有 \citation/\bibcite，**没有** \bibdata ⇒ 不跑
        let thebib = capture_with(&[("main.aux", "\\relax\n\\citation{ref1}\n\\bibcite{ref1}{1}\n")]);
        assert!(
            aux_files_requesting_bibtex(&thebib, "main.aux").is_empty(),
            "thebibliography 不需要 BibTeX，扫源码的旧口径会在这里白跑一趟"
        );

        // 完全没有 .aux（空文档）：不跑，也不该 panic
        let none = capture_with(&[("main.log", "x")]);
        assert!(aux_files_requesting_bibtex(&none, "main.aux").is_empty());
    }

    /// `\include` 分章：含 `\bibdata` 的子 aux 也要跑，且主 aux 排在最前（上游口径）。
    #[test]
    fn sub_aux_files_with_bibdata_are_included_and_primary_comes_first() {
        let c = capture_with(&[
            ("main.aux", "\\relax\n\\@input{ch1.aux}\n\\bibdata{refs}\n"),
            ("ch1.aux", "\\relax\n\\citation{a}\n"),
            ("ch2.aux", "\\relax\n\\bibdata{ch2refs}\n"),
        ]);
        let got = aux_files_requesting_bibtex(&c, "main.aux");
        assert_eq!(got, vec!["main.aux".to_owned(), "ch2.aux".to_owned()]);
        assert!(!got.contains(&"ch1.aux".to_owned()), "无 \\bibdata 的章 aux 不该跑（避免噪音）");
    }

    /// biber 的检出信号是 `<stem>.run.xml` 里**真的**写 `<binary>biber</binary>`
    /// （上游 `check_biber_requirement`）；`backend=bibtex` 也写 `.run.xml`，但请求的是 bibtex。
    ///
    /// 阶段① review E2 的回归守卫：只看文件存在会把"参考文献已正常生成"的文档误报成需要 biber。
    #[test]
    fn biber_is_detected_by_binary_element_not_by_file_presence() {
        let with = capture_with(&[(
            "main.run.xml",
            "<requests><request><binary>biber</binary></request></requests>",
        )]);
        assert!(run_xml_requests_biber(&with, "main"));

        let bibtex_backend = capture_with(&[(
            "main.run.xml",
            "<requests><request><binary>bibtex</binary></request></requests>",
        )]);
        assert!(
            !run_xml_requests_biber(&bibtex_backend, "main"),
            "backend=bibtex 也写 run.xml，但它请求的是 bibtex —— 不许误报成 biber"
        );

        let no_run_xml = capture_with(&[("main.aux", "\\bibdata{refs}")]);
        assert!(!run_xml_requests_biber(&no_run_xml, "main"));
        // 读不到 / 没有闭合标签 → 不算（宁可漏报也不误报）
        assert!(!run_xml_binary_requests_biber("<binary>biber"));
        assert!(!run_xml_binary_requests_biber(""));
    }

    /// D3①：三类外部工具的提示只在**检出**时出现，顺序固定；`.idx`/`.glo` 按文件存在判。
    #[test]
    fn external_tool_notices_cover_the_three_nonexecutable_tools() {
        let all = capture_with(&[
            ("main.run.xml", "<request><binary>biber</binary></request>"),
            ("main.idx", ""),
            ("main.glo", ""),
        ]);
        let notices = external_tool_notices(&all, "main");
        assert_eq!(notices.len(), 3, "{notices:?}");
        assert!(notices[0].contains("biber"), "{}", notices[0]);
        assert!(notices[1].contains("makeindex"), "{}", notices[1]);
        assert!(notices[2].contains("glossaries"), "{}", notices[2]);

        // 普通文档（无外部工具签名）：零提示（不得无端吓用户）
        let plain = capture_with(&[("main.log", "This is XeTeX"), ("main.aux", "\\relax")]);
        assert!(external_tool_notices(&plain, "main").is_empty());
    }

    /// biber 声明文案必须与**内嵌形态的事实**一致：引擎不运行外部工具 ⇒ 不调用 biber、不产 `.bbl`；
    /// 同时点明"引用可能未解析"与可行动出路（不伪造能力、也不静默降级 —— ADR-0015 第 4 条）。
    ///
    /// 反向断言守住 T9 实测口径：**不得**出现子进程形态的「引擎调用外部 biber、缺失或版本不匹配才失败」。
    #[test]
    fn biber_notice_states_external_tool_and_nonresolution() {
        assert!(BIBER_NOTICE.contains("不运行外部工具"), "{}", BIBER_NOTICE);
        assert!(BIBER_NOTICE.contains("未解析"), "{}", BIBER_NOTICE);
        assert!(BIBER_NOTICE.contains("backend=bibtex"), "{}", BIBER_NOTICE);
        assert!(BIBER_NOTICE.contains("不会生成 .bbl"), "{}", BIBER_NOTICE);
        // T13 反向断言：内嵌形态不运行外部工具，不得沿用子进程口径。
        // 字面量拆开拼，免得本文件自己命中验收对这两句旧话的零命中门禁。
        let old_claim = ["会", "调用外部 biber"].concat();
        let engine_claim = ["引擎", "会调用"].concat();
        assert!(!BIBER_NOTICE.contains(&old_claim), "内嵌引擎不调用外部 biber：{}", BIBER_NOTICE);
        assert!(!BIBER_NOTICE.contains(&engine_claim), "{}", BIBER_NOTICE);
        // 警告文案（日志通道）同口径
        assert!(
            crate::BIBER_PASS_MISSING_NOTE.contains("可能未解析"),
            "{}",
            crate::BIBER_PASS_MISSING_NOTE
        );
        assert!(
            !crate::BIBER_PASS_MISSING_NOTE.contains("外部 biber 二进制"),
            "内嵌形态不需要外部 biber 二进制：{}",
            crate::BIBER_PASS_MISSING_NOTE
        );
        assert!(!crate::BIBER_PASS_MISSING_NOTE.contains(&old_claim));
    }

    /// D3②：超时证据文本 = `.log` + 去噪后的状态尾部；已上报页要能兜住尾部窗口漏掉的 `[N]`。
    #[test]
    fn timeout_evidence_merges_log_and_status_tail_and_observed_pages() {
        let text = timeout_evidence_text("log 里有 [12]\n", "[1mNote: 页 [13][0m\r\n\n", Some(14));
        assert!(text.contains("log 里有 [12]"), "日志要保留：{text}");
        assert!(text.contains("Note: 页 [13]"), "状态尾部要保留（ANSI/CR 已去）：{text}");
        assert!(!text.contains('\u{1b}'), "ANSI 必须去掉：{text:?}");
        assert!(!text.contains('\r'), "回车必须去掉：{text:?}");
        assert!(text.contains("[14]"), "已上报页要补成页标记（同一套解析）：{text}");
        assert_eq!(pages_typeset(&text), Some(14));

        // 尾部已经记到更大页码时不再补（不重复、不伪造前进）
        let text = timeout_evidence_text("", "[20]\n", Some(14));
        assert_eq!(pages_typeset(&text), Some(20));

        // 两个来源都空 ⇒ 空文本（调用方据此报"无页输出"）
        assert!(timeout_evidence_text("", "", None).is_empty());
    }

    /// D3②：超时条目必须带**证据化诊断**（不是只给一句"超时了"），并把协作式取消的性质说清。
    #[test]
    fn timeout_entry_carries_diagnosis_and_cooperative_cancel_wording() {
        let entry = timeout_entry(Duration::from_secs(120), true, Some(3), "[1] [2]\n", true);
        assert_eq!(entry.kind, ErrorKind::Timeout);
        assert!(entry.message.contains("Latteset 内嵌引擎编译超过 120 秒"), "{}", entry.message);
        assert!(entry.message.contains("无法强制结束"), "{}", entry.message);
        assert!(entry.message.contains("证据（引擎输出）"), "{}", entry.message);
        assert!(entry.message.contains("已排版到第 2 页"), "{}", entry.message);
        assert!(entry.message.contains("增量编译"), "{}", entry.message);
        let diag = entry.diagnosis.expect("超时必须有诊断");
        assert_eq!(diag.kind, DiagnosisKind::CompileTimeout, "有页输出 ⇒ 在推进，只是慢");
        assert!(diag.suggested_timeout_secs.is_some(), "有页输出时该给一键提高超时的建议");

        // 没有任何页输出 ⇒ 不武断说卡住（core 的 CompileTimeoutStalled 口径）
        let stalled = timeout_entry(Duration::from_secs(30), false, None, "", false);
        assert_eq!(stalled.diagnosis.expect("诊断").kind, DiagnosisKind::CompileTimeoutStalled);
        assert!(stalled.message.contains("仍在收尾"), "{}", stalled.message);
    }

    /// D7：源码版模板提示（`.ins`/`.dtx`）在失败路径保留语义，且只动"缺 `.cls`"那几条。
    #[test]
    fn enrich_source_release_hints_keeps_stage_one_semantics() {
        let mut errors = entries_from_log(
            "! LaTeX Error: File `thuthesis.cls' not found.\n",
            true,
        );
        assert!(!errors.is_empty(), "夹具必须解析出缺 .cls 错误");
        let candidates = vec!["thuthesis.ins".to_owned(), "README.md".to_owned()];
        let enriched = enrich_with_candidates(errors.clone(), &candidates);
        let hint = enriched[0].diagnosis.as_ref().and_then(|d| d.hint.clone()).expect("要有源码版模板提示");
        assert!(hint.contains("thuthesis.ins"), "要点名该编哪个文件：{hint}");
        assert!(hint.contains("xelatex"), "要给可执行命令：{hint}");

        // 项目里没有 .ins/.dtx ⇒ 提示保持原样（降级为泛化建议，不编造命令）
        let untouched = enrich_with_candidates(errors.clone(), &["README.md".to_owned()]);
        assert_eq!(
            untouched[0].diagnosis.as_ref().and_then(|d| d.hint.clone()),
            errors[0].diagnosis.as_ref().and_then(|d| d.hint.clone()),
            "没有源码版模板文件时不得改写提示"
        );

        // 无诊断 / 非缺 .cls 的错误原样返回
        errors.clear();
        assert!(enrich_with_candidates(errors, &candidates).is_empty());
    }

    /// D3③：页进度的产端 —— 捕获表里的 XDV 完整页数（不是"零页"、也不是 `[N]` 文本）。
    #[test]
    fn captured_pages_counts_complete_xdv_pages() {
        let c = capture_with_bytes(&[("main.xdv", tiny_xdv(4))]);
        assert_eq!(captured_pages(&c, "main.xdv"), 4);
        // 没有 XDV ⇒ 0（"还数不出来"，不是"零页"：调用方只在变大时才发事件）
        assert_eq!(captured_pages(&c, "nope.xdv"), 0);
        // 半页（缺最后一页的 eop + post）：只算完整页
        let mut half = tiny_xdv(2);
        half.pop(); // 去掉 post(248)
        half.pop(); // 去掉最后一页的 eop(140)
        let c = capture_with_bytes(&[("main.xdv", half)]);
        assert_eq!(captured_pages(&c, "main.xdv"), 1);
    }

    /// **编辑触发档的收敛预算**（2026-09-15）：三道边界都要钉住 —— 预算内且第 1 趟够快才允许
    /// 再跑（编辑后直接收敛成正确结果），否则停在草稿态、交给空闲收敛。
    #[test]
    fn quick_budget_allows_only_within_bounds() {
        let ms = Duration::from_millis;
        let fast = ms(400); // 28 页夹具的第 1 趟
        let slow = ms(1900); // 125 页 / 462 KB 夹具的第 1 趟（实测）
        assert!(quick_pass_allowed(1, fast, ms(400)), "第 1 趟快、时间没到 ⇒ 允许再跑");
        assert!(quick_pass_allowed(2, fast, ms(1500)), "第 1 趟快、还没到预算 ⇒ 允许再跑");
        assert!(!quick_pass_allowed(3, fast, ms(100)), "跑满 QUICK_MAX_PASSES ⇒ 不允许");
        assert!(!quick_pass_allowed(1, slow, ms(1900)), "第 1 趟就慢 ⇒ 不再多跑（大文档退化点）");
        assert!(!quick_pass_allowed(1, fast, ms(2000)), "预算到点即停（判据是 < 预算）");
        assert!(!quick_pass_allowed(1, fast, ms(9000)), "整轮超预算 ⇒ 停");
        // 门槛之间的关系：第 1 趟门槛必须是预算的一半，否则"慢文档退化"就没有余量。
        assert_eq!(QUICK_FIRST_PASS_MAX * 2, QUICK_CONVERGENCE_BUDGET);
        // 编辑触发档必须比 Full 更早收手，否则就不是"预算"了。
        assert!(QUICK_MAX_PASSES < MAX_TEX_PASSES);
        // 同值不是巧合：编辑触发档只要能在"那 2 s 等待"内收敛，就严格优于先落后再补一趟。
        assert_eq!(QUICK_CONVERGENCE_BUDGET, ms(2000), "必须与前端空闲收敛的 DELAY_MS 同值");
    }

    /// 收敛支持位必须与实现一致：bib 已支持、biber 不支持（内嵌不运行外部工具）、收敛**有条件**支持、
    /// 页哈希已支持。
    #[test]
    fn support_flags_match_the_implementation() {
        assert!(crate::BIB_PASS_SUPPORTED, "bib 趟已实现 ⇒ 该位必须为 true");
        assert!(
            !crate::BIBER_PASS_SUPPORTED,
            "biber 是外部程序、内嵌引擎不运行外部工具 ⇒ 仍不支持"
        );
        assert!(
            crate::CONVERGENCE_SUPPORTED,
            "重跑循环已实现（跑到中间产物稳定）⇒ 该位为 true；编辑触发档在预算内也收敛，\
             只有预算用尽或含 biber/makeindex/glossaries 的文档才退回 Quick"
        );
        assert!(
            crate::PAGE_HASH_SUPPORTED,
            "页哈希已接线（捕获表的 XDV → core::xdv::page_hashes）⇒ 该位为 true"
        );
    }

    /// 最小 XDV：pre + n 页（bop + 44 B 计数器/prev + 1 B 页体 + eop）+ post。
    /// 每页页体不同 ⇒ 每页哈希应当不同。
    fn tiny_xdv(pages: usize) -> Vec<u8> {
        let mut v = vec![247u8, 7];
        v.extend_from_slice(&[0u8; 12]);
        v.push(0);
        for i in 0..pages {
            v.push(139); // bop
            v.extend_from_slice(&[0u8; 44]);
            v.push(i as u8);
            v.push(140); // eop
        }
        v.push(248); // post
        v
    }

    /// **页哈希的接线**：捕获表里的 XDV → `core::xdv::page_hashes`。
    ///
    /// 与子进程档用同一个函数是硬要求（两套口径会让"换形态"被判成整篇都变了），
    /// 所以这里断言的是"走的是 core 那条路 + 页数/页级差异正确"。
    #[test]
    fn page_hashes_come_from_the_captured_xdv_via_core() {
        let c = capture_with_bytes(&[("main.xdv", tiny_xdv(3))]);
        let bytes = capture_bytes(&c, "main.xdv").expect("捕获表里应当有 XDV");
        let hashes = latteset_core::xdv::page_hashes(&bytes);
        assert_eq!(hashes.len(), 3, "3 页就该给 3 个哈希");
        assert_ne!(hashes[0], hashes[1], "页体不同 ⇒ 哈希必须不同");
        assert_ne!(hashes[1], hashes[2]);

        // 缺失 / 空 ⇒ 空表 = **无法判定**（不是"零页"）
        assert!(latteset_core::xdv::page_hashes(&[]).is_empty());
        assert!(capture_bytes(&c, "nope.xdv").is_none(), "没写过的名字要返回 None");
    }

    /// **A 的判据**（D-L4b，Quick/Full 共用）：页表逐页相同 + 磁盘 PDF 身份一致，缺一不可。
    ///
    /// 反例清单（任务书要求自证）：页数变、页序变、PDF 被手工改/替换/删除、旧 PDF 缺失、空表。
    #[test]
    fn reuse_pdf_requires_unchanged_pages_and_an_untouched_pdf() {
        let hashes = vec![1u64, 2, 3];
        assert!(should_reuse_pdf(&hashes, Some(&hashes), true), "逐页相同 + PDF 未动 ⇒ 可复用（Quick/Full 同判据）");
        assert!(!should_reuse_pdf(&hashes, None, true), "首轮没有上一次的哈希 ⇒ 不复用");
        assert!(!should_reuse_pdf(&hashes, Some(&[9, 9, 9]), true), "页变了 ⇒ 不复用");
        assert!(
            !should_reuse_pdf(&hashes, Some(&[1, 2]), true),
            "页数变了 ⇒ 不复用（prev != cur）"
        );
        assert!(
            !should_reuse_pdf(&hashes, Some(&[3, 2, 1]), true),
            "页序变了 ⇒ 逐页哈希序列不同 ⇒ 不复用"
        );
        assert!(!should_reuse_pdf(&hashes, Some(&hashes), false), "PDF 被手改/替换/删除 ⇒ 必须转换");
        assert!(!should_reuse_pdf(&[], Some(&[]), true), "空表是'无法判定'，不得当成'零页相同'");
    }

    /// **PDF 身份记录**：往返可解析；磁盘 PDF 被手工改/删除后必须判为"不可复用"。
    ///
    /// 这正是 Full 复用新增的那道判据的可判定证据（页哈希相同 ≠ 磁盘 PDF 没被动过）。
    #[test]
    fn pdf_identity_detects_manual_edits_and_missing_files() {
        let dir = std::env::temp_dir().join(format!(
            "latteset-tectonic-pdfid-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let pdf = dir.join("main.pdf");
        let cache = pdf_identity_cache_path(&dir, "main");
        std::fs::write(&pdf, b"%PDF-1.5 original").expect("写 PDF 夹具");

        // ① 转换成功后记身份 ⇒ 下一轮可复用。
        let id = pdf_identity(&pdf).expect("取身份");
        std::fs::write(&cache, format_pdf_identity(&id)).expect("写身份记录");
        assert_eq!(parse_pdf_identity(&format_pdf_identity(&id)), Some(id), "身份记录必须可往返");
        assert!(pdf_unchanged_since_we_wrote_it(&pdf, &cache), "刚写出的 PDF ⇒ 身份一致");

        // ② 用户手工改 PDF（内容/大小变）⇒ 身份不一致 ⇒ 不复用。
        std::fs::write(&pdf, b"%PDF-1.5 hand edited, longer").expect("手改 PDF");
        assert!(!pdf_unchanged_since_we_wrote_it(&pdf, &cache), "PDF 被手工改 ⇒ 必须重新转换");

        // ③ 同长度覆盖也要能发现（mtime 变了；写后小睡确保时间戳粒度不会吃掉差异）。
        std::fs::write(&pdf, b"%PDF-1.5 hand edited, longer").expect("同长度覆盖");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&pdf, b"%PDF-1.5 hand edited, longer").expect("同长度覆盖 2");
        assert!(
            !pdf_unchanged_since_we_wrote_it(&pdf, &cache),
            "同长度但被改过（mtime 变）⇒ 不复用"
        );

        // ④ 旧 PDF 被删除 / 没有身份记录（老项目/清过 tmp）⇒ 保守转换。
        std::fs::remove_file(&pdf).expect("删 PDF");
        assert!(!pdf_unchanged_since_we_wrote_it(&pdf, &cache), "PDF 缺失 ⇒ 必须转换");
        std::fs::write(&pdf, b"%PDF-1.5 original").expect("重建 PDF");
        let _ = std::fs::remove_file(&cache);
        assert!(!pdf_unchanged_since_we_wrote_it(&pdf, &cache), "缺身份记录 ⇒ 保守转换一次");

        // ⑤ 损坏/老格式身份记录 ⇒ 当"没有记录"（不猜）。
        std::fs::write(&cache, "not-a-version\n").expect("写坏记录");
        assert!(!pdf_unchanged_since_we_wrote_it(&pdf, &cache));
        assert_eq!(parse_pdf_identity(""), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 重跑判据只覆盖会被回读的中间产物（不做无谓的大文件摘要）。
    #[test]
    fn rerun_snapshot_covers_read_back_intermediates_only() {
        let c = capture_with(&[
            ("main.aux", "\\relax\n\\bibcite{a}{1}\n"),
            ("main.toc", "\\contentsline{section}{A}{1}\n"),
            ("main.bbl", "\\begin{thebibliography}{1}\n"),
            ("main.pdf", "%PDF-1.5 很大但不会被回读"),
            ("main.xdv", "xdv"),
            ("main.log", "log"),
        ]);
        let snap = rerun_snapshot(&c);
        let names: Vec<&str> = snap.keys().map(String::as_str).collect();
        assert!(names.contains(&"main.aux"), "{names:?}");
        assert!(names.contains(&"main.toc"), "{names:?}");
        assert!(names.contains(&"main.bbl"), "{names:?}");
        for excluded in ["main.pdf", "main.xdv", "main.log"] {
            assert!(!names.contains(&excluded), "{excluded} 不该进重跑判据：{names:?}");
        }
    }

    /// 判据本身：内容变了 ⇒ 摘要变 ⇒ 触发重跑；内容不变 ⇒ 不重跑（收敛）。
    #[test]
    fn rerun_snapshot_changes_only_when_content_changes() {
        let c = capture_with(&[("main.aux", "\\relax\n\\citation{a}\n")]);
        let first = rerun_snapshot(&c);
        assert_eq!(rerun_snapshot(&c), first, "内容没动就不该判为变化（否则会无限重跑）");

        {
            let mut g = c.lock().unwrap_or_else(|e| e.into_inner());
            g.files.insert("main.aux".to_owned(), b"\\relax\n\\bibcite{a}{1}\n".to_vec());
        }
        assert_ne!(rerun_snapshot(&c), first, "aux 变了必须判为变化（否则引用永远解析不出来）");
    }

    // ---- bib 跳过（方案 §6.4 ④）----

    /// **递归预热**：`\include` 分章的子目录中间产物也要进捕获表，且键用正斜杠。
    ///
    /// 不递归的后果在 28 页 8 章档上实测是"每轮必多跑一趟排版"：那些 aux 每趟都被判成"新出现"。
    #[test]
    fn seeding_is_recursive_and_uses_forward_slash_keys() {
        let dir = BibTempDir::new("seed");
        std::fs::create_dir_all(dir.0.join("chapters")).expect("建子目录");
        std::fs::write(dir.0.join("main.aux"), b"\\bibdata{refs}\n").expect("写夹具");
        std::fs::write(dir.0.join("chapters/ch01.aux"), b"\\citation{a}\n").expect("写夹具");
        std::fs::write(dir.0.join("main.pdf"), b"%PDF").expect("写夹具");

        let c = capture_with(&[]);
        seed_previous_intermediates(&c, &dir.0);
        let keys: Vec<String> = c.lock().unwrap_or_else(|e| e.into_inner()).files.keys().cloned().collect();
        assert!(keys.contains(&"main.aux".to_owned()), "{keys:?}");
        assert!(
            keys.contains(&"chapters/ch01.aux".to_owned()),
            "子目录里的中间产物必须预热（键用正斜杠，与引擎写的名字一致）：{keys:?}"
        );
        assert!(!keys.iter().any(|k| k.ends_with(".pdf")), "`.pdf` 不该进捕获表：{keys:?}");
    }
    /// 临时项目目录（随用随建、Drop 时递归删）。
    struct BibTempDir(PathBuf);

    impl BibTempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("latteset-tectonic-bibsig-{tag}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("建临时目录");
            Self(dir)
        }
        fn write(&self, rel: &str, body: &str) {
            std::fs::write(self.0.join(rel), body).expect("写夹具");
        }
    }

    impl Drop for BibTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 主 aux 只有 `\bibdata`/`\bibstyle`，`\citation` 在**章 aux**（`\include` 分章）。
    fn split_aux_capture() -> SharedCapture {
        capture_with(&[
            (
                "main.aux",
                "\\relax\n\\@input{chapters/ch01.aux}\n\\bibstyle{plain}\n\\bibdata{refs}\n",
            ),
            ("chapters/ch01.aux", "\\relax\n\\citation{ref1}\n\\citation{ref2}\n"),
        ])
    }

    /// **引用集合在章 aux 里**：签名必须跟 `\@input` 闭包，否则新增一条 `\cite` 会被判成"没变"，
    /// `.bbl` 少一条条目而排版趟只报 `Citation undefined` 警告 —— 静默的错误输出。
    #[test]
    fn bib_signature_follows_the_input_closure() {
        let dir = BibTempDir::new("closure");
        dir.write("refs.bib", "@book{ref1, title={A}}\n");
        let auxes = vec!["main.aux".to_owned()];

        let before = bib_signature(&split_aux_capture(), &auxes, &dir.0).expect("签名");
        // 章 aux 里多一条引用 ⇒ 签名必须变
        let after_capture = split_aux_capture();
        {
            let mut g = after_capture.lock().unwrap_or_else(|e| e.into_inner());
            g.files.insert(
                "chapters/ch01.aux".to_owned(),
                b"\\relax\n\\citation{ref1}\n\\citation{ref2}\n\\citation{ref3}\n".to_vec(),
            );
        }
        let after = bib_signature(&after_capture, &auxes, &dir.0).expect("签名");
        assert_ne!(before.commands, after.commands, "新增 \\cite 必须改变签名");

        // 与 bibtex 无关的 aux 内容变化**不该**改变签名（否则每次改正文都白跑 bibtex）
        let toc_capture = split_aux_capture();
        {
            let mut g = toc_capture.lock().unwrap_or_else(|e| e.into_inner());
            g.files.insert(
                "chapters/ch01.aux".to_owned(),
                b"\\relax\n\\@writefile{toc}{\\contentsline {section}{x}{9}}\n\\citation{ref1}\n\\citation{ref2}\n".to_vec(),
            );
        }
        assert_eq!(
            before.commands,
            bib_signature(&toc_capture, &auxes, &dir.0).expect("签名").commands,
            "目录页码变了不该触发 bibtex（那是排版趟的事）"
        );
    }

    /// `.bib` 的状态进了签名：内容变（size 变）⇒ 签名变；`.bib` 不在项目磁盘上 ⇒ **判不出来**。
    #[test]
    fn bib_signature_tracks_database_state_and_fails_open() {
        let dir = BibTempDir::new("dbstate");
        dir.write("refs.bib", "@book{ref1, title={A}}\n");
        let c = split_aux_capture();
        let auxes = vec!["main.aux".to_owned()];
        let before = bib_signature(&c, &auxes, &dir.0).expect("签名");
        assert_eq!(before.databases.len(), 1);
        assert_eq!(before.databases[0].0, "refs.bib");

        dir.write("refs.bib", "@book{ref1, title={A}}\n@book{ref2, title={B}}\n");
        let after = bib_signature(&c, &auxes, &dir.0).expect("签名");
        assert_ne!(before.databases, after.databases, "`.bib` 变了必须反映到签名里");

        // 读不到 `.bib`（bundle 提供 / 路径展开）⇒ None ⇒ 调用方不跳过
        let empty = BibTempDir::new("nodir");
        assert!(bib_signature(&c, &auxes, &empty.0).is_none(), "判不出来就不能给签名");
    }

    /// 跳过判定：**三件事同时成立**才跳；`.bbl` 缺失一律不跳（没有产物可复用）。
    #[test]
    fn bib_pass_skips_only_on_a_matching_signature_with_bbl_present() {
        let sig = BibSignature { commands: 7, databases: vec![("refs.bib".into(), 1, 2)] };
        let other = BibSignature { commands: 8, databases: vec![("refs.bib".into(), 1, 2)] };

        assert!(bib_pass_skippable(Some(&sig), Some(&sig), true));
        assert!(!bib_pass_skippable(Some(&sig), Some(&other), true), "签名不同必须重跑");
        assert!(!bib_pass_skippable(Some(&sig), None, true), "没有缓存必须重跑（首编）");
        assert!(!bib_pass_skippable(Some(&sig), Some(&sig), false), "`.bbl` 不在必须重跑");
        assert!(!bib_pass_skippable(None, Some(&sig), true), "判不出来必须重跑");
    }

    /// 缓存文本的往返：格式错一律当"没有缓存"（⇒ 重跑），不静默跳过。
    #[test]
    fn bib_signature_text_roundtrip_and_rejects_junk() {
        let sig = BibSignature {
            commands: 0xdead_beef,
            databases: vec![("refs.bib".into(), 1_700_000_000_123_456_789, 2369)],
        };
        assert_eq!(BibSignature::parse(&sig.format()).as_ref(), Some(&sig));

        for junk in ["", "v2\n", "v1\ncommands\tzz\n", "v1\ndb\trefs.bib\t1\n", "v1\nwhat\t1\n"] {
            assert!(BibSignature::parse(junk).is_none(), "{junk:?} 不该被当成有效缓存");
        }
        // 名字里带制表符也不会错位（名字取前 n-2 段）
        let weird = BibSignature { commands: 1, databases: vec![("a\tb.bib".into(), 5, 6)] };
        assert_eq!(BibSignature::parse(&weird.format()).as_ref(), Some(&weird));
    }

    // ---------------------------------------------------------------- 真编（`#[ignore]`）

    use latteset_core::project::DirEntry;
    use latteset_core::scheduler::NoProgress;

    /// 极简 `FileSystem`（真编用例专用，与 `examples/bench.rs` 同一套）：runner 只经 `read_bytes`
    /// 读根文件、`exists` 看上一趟的 `.aux`，其余输入走自持 I/O 层 ⇒ 直读 `std::fs` 即可。
    struct LocalFs;

    #[async_trait]
    impl FileSystem for LocalFs {
        async fn read_dir(&self, path: &Path) -> std::io::Result<Vec<DirEntry>> {
            let mut out = Vec::new();
            for e in std::fs::read_dir(path)? {
                let e = e?;
                out.push(DirEntry { path: e.path(), is_dir: e.file_type()?.is_dir() });
            }
            Ok(out)
        }
        async fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
            std::fs::read_to_string(path)
        }
        async fn read_bytes(&self, path: &Path) -> std::io::Result<Vec<u8>> {
            std::fs::read(path)
        }
        async fn canonicalize(&self, path: &Path) -> std::io::Result<PathBuf> {
            std::fs::canonicalize(path)
        }
        async fn is_dir(&self, path: &Path) -> std::io::Result<bool> {
            Ok(path.is_dir())
        }
        async fn exists(&self, path: &Path) -> std::io::Result<bool> {
            Ok(path.exists())
        }
        async fn write(&self, path: &Path, contents: &str) -> std::io::Result<()> {
            std::fs::write(path, contents)
        }
        async fn create_dir(&self, path: &Path) -> std::io::Result<()> {
            std::fs::create_dir(path)
        }
        async fn remove_file(&self, path: &Path) -> std::io::Result<()> {
            std::fs::remove_file(path)
        }
        async fn remove_dir_all(&self, path: &Path) -> std::io::Result<()> {
            std::fs::remove_dir_all(path)
        }
        async fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            std::fs::rename(from, to)
        }
    }

    /// 记录型反馈通道（验证 D3①/③ 的产端真的被调用）。
    #[derive(Default)]
    struct RecordingProgress {
        pages: Mutex<Vec<u32>>,
        notices: Mutex<Vec<String>>,
        partial_pages: Mutex<Vec<u32>>,
    }

    impl CompileProgress for RecordingProgress {
        fn pages(&self, pages: u32) {
            self.pages.lock().unwrap_or_else(|e| e.into_inner()).push(pages);
        }
        fn notice(&self, msg: &str) {
            self.notices.lock().unwrap_or_else(|e| e.into_inner()).push(msg.to_owned());
        }
        fn partial_pdf(&self, _path: &Path, pages: u32) {
            self.partial_pages.lock().unwrap_or_else(|e| e.into_inner()).push(pages);
        }
    }

    /// **真编**（`#[ignore]`，本机夹具）：D3①/D3③ 的产端端到端验证 + 超时证据路径。
    ///
    /// 闸门 = PLAN [D6] 口径「编进来 + 有可用 bundle」：本机夹具 `test_file/tectonic-bundle`
    /// （424 文件 / 自带 SHA256SUM，被 gitignore）存在才跑；CI 无夹具时用例自行跳过。
    /// 缓存落在**工作区**（`test_file/tmp/tectonic-real-compile/cache`）—— 本会话写宿主
    /// `%TEMP%`/用户缓存可能被拒，且不该污染用户的真实 Tectonic 缓存。
    ///
    /// 跑法（必须带 vcpkg 环境）：
    /// `pwsh -NoProfile -File scripts/with-tectonic-lib.ps1 -Mode check` 之后
    /// `cargo test -p latteset-tectonic --lib -- --ignored real_compile`
    #[tokio::test]
    #[ignore = "真编：需要本机 test_file/tectonic-bundle 夹具（gitignore；CI 用 bundle 缓存夹具）"]
    async fn real_compile_with_local_bundle_fixture() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("仓库根");
        // Windows 的 `canonicalize()` 带 `\\?\` verbatim 前缀；拼 `file:///` URL 时必须剥掉
        // （上游会把 `?` 当 URL 的一部分 ⇒ "failed to parse local path"）。
        let repo_url = {
            let s = repo.to_string_lossy().replace('\\', "/");
            s.strip_prefix("//?/").map(str::to_owned).unwrap_or(s)
        };
        let bundle_dir = repo.join("test_file/tectonic-bundle");
        if !bundle_dir.join("SHA256SUM").is_file() {
            eprintln!("跳过真编：本机没有 {} 夹具（gitignore）", bundle_dir.display());
            return;
        }
        let work = repo.join("test_file/tmp/tectonic-real-compile");
        let _ = std::fs::remove_dir_all(&work);
        let proj = work.join("proj");
        std::fs::create_dir_all(&proj).expect("建项目目录");
        let runner = TectonicLibRunner::new(Arc::new(LocalFs), Arc::new(NoProgress))
            .with_bundle(BundleSource::Explicit(format!(
                "file:///{repo_url}/test_file/tectonic-bundle"
            )))
            .with_cache_dir(work.join("cache"));

        // ① 普通 1 页文档：成功 + 1 页 + 页进度产端真的被调用。
        std::fs::write(
            proj.join("main.tex"),
            "\\documentclass{article}\n\\begin{document}\nHello Latteset.\n\\end{document}\n",
        )
        .expect("写夹具");
        let progress = Arc::new(RecordingProgress::default());
        // 反馈通道要在构造 runner 时注入（真编用例专用；产品装配点由 T4/T5 负责）。
        let runner = TectonicLibRunner { progress: progress.clone(), ..runner };
        let outcome = runner
            .compile(
                CompileRequest {
                    root_file: proj.join("main.tex"),
                    project_root: proj.clone(),
                    timeout: Duration::from_secs(120),
                    kind: CompileKind::Full,
                },
                CancellationToken::new(),
            )
            .await;
        match outcome {
            CompileOutcome::Success { pdf_path, page_hashes, .. } => {
                assert!(pdf_path.is_file(), "PDF 必须落在项目根：{}", pdf_path.display());
                assert_eq!(page_hashes.len(), 1, "1 页文档要出 1 个页哈希");
                let pdf = std::fs::read(&pdf_path).expect("读 PDF");
                assert!(pdf.starts_with(b"%PDF"), "产物必须是 PDF");
            }
            other => panic!("真编应当成功，实际：{other:?}"),
        }
        assert_eq!(
            progress.pages.lock().unwrap_or_else(|e| e.into_inner()).last().copied(),
            Some(1),
            "D3③：趟边界应当上报页进度"
        );

        // ② 外部工具提示（D3①）的端到端接线：上一趟留下的 `.idx` 会被预热进捕获表
        //    （`RERUN_EXTENSIONS` 含 `.idx`），成功路径必须据此发"索引不会自动生成"的 notice。
        //    （本机最小 bundle 没有 makeidx.sty，所以用"上一趟的产物"造出同一判据，而不是再装宏包。）
        std::fs::write(proj.join("tmp/main.idx"), "\\indexentry{foo}{1}\n").expect("写 .idx 夹具");
        let outcome = runner
            .compile(
                CompileRequest {
                    root_file: proj.join("main.tex"),
                    project_root: proj.clone(),
                    timeout: Duration::from_secs(120),
                    kind: CompileKind::Full,
                },
                CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(outcome, CompileOutcome::Success { .. }),
            "带 `.idx` 的文档仍应编译成功（索引只是不会自动生成），实际：{outcome:?}"
        );
        let notices = progress.notices.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert!(
            notices.iter().any(|n| n.contains("makeindex")),
            "D3①：检出 `.idx` 必须发 progress.notice，实际：{notices:?}"
        );

        // ③ 超时路径：极短超时 ⇒ Timeout，且证据化文案（协作式取消 + 诊断）在。
        let outcome = runner
            .compile(
                CompileRequest {
                    root_file: proj.join("main.tex"),
                    project_root: proj.clone(),
                    timeout: Duration::from_millis(1),
                    kind: CompileKind::Full,
                },
                CancellationToken::new(),
            )
            .await;
        match outcome {
            CompileOutcome::Timeout { entry } => {
                assert_eq!(entry.kind, ErrorKind::Timeout);
                assert!(entry.message.contains("Latteset 内嵌引擎编译超过"), "{}", entry.message);
                assert!(entry.message.contains("无法强制结束"), "{}", entry.message);
                assert!(entry.diagnosis.is_some(), "超时必须带证据化诊断");
            }
            other => panic!("极短超时应当返回 Timeout，实际：{other:?}"),
        }

        let _ = std::fs::remove_dir_all(&work);
    }

    // ---------------------------------------------------------------- 首启 format 预热（T18）

    // 预热**计划**（本地主动 / 在线零网络判定）的纯函数用例在 `bundle::tests`
    // （`prewarm_plan_*`）：放那边才能与在线缓存的标记布局一起测，且与 feature 无关。

    /// T18 缺陷修复：**在线源 + 冷缓存**必须在**零网络、零写**下返回 `SkippedNoBundle`。
    ///
    /// 回归的是 `-Mode test`（4 包同建、`network-bundle` 特性被 server/src-tauri 打开）下的红：
    /// 上游 `detect_bundle` 对 http 源在缓存冷时会联网取 digest（~8s）并建 `data/` 目录。
    /// 本用例对 `Default` 与显式在线 URL 都断言：结果 Skip、耗时 ≈0、缓存目录**未被创建**；
    /// 不依赖网络可达性（无论特性开关/有网无网都应通过）。
    #[test]
    fn prewarm_online_cold_cache_skips_without_network_or_cache_writes() {
        let dir = std::env::temp_dir()
            .join(format!("latteset-tectonic-prewarm-online-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let cache = dir.join("cache");

        let started = Instant::now();
        let default_outcome = prewarm_format(&BundleSource::Default, &cache);
        let explicit_outcome = prewarm_format(
            &BundleSource::Explicit("https://example.invalid/default_bundle_v33.tar".into()),
            &cache,
        );
        let elapsed = started.elapsed();
        eprintln!("T18 修复：在线源冷缓存两次预判定耗时 {elapsed:?}（要求 ≈0ms、无网络）");

        assert!(
            matches!(default_outcome, PrewarmOutcome::SkippedNoBundle),
            "在线默认源冷缓存必须跳过（不得联网）：{default_outcome:?}"
        );
        assert!(
            matches!(explicit_outcome, PrewarmOutcome::SkippedNoBundle),
            "在线显式源冷缓存必须跳过（不得联网）：{explicit_outcome:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "在线冷缓存判定必须零网络（耗时 {elapsed:?}；联网取 digest 实测 ~8s）"
        );
        assert!(!cache.exists(), "零网络判定不得创建/污染缓存目录：{}", cache.display());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T18：预热失败必须**静默**且**不污染缓存**（半成品会被首编当成"缓存命中"）。
    #[test]
    fn prewarm_failure_is_silent_and_does_not_pollute_cache() {
        let dir = std::env::temp_dir()
            .join(format!("latteset-tectonic-prewarm-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let missing = dir.join("no-such-bundle.zip");
        let cache = dir.join("cache");
        match prewarm_format(&BundleSource::Shipped(missing), &cache) {
            PrewarmOutcome::Failed(msg) => {
                assert!(msg.contains("内置") || msg.contains("不存在"), "失败文案要可读：{msg}");
            }
            other => panic!("内置集缺失必须 Failed（静默失败）：{other:?}"),
        }
        let formats = cache.join("formats");
        let polluted = formats.is_dir()
            && std::fs::read_dir(&formats).map(|mut it| it.next().is_some()).unwrap_or(false);
        assert!(!polluted, "预热失败不得留下任何 .fmt（含半成品）");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T18：预热闸门 —— 编译侧在 `Running` 期间会被唤醒式等待，不会永久阻塞。
    #[test]
    fn prewarm_gate_wakes_waiting_compilers() {
        let gate = prewarm_gate();
        *gate.phase.lock().unwrap_or_else(|e| e.into_inner()) = GatePhase::Running;
        let started = Instant::now();
        let waiter = std::thread::spawn(|| {
            wait_for_prewarm();
            Instant::now()
        });
        std::thread::sleep(Duration::from_millis(80));
        *gate.phase.lock().unwrap_or_else(|e| e.into_inner()) = GatePhase::Done;
        gate.cv.notify_all();
        let woke = waiter.join().expect("预热等待线程");
        let waited = woke.duration_since(started);
        *gate.phase.lock().unwrap_or_else(|e| e.into_inner()) = GatePhase::Idle;
        assert!(waited >= Duration::from_millis(60), "编译侧必须真的等到 Running 结束：{waited:?}");
        assert!(waited < Duration::from_secs(5), "不应长期阻塞：{waited:?}");
    }
    /// T18 **真编**（`#[ignore]`）：预热生成 format 后，首编必须**命中缓存**（省掉 initex 趟），
    /// 且编译结果与未预热逐页一致（同一页哈希口径）。
    #[tokio::test]
    #[ignore = "真编：需要本机 test_file/tectonic-bundle 夹具（gitignore）"]
    async fn prewarm_then_first_compile_hits_format_cache() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("仓库根");
        let repo_url = {
            let s = repo.to_string_lossy().replace('\\', "/");
            s.strip_prefix("//?/").map(str::to_owned).unwrap_or(s)
        };
        let bundle_dir = repo.join("test_file/tectonic-bundle");
        if !bundle_dir.join("SHA256SUM").is_file() {
            eprintln!("跳过预热真编：本机没有 {} 夹具（gitignore）", bundle_dir.display());
            return;
        }
        let bundle = BundleSource::Explicit(format!("file:///{repo_url}/test_file/tectonic-bundle"));
        let work = repo.join("test_file/tmp/tectonic-prewarm-test");
        let _ = std::fs::remove_dir_all(&work);
        let proj = work.join("proj");
        std::fs::create_dir_all(&proj).expect("建项目目录");
        std::fs::write(
            proj.join("main.tex"),
            "\\documentclass{article}\n\\begin{document}\nPrewarm.\n\\end{document}\n",
        )
        .expect("写夹具");
        let make_runner = |cache: PathBuf| {
            TectonicLibRunner::new(Arc::new(LocalFs), Arc::new(NoProgress))
                .with_bundle(bundle.clone())
                .with_cache_dir(cache)
        };
        let make_req = || CompileRequest {
            root_file: proj.join("main.tex"),
            project_root: proj.clone(),
            timeout: Duration::from_secs(180),
            kind: CompileKind::Full,
        };

        // ① 冷缓存首编（自行生成 format）作为对照。
        let cold_started = Instant::now();
        let cold = make_runner(work.join("cache-cold"))
            .compile(make_req(), CancellationToken::new())
            .await;
        let cold_ms = cold_started.elapsed();
        let cold_hashes = match cold {
            CompileOutcome::Success { page_hashes, .. } => page_hashes,
            other => panic!("冷缓存首编应当成功：{other:?}"),
        };

        // ② 后台预热到**另一个空缓存**（产品场景：启动时缓存里还没有 .fmt）。
        let warm_cache = work.join("cache-warm");
        let prewarm_started = Instant::now();
        let outcome = prewarm_format(&bundle, &warm_cache);
        let prewarm_ms = prewarm_started.elapsed();
        assert!(
            matches!(outcome, PrewarmOutcome::Generated),
            "空缓存预热应当实际生成：{outcome:?}"
        );
        assert_eq!(
            prewarm_format(&bundle, &warm_cache),
            PrewarmOutcome::AlreadyCached,
            "二次预热必须命中已有缓存（不得重复生成）"
        );
        let fmt_count = std::fs::read_dir(warm_cache.join("formats"))
            .expect("formats 目录")
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == "fmt"))
            .count();
        assert_eq!(fmt_count, 1, "预热必须产出一份 .fmt");

        // ③ 预热后首编：命中缓存 ⇒ 省掉 initex 趟；结果与冷编逐页一致。
        let warm_started = Instant::now();
        let warm = make_runner(warm_cache)
            .compile(make_req(), CancellationToken::new())
            .await;
        let warm_ms = warm_started.elapsed();
        let warm_hashes = match warm {
            CompileOutcome::Success { page_hashes, .. } => page_hashes,
            other => panic!("预热后首编应当成功：{other:?}"),
        };
        assert_eq!(warm_hashes, cold_hashes, "预热与否必须逐页一致（同一页哈希口径）");
        assert!(
            warm_ms + Duration::from_millis(150) < cold_ms,
            "预热后首编应当省掉 initex 趟：cold={cold_ms:?} warm={warm_ms:?}（prewarm={prewarm_ms:?}）"
        );
        eprintln!(
            "T18 真编：prewarm={prewarm_ms:?} cold_first_compile={cold_ms:?} warm_first_compile={warm_ms:?} pages={}",
            cold_hashes.len()
        );
        let _ = std::fs::remove_dir_all(&work);
    }

    /// T19 阻断项真编（`#[ignore]`，**不经 `LATTESET_TECTONIC_BUNDLE`/Explicit**）：
    /// 用 [`BundleSource::Shipped`] + **canonicalize 后的 verbatim 路径**（release GUI 的真实形态：
    /// `\\?\E:\…\tectonic-bundle.zip`）直接编译；修复前这条路径在 `path_to_file_url` 处失败
    /// （`failed to parse local path`），修复后必须能正常出 PDF。
    #[tokio::test]
    #[ignore = "真编：需要随包 bundle（src-tauri/resources/tectonic-bundle.zip 或 test_file/tectonic-bundle）"]
    async fn shipped_bundle_compiles_through_verbatim_path() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("仓库根");
        let candidates = [
            repo.join("src-tauri/resources/tectonic-bundle.zip"),
            repo.join("src-tauri/target/release/tectonic-bundle.zip"),
            repo.join("test_file/tectonic-bundle"),
        ];
        let Some(shipped) = candidates.iter().find(|p| p.exists()) else {
            eprintln!("跳过 Shipped 真编：本机没有随包 bundle 产物（gitignore）");
            return;
        };
        // release 实况：资源解析给出的是 canonicalize 后的 `\\?\…` 形态（Windows）。
        let shipped = shipped.canonicalize().expect("canonicalize 随包 bundle");
        let work = repo.join("test_file/tmp/tectonic-shipped-test");
        let _ = std::fs::remove_dir_all(&work);
        let proj = work.join("proj");
        std::fs::create_dir_all(&proj).expect("建项目目录");
        std::fs::write(
            proj.join("main.tex"),
            "\\documentclass{article}\n\\begin{document}\nShipped bundle.\n\\end{document}\n",
        )
        .expect("写夹具");
        let runner = TectonicLibRunner::new(Arc::new(LocalFs), Arc::new(NoProgress))
            .with_bundle(BundleSource::Shipped(shipped.clone()))
            .with_cache_dir(work.join("cache"));
        let outcome = runner
            .compile(
                CompileRequest {
                    root_file: proj.join("main.tex"),
                    project_root: proj.clone(),
                    timeout: Duration::from_secs(180),
                    kind: CompileKind::Full,
                },
                CancellationToken::new(),
            )
            .await;
        match outcome {
            CompileOutcome::Success { pdf_path, page_hashes, .. } => {
                assert!(pdf_path.is_file(), "PDF 必须落在项目根：{}", pdf_path.display());
                let pdf = std::fs::read(&pdf_path).expect("读 PDF");
                assert!(pdf.starts_with(b"%PDF"), "产物必须是 PDF");
                assert_eq!(page_hashes.len(), 1, "1 页文档要出 1 个页哈希");
                eprintln!(
                    "T19 Shipped 真编：bundle={}（canonical={}）pages={}",
                    shipped.display(),
                    shipped.display(),
                    page_hashes.len()
                );
            }
            other => panic!(
                "Shipped 分支（verbatim 路径 {}）必须能编译成功：{other:?}",
                shipped.display()
            ),
        }
        let _ = std::fs::remove_dir_all(&work);
    }
