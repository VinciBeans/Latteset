//! 事件输出通道（模块拆分：自 actor.rs 逐字外移）。
//!
//! 三个通道闭包由外部注入（src-tauri 注入 tauri 事件；测试注入收集器），
//! scheduler 不知道 tauri 存在（依赖注入而非全局）。

use crate::types::{CompileStatusDto, ErrorEntry, PdfUpdated};
use std::sync::Arc;

/// 事件输出：三个通道闭包（由 src-tauri 注入为 tauri 事件；测试注入收集器）。
/// scheduler 不知道 tauri 存在（信息局部性：依赖注入而非全局）。
pub struct Emitter {
    on_status: Arc<dyn Fn(CompileStatusDto) + Send + Sync>,
    on_errors: Arc<dyn Fn(Vec<ErrorEntry>) + Send + Sync>,
    /// PDF 就绪通道。载荷含**变化页集合**（2026-09，B/C 功能点）：调度器在这里做跨轮比对，
    /// 前端据此跳过无谓重载（空集合）或只重绘变化页。
    on_pdf: Arc<dyn Fn(PdfUpdated) + Send + Sync>,
}

impl Emitter {
    pub fn new(
        on_status: Arc<dyn Fn(CompileStatusDto) + Send + Sync>,
        on_errors: Arc<dyn Fn(Vec<ErrorEntry>) + Send + Sync>,
        on_pdf: Arc<dyn Fn(PdfUpdated) + Send + Sync>,
    ) -> Self {
        Self {
            on_status,
            on_errors,
            on_pdf,
        }
    }

    pub(crate) fn status(&self, dto: CompileStatusDto) {
        (self.on_status)(dto);
    }

    pub(crate) fn errors(&self, errors: Vec<ErrorEntry>) {
        (self.on_errors)(errors);
    }

    pub(crate) fn pdf(&self, payload: PdfUpdated) {
        (self.on_pdf)(payload);
    }
}
