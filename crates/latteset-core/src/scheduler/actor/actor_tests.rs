//! actor 主循环单元测试（模块拆分：自 actor.rs 逐字外移，仍为 actor 子模块故 `use super::*` 不变）。

    use super::*;
    // PathBuf 只被测试用例用到（生产代码里不再直接构造路径），所以 import 放在测试模块内，
    // 避免 lib 目标出现 unused import 警告。
    use std::path::PathBuf;
    use crate::testutil::{event_log_emitter, wait_until, EventLog, FakeRunner};
    use crate::types::{ErrorKind, FailureKind};
    use std::sync::Arc;
    use std::time::Duration;

    fn req(name: &str) -> CompileRequest {
        CompileRequest {
            root_file: PathBuf::from(name),
            project_root: PathBuf::from("proj"),
            timeout: Duration::from_secs(120),
            // 测试默认用 Full（既有断言期望 draft:false）；Quick 有专门用例
            kind: CompileKind::Full,
        }
    }

    /// 编辑触发的草稿请求（roadmap ㉘）。
    fn quick_req(name: &str) -> CompileRequest {
        CompileRequest {
            kind: CompileKind::Quick,
            ..req(name)
        }
    }

    fn error_entry(msg: &str) -> ErrorEntry {
        ErrorEntry {
            message: msg.into(),
            file: None,
            line: None,
            kind: ErrorKind::ContentError,
            diagnosis: None,
        }
    }

    /// 超时条目（roadmap ㉕）：`kind = Timeout`，实际由 runner 现场构造（含诊断）。
    fn timeout_entry(msg: &str) -> ErrorEntry {
        ErrorEntry {
            message: msg.into(),
            file: None,
            line: None,
            kind: ErrorKind::Timeout,
            diagnosis: None,
        }
    }

    /// 启动调度器 + 收集器 + 假 runner。
    fn setup(runner: FakeRunner) -> (SchedulerHandle, Arc<EventLog>, Arc<FakeRunner>) {
        let runner = Arc::new(runner);
        let log = Arc::new(EventLog::new());
        let (handle, scheduler) = Scheduler::create(runner.clone(), event_log_emitter(log.clone()));
        tokio::spawn(scheduler.run());
        (handle, log, runner)
    }

    fn running_dto() -> CompileStatusDto {
        CompileStatusDto {
            phase: CompilePhase::Running,
            kind: None,
            draft: false,
        }
    }

    fn success_dto() -> CompileStatusDto {
        CompileStatusDto {
            phase: CompilePhase::Success,
            kind: None,
            draft: false,
        }
    }

    fn failed_dto(kind: FailureKind) -> CompileStatusDto {
        CompileStatusDto {
            phase: CompilePhase::Failed,
            kind: Some(kind),
            draft: false,
        }
    }

    // ---- roadmap ㉘：草稿强度必须贯穿事件 ----

    #[tokio::test]
    async fn quick_request_marks_draft_in_every_status() {
        let (h, log, _) = setup(FakeRunner::with_results(vec![CompileOutcome::Success {
            pdf_path: PathBuf::from("proj/main.pdf"),
            kind: CompileKind::Quick,
        page_hashes: Vec::new() }]));
        h.compile(quick_req("main.tex"));
        wait_until(|| log.statuses().len() >= 2).await;
        let st = log.statuses();
        assert_eq!(st.len(), 2);
        // Running 与 Success 都必须带 draft=true，否则前端会在收敛前误清「引用待更新」
        assert!(st.iter().all(|s| s.draft), "草稿强度必须贯穿事件：{st:?}");
        assert_eq!(st[0].phase, CompilePhase::Running);
        assert_eq!(st[1].phase, CompilePhase::Success);
    }

    // ---- 页级差异（2026-09，docs/archive/research/incremental-edit-x-dvi.md 的 B/C）----
    //
    // 契约：pdf-updated 事件必须带上"相对上一次成功编译的变化页"。
    // 前端据此跳过无谓重载（空表）或只重绘变化页——所以这三条语义是产品行为的判据。

    /// 造一个"成功 + 指定页哈希"的 runner 结果。
    fn ok_with_pages(hashes: Vec<u64>) -> CompileOutcome {
        CompileOutcome::Success {
            pdf_path: PathBuf::from("proj/main.pdf"),
            kind: CompileKind::Full,
            page_hashes: hashes,
        }
    }

    #[tokio::test]
    async fn pdf_event_reports_changed_pages_across_rounds() {
        let runner = FakeRunner::with_results(vec![
            ok_with_pages(vec![1, 2, 3]), // 第 1 轮：无基线 → 全部
            ok_with_pages(vec![1, 9, 3]), // 第 2 轮：只有第 2 页变
            ok_with_pages(vec![1, 9, 3]), // 第 3 轮：逐页相同 → 空表
            ok_with_pages(vec![1, 9]),    // 第 4 轮：页数变了 → 全部
        ]);
        let (h, log, _) = setup(runner);
        for expected_len in 1..=4 {
            h.compile(quick_req("main.tex"));
            wait_until(|| log.pdf_events().len() >= expected_len).await;
        }
        let ev = log.pdf_events();
        assert_eq!(ev[0].changed_pages, vec![1, 2, 3], "首次编译：无基线 → 全部页");
        assert_eq!(ev[0].pages, 3);
        assert_eq!(ev[1].changed_pages, vec![2], "只有第 2 页的字节变了");
        assert!(ev[2].changed_pages.is_empty(), "逐页相同 → 空表（B 的跳过判据）");
        assert_eq!(ev[2].pages, 3, "空表必须与 pages>0 一起出现才算'无变化'");
        assert_eq!(ev[3].changed_pages, vec![1, 2], "页数变化 → 全部重绘");
        assert_eq!(ev[3].pages, 2);
    }

    #[tokio::test]
    async fn pdf_event_without_page_info_is_unknown_not_no_change() {
        // 空 page_hashes = 无法判定（XDV 读不到）→ pages == 0，前端据此全量刷新。
        // 这条判据必须与"零页变化"区分开，否则会错误地跳过刷新。
        let runner = FakeRunner::with_results(vec![ok_with_pages(vec![1, 2]), ok_with_pages(Vec::new())]);
        let (h, log, _) = setup(runner);
        h.compile(quick_req("main.tex"));
        wait_until(|| log.pdf_events().len() >= 1).await;
        h.compile(quick_req("main.tex"));
        wait_until(|| log.pdf_events().len() >= 2).await;
        let ev = log.pdf_events();
        assert_eq!(ev[1].pages, 0, "无法判定 → pages = 0");
        assert!(ev[1].changed_pages.is_empty());
    }

    #[tokio::test]
    async fn full_request_reports_not_draft() {
        let (h, log, _) = setup(FakeRunner::with_results(vec![CompileOutcome::Success {
            pdf_path: PathBuf::from("proj/main.pdf"),
            kind: CompileKind::Full,
        page_hashes: Vec::new() }]));
        h.compile(req("main.tex"));
        wait_until(|| log.statuses().len() >= 2).await;
        assert!(log.statuses().iter().all(|s| !s.draft), "Full 应报 draft=false");
    }

    #[tokio::test]
    async fn quick_upgraded_to_full_reports_not_draft() {
        // 请求是 Quick（编辑触发），但 runner 在预算内收敛、按实际报了 Full。
        // 此时引用不回退，成功态必须报 draft=false——否则前端会提示"引用待更新"
        // 并多跑一次无意义的收敛，而实际输出已收敛（roadmap ㉘）。
        let (h, log, _) = setup(FakeRunner::with_results(vec![CompileOutcome::Success {
            pdf_path: PathBuf::from("proj/main.pdf"),
            kind: CompileKind::Full,
        page_hashes: Vec::new() }]));
        h.compile(quick_req("main.tex"));
        wait_until(|| log.statuses().len() >= 2).await;
        let st = log.statuses();
        assert_eq!(st[0].phase, CompilePhase::Running);
        assert!(st[0].draft, "运行中只能按请求强度报：{st:?}");
        assert!(!st[1].draft, "实际跑了 Full，成功态不该报草稿：{st:?}");
    }

    // ---- 基础路径 ----

    #[tokio::test]
    async fn single_compile_success() {
        let (h, log, _) = setup(FakeRunner::with_results(vec![CompileOutcome::Success {
            pdf_path: PathBuf::from("proj/main.pdf"),
            kind: CompileKind::Full,
        page_hashes: Vec::new() }]));
        h.compile(req("main.tex"));
        wait_until(|| log.statuses().len() >= 2).await;
        assert_eq!(
            log.statuses(),
            vec![running_dto(), success_dto()]
        );
        assert_eq!(log.pdfs(), vec![PathBuf::from("proj/main.pdf")]);
    }

    // ---- 合并语义 ----

    #[tokio::test]
    async fn merge_while_running_keeps_latest_only() {
        let (h, log, runner) = setup(FakeRunner::with_hold());
        h.compile(req("a.tex"));
        wait_until(|| runner.calls().len() == 1).await;

        // 运行中连来两个请求：合并为最新一个
        h.compile(req("b.tex"));
        h.compile(req("c.tex"));
        wait_until(|| {
            log.statuses().contains(&CompileStatusDto {
                phase: CompilePhase::Queued,
                kind: None,
                draft: false,
            })
        })
        .await;
        assert_eq!(
            log.statuses()
                .iter()
                .filter(|s| s.phase == CompilePhase::Queued)
                .count(),
            1,
            "合并语义：只发一次 Queued"
        );

        // 放行 a：完成 → 启动合并后的 c（c 又挂起）
        runner.release();
        wait_until(|| runner.calls().len() == 2).await;
        assert_eq!(runner.calls()[1].root_file, PathBuf::from("c.tex"));
        // 放行 c：完成
        runner.release();
        wait_until(|| log.statuses().len() >= 4).await;

        assert_eq!(
            log.statuses(),
            vec![
                running_dto(),
                CompileStatusDto {
                    phase: CompilePhase::Queued,
                    kind: None,
                    draft: false,
                },
                running_dto(),
                success_dto(),
            ]
        );
    }

    // ---- 超时（roadmap ㉕：不自动重试，改为立刻失败 + 广播证据化错误条目） ----

    #[tokio::test]
    async fn timeout_fails_immediately_without_retry() {
        let (h, log, runner) = setup(FakeRunner::with_results(vec![
            CompileOutcome::Timeout {
                entry: timeout_entry("编译超过 120s 上限"),
            },
            CompileOutcome::Success {
                pdf_path: PathBuf::from("proj/main.pdf"),
                kind: CompileKind::Full,
            page_hashes: Vec::new() },
        ]));
        h.compile(req("main.tex"));
        wait_until(|| log.statuses().contains(&failed_dto(FailureKind::Timeout))).await;
        assert_eq!(
            log.statuses(),
            vec![running_dto(), failed_dto(FailureKind::Timeout)]
        );
        // 关键行为：**只跑了一次**（旧版会静默重试，用户白等一个完整超时窗口）
        assert_eq!(runner.calls().len(), 1, "超时不得自动重试");
        // 且超时必须进错误列表（旧版什么都不显示）
        assert_eq!(
            log.errors(),
            vec![vec![timeout_entry("编译超过 120s 上限")]],
            "超时应广播带诊断的条目"
        );
    }

    #[tokio::test]
    async fn timeout_with_pending_starts_pending_without_failing() {
        // 等待中的是新内容：直接跑它，不为旧内容展示失败（与内容错误同语义）
        let (h, log, runner) = setup(FakeRunner::with_hold_and_results(vec![
            CompileOutcome::Timeout {
                entry: timeout_entry("旧内容超时"),
            },
            CompileOutcome::Success {
                pdf_path: PathBuf::from("proj/main.pdf"),
                kind: CompileKind::Full,
            page_hashes: Vec::new() },
        ]));
        h.compile(req("a.tex"));
        wait_until(|| runner.calls().len() == 1).await;
        h.compile(req("b.tex"));
        runner.release();
        wait_until(|| runner.calls().len() == 2).await;
        runner.release();
        wait_until(|| log.statuses().len() >= 4).await;
        assert_eq!(
            log.statuses(),
            vec![
                running_dto(),
                CompileStatusDto {
                    phase: CompilePhase::Queued,
                    kind: None,
                    draft: false,
                },
                running_dto(),
                success_dto(),
            ]
        );
        assert!(!log.statuses().iter().any(|s| s.phase == CompilePhase::Failed));
    }

    // ---- 内容错误 ----

    #[tokio::test]
    async fn content_error_no_pending_fails_and_emits_errors() {
        let (h, log, _) = setup(FakeRunner::with_results(vec![CompileOutcome::ContentError {
            errors: vec![error_entry("bad syntax")],
        }]));
        h.compile(req("main.tex"));
        wait_until(|| log.statuses().contains(&failed_dto(FailureKind::ContentError))).await;
        assert_eq!(
            log.statuses(),
            vec![running_dto(), failed_dto(FailureKind::ContentError)]
        );
        assert_eq!(log.errors(), vec![vec![error_entry("bad syntax")]]);
    }

    #[tokio::test]
    async fn content_error_with_pending_skips_error_state_and_starts_pending() {
        let (h, log, runner) = setup(FakeRunner::with_hold_and_results(vec![
            CompileOutcome::ContentError {
                errors: vec![error_entry("bad syntax")],
            },
            CompileOutcome::Success {
                pdf_path: PathBuf::from("proj/main.pdf"),
                kind: CompileKind::Full,
            page_hashes: Vec::new() },
        ]));
        h.compile(req("a.tex"));
        wait_until(|| runner.calls().len() == 1).await;
        h.compile(req("b.tex"));

        // 放行 a：返回内容错误 → 错误已广播，但决策是直接开跑 b（不展示 Failed）
        runner.release();
        wait_until(|| runner.calls().len() == 2).await;
        wait_until(|| log.errors().len() == 1).await;
        assert_eq!(log.errors(), vec![vec![error_entry("bad syntax")]]);
        // 放行 b：成功
        runner.release();
        wait_until(|| log.statuses().len() >= 4).await;
        assert_eq!(
            log.statuses(),
            vec![
                running_dto(),
                CompileStatusDto {
                    phase: CompilePhase::Queued,
                    kind: None,
                    draft: false,
                },
                running_dto(),
                success_dto(),
            ]
        );
    }

    // ---- 手动终止 ----

    #[tokio::test]
    async fn abort_during_running_fails_aborted() {
        let (h, log, runner) = setup(FakeRunner::with_hold());
        h.compile(req("main.tex"));
        wait_until(|| runner.calls().len() == 1).await;
        h.abort();
        wait_until(|| log.statuses().contains(&failed_dto(FailureKind::Aborted))).await;
        assert_eq!(
            log.statuses(),
            vec![running_dto(), failed_dto(FailureKind::Aborted)]
        );
        assert!(log.pdfs().is_empty());
    }

    #[tokio::test]
    async fn abort_clears_pending_and_later_request_runs_fresh() {
        let (h, log, runner) = setup(FakeRunner::with_hold());
        h.compile(req("a.tex"));
        wait_until(|| runner.calls().len() == 1).await;
        h.compile(req("b.tex")); // 排队
        h.abort(); // 清空队列 + 取消运行中
        wait_until(|| log.statuses().contains(&failed_dto(FailureKind::Aborted))).await;

        // b 已被清掉：新请求 c 直接开跑
        h.compile(req("c.tex"));
        runner.release();
        wait_until(|| runner.calls().len() == 2).await;
        assert_eq!(runner.calls()[1].root_file, PathBuf::from("c.tex"));
    }

    /// 忽略取消契约的 runner：挂起直到 `release()`，然后**忽略 cancel** 返回 Success
    /// （模拟真实 runner 不遵守 D2 取消契约的极端情况）。
    struct CancelIgnoringRunner {
        hold: Arc<tokio::sync::Notify>,
    }

    impl CancelIgnoringRunner {
        fn new() -> Self {
            Self {
                hold: Arc::new(tokio::sync::Notify::new()),
            }
        }
        fn release(&self) {
            self.hold.notify_one();
        }
    }

    #[async_trait::async_trait]
    impl crate::scheduler::CompileRunner for CancelIgnoringRunner {
        async fn compile(
            &self,
            _req: CompileRequest,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> CompileOutcome {
            self.hold.notified().await; // 挂起直到 release（期间忽略 cancel）
            CompileOutcome::Success {
                pdf_path: PathBuf::from("out.pdf"),
                kind: CompileKind::Full,
            page_hashes: Vec::new() }
        }
    }

    #[tokio::test]
    async fn abort_overrides_stale_success_to_aborted() {
        // 用户 abort 后 runner 忽略 cancel 返回 Success——调度器仍应呈现 Aborted，
        // 且不误发 errors/pdf（termination 语义：停 + 清队，不报成功/PDF）。
        let concrete = Arc::new(CancelIgnoringRunner::new());
        let releaser = concrete.clone();
        let log = Arc::new(EventLog::new());
        let runner: Arc<dyn crate::scheduler::CompileRunner> = concrete;
        let (handle, scheduler) = Scheduler::create(runner, event_log_emitter(log.clone()));
        tokio::spawn(scheduler.run());
        handle.compile(req("main.tex"));
        wait_until(|| log.statuses().contains(&running_dto())).await;
        handle.abort(); // 运行中终止：running.aborted = true
        releaser.release(); // 放行 → runner 返回 Success，应被 override 为 Aborted
        wait_until(|| log.statuses().contains(&failed_dto(FailureKind::Aborted))).await;
        assert!(log.pdfs().is_empty(), "aborted 不应发 pdf-updated");
        assert_eq!(
            log.statuses(),
            vec![running_dto(), failed_dto(FailureKind::Aborted)]
        );
    }

    // ---- IO 错误 ----

    #[tokio::test]
    async fn io_error_fails_and_emits_io_entry() {
        let (h, log, _) = setup(FakeRunner::with_results(vec![CompileOutcome::IoError {
            message: "latexmk 无法启动".into(),
        }]));
        h.compile(req("main.tex"));
        wait_until(|| log.statuses().contains(&failed_dto(FailureKind::ContentError))).await;
        let errors = log.errors();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0][0].kind, ErrorKind::Io);
        assert!(errors[0][0].message.contains("latexmk"));
    }
