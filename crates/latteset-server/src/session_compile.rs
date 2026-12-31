//! Session 的编译域方法（模块拆分：自 lib.rs 逐字外移）。
//!
//! `compile`（一次性编译并等待结果）与 `compile_math`（公式预览）；装配口径见 `build_runner`。
use super::*;

impl Session {
    /// 编译一次并**等待结果**（`compile --wait` 的实现）。
    ///
    /// - `quick = true` 是**编辑触发强度**（草稿）：走同一个重跑循环，但多一道收敛预算闸门
    ///   （跑得动就在预算内追到稳定、按实际结果报 `Full`；追不上就停在草稿态报 `Quick`）。
    /// - 默认 `Full`：跑到中间产物稳定为止（上限 6 趟）。
    ///
    /// 超时/取消都是**协作式**（内嵌引擎没有子进程可树杀）：置标志后引擎在下一个 I/O 回调处中止。
    pub async fn compile(&mut self, quick: bool) -> Result<CompileReport, ServerError> {
        let project = self
            .project
            .clone()
            .ok_or_else(|| ServerError::Invalid("尚未打开项目：先执行 project_open".into()))?;
        let root_file = project.root_file.clone().ok_or_else(|| {
            ServerError::Invalid(format!(
                "未确定根文件（候选中 {} 个）：请在项目内 .latteset/settings.json 设置 root_file 后重新打开项目，\
                 或用 GUI 的根文件选择器指定后再编译",
                project.root.display()
            ))
        })?;

        let request = CompileRequest {
            root_file: root_file.clone(),
            project_root: project.root.clone(),
            timeout: std::time::Duration::from_secs(self.timeout_secs),
            kind: if quick { CompileKind::Quick } else { CompileKind::Full },
        };
        // headless 不消费流式反馈（CLI 一条命令一个 JSON；MCP 暂无 notifications）：
        // 传 NoProgress，行为与接线前一致（引擎输出仍被读取，只是不产出事件）。
        // D4：bundle/cache 取**生效设置**（显式设置 > 环境变量 > 宿主默认，见 `build_runner`）。
        let runner = build_runner(
            self.fs.clone(),
            std::sync::Arc::new(latteset_core::scheduler::NoProgress),
            &self.settings.tectonic,
        );
        let started = Instant::now();
        let outcome = runner
            .compile(request, tokio_util::sync::CancellationToken::new())
            .await;
        let elapsed_ms = started.elapsed().as_millis() as u64;

        let pdf = pdf_path_for_root(&project.root, Some(&root_file));
        let report = match outcome {
            CompileOutcome::Success { kind, .. } => CompileReport {
                status: "success".into(),
                failure: None,
                errors: Vec::new(),
                pdf_path: Some(pdf.to_string_lossy().into_owned()),
                elapsed_ms,
                engine: engine_name().to_string(),
                root_file: root_file.to_string_lossy().into_owned(),
                kind: kind_name(kind),
                upgraded_from_quick: quick && kind == CompileKind::Full,
            },
            CompileOutcome::ContentError { errors } => CompileReport {
                status: "failed".into(),
                failure: Some("content_error".into()),
                errors,
                pdf_path: None,
                elapsed_ms,
                engine: engine_name().to_string(),
                root_file: root_file.to_string_lossy().into_owned(),
                kind: kind_name(if quick { CompileKind::Quick } else { CompileKind::Full }),
                upgraded_from_quick: false,
            },
            CompileOutcome::Timeout { entry } => CompileReport {
                status: "timeout".into(),
                failure: Some("timeout".into()),
                errors: vec![entry],
                pdf_path: None,
                elapsed_ms,
                engine: engine_name().to_string(),
                root_file: root_file.to_string_lossy().into_owned(),
                kind: kind_name(if quick { CompileKind::Quick } else { CompileKind::Full }),
                upgraded_from_quick: false,
            },
            CompileOutcome::Aborted => CompileReport {
                status: "aborted".into(),
                failure: Some("aborted".into()),
                errors: Vec::new(),
                pdf_path: None,
                elapsed_ms,
                engine: engine_name().to_string(),
                root_file: root_file.to_string_lossy().into_owned(),
                kind: kind_name(if quick { CompileKind::Quick } else { CompileKind::Full }),
                upgraded_from_quick: false,
            },
            CompileOutcome::IoError { message } => CompileReport {
                status: "io_error".into(),
                failure: Some("io".into()),
                errors: vec![ErrorEntry {
                    message,
                    file: None,
                    line: None,
                    kind: latteset_core::types::ErrorKind::Io,
                    diagnosis: None,
                }],
                pdf_path: None,
                elapsed_ms,
                engine: engine_name().to_string(),
                root_file: root_file.to_string_lossy().into_owned(),
                kind: kind_name(if quick { CompileKind::Quick } else { CompileKind::Full }),
                upgraded_from_quick: false,
            },
        };
        self.last = Some(report.clone());
        Ok(report)
    }

    /// **公式预览**（roadmap ㊸ 切片 2）：把这一个公式连项目导言区装成独立小文档编译，返回单页产物。
    ///
    /// 隔离（ADR/§6.11.5 的硬要求）：落点 `<项目>/tmp/snippet/<键>/`，**独立的 project_root**、
    /// **不经调度器**（不产出 `compile-status`/`pdf-updated`，也不碰权威 `<stem>.pdf` 与主编译的
    /// `tmp/main.*`）。`mode=button` 表示首次片段编译超过 3 s（多为冷启动/首次 bundle 缓存），
    /// 该项目应退回"悬停出按钮"而不是自动编译。
    pub async fn compile_math(&mut self, formula: &str) -> Result<MathPreview, ServerError> {
        let project = self
            .project
            .clone()
            .ok_or_else(|| ServerError::Invalid("尚未打开项目：先执行 project_open".into()))?;
        let root_file = project.root_file.clone().ok_or_else(|| {
            ServerError::Invalid(format!(
                "未确定根文件（候选中 {} 个）：请在项目内 .latteset/settings.json 设置 root_file 后重新打开项目，\
                 或用 GUI 的根文件选择器指定后再做公式预览",
                project.root.display()
            ))
        })?;
        let source = self
            .fs
            .read_to_string(&root_file)
            .await
            .map_err(|e| {
                ServerError::Internal(format!("读根文件失败（{}）：{e}", root_file.display()))
            })?;
        let key = latteset_core::snippet::snippet_key(
            source.split("\\begin{document}").next().unwrap_or(&source),
            formula,
        );
        let document = latteset_core::snippet::build_snippet_document(&source, &project.root, formula)
            .map_err(|e| ServerError::Invalid(e.to_string()))?;
        // 建目录/写文档是文件系统操作 ⇒ 落在 infra（ADR-0010）。
        let snippet_root =
            latteset_infra::snippet::prepare_snippet_dir(&project.root, &key, &document).map_err(
                |e| {
                    ServerError::Internal(format!(
                        "准备片段目录失败（{}）：{e}",
                        project.root.display()
                    ))
                },
            )?;
        let entry = snippet_root.join("main.tex");

        let request = CompileRequest {
            root_file: entry,
            project_root: snippet_root,
            // 片段应当秒级完成；给一个短上限，卡住就放弃而不是拖住编辑器（与 A 同口径）。
            timeout: std::time::Duration::from_secs(30),
            kind: CompileKind::Quick,
        };
        // 与主编译同一装配口径（含 D4 的设置优先级）。
        let runner = build_runner(
            self.fs.clone(),
            std::sync::Arc::new(latteset_core::scheduler::NoProgress),
            &self.settings.tectonic,
        );
        let started = Instant::now();
        let outcome = runner
            .compile(request, tokio_util::sync::CancellationToken::new())
            .await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let mode = if elapsed_ms > 3_000 { "button" } else { "auto" };

        let (ok, pdf_path, message) = match outcome {
            CompileOutcome::Success { pdf_path, .. } => {
                (true, Some(pdf_path.to_string_lossy().into_owned()), None)
            }
            // 片段单独编译失败是**常见**情形（宏定义在正文里、`\cite` 没有 aux、`\input` 了正文才
            // 定义的东西）——如实给第一条错误，别装作有预览（也不留白）。
            CompileOutcome::ContentError { errors } => (
                false,
                None,
                Some(format!(
                    "片段无法单独编译：{}",
                    errors.first().map(|e| e.message.as_str()).unwrap_or("（无细节）")
                )),
            ),
            CompileOutcome::Timeout { .. } => (false, None, Some("片段编译超时（30 s）".into())),
            CompileOutcome::Aborted => (false, None, Some("片段编译已中止".into())),
            CompileOutcome::IoError { message } => (false, None, Some(message)),
        };
        Ok(MathPreview {
            ok,
            elapsed_ms,
            key,
            pdf_path,
            mode: mode.into(),
            message,
        })
    }
}
