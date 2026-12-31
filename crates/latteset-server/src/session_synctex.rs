//! Session 的 SyncTeX 域方法（模块拆分：自 lib.rs 逐字外移）。
//!
//! `synctex_forward`/`synctex_inverse` + 私有助手 `sync_err` + `normalize`（MCP buffers 场景）。
use super::*;

impl Session {
    /// 源码 → PDF（正向定位）。
    pub async fn synctex_forward(
        &self,
        file: &Path,
        line: u32,
        column: u32,
    ) -> Result<SyncTexPosition, ServerError> {
        let project = self.project_or_err()?;
        let pdf = pdf_path_for_root(&project.root, project.root_file.as_deref());
        let src = SourcePosition {
            file: file.to_path_buf(),
            line,
            column: column as i32,
        };
        self.sync
            .forward(&src, &pdf)
            .await
            .map_err(|e| self.sync_err(e, &pdf, project))
    }

    /// PDF → 源码（反向定位；命中生成产物时按 core 策略就近回落，roadmap ㉒）。
    pub async fn synctex_inverse(
        &self,
        page: u32,
        x: f32,
        y: f32,
    ) -> Result<latteset_core::synctex::InverseResolution, ServerError> {
        let project = self.project_or_err()?;
        let pdf = pdf_path_for_root(&project.root, project.root_file.as_deref());
        // 同步数据缺失时给更准确的话（"先编译一次"），而不是笼统的 CLI 报错
        if !self.fs.exists(&pdf).await.unwrap_or(false) {
            return Ok(latteset_core::synctex::InverseResolution {
                source: None,
                note: Some("同步失败：还没有编译产物，先执行 compile".into()),
            });
        }
        let resolved = resolve_inverse(self.sync.as_ref(), &project.root, &pdf, page, x, y).await;
        if resolved.source.is_none() && !self.fs.exists(&synctex_data_path(&project.root, project.root_file.as_deref())).await.unwrap_or(false) {
            return Ok(latteset_core::synctex::InverseResolution {
                source: None,
                note: Some("同步失败：没有找到 .synctex.gz（编译时未生成同步数据），重新编译一次即可".into()),
            });
        }
        Ok(resolved)
    }

    fn sync_err(&self, e: latteset_core::synctex::SyncTexError, pdf: &Path, project: &ProjectState) -> ServerError {
        let _ = (pdf, project);
        ServerError::Internal(format!("SyncTeX：{e}"))
    }

    /// 归一化项目内路径（供 MCP 的 buffers 等场景使用，与 GUI 的 `resolvePath` 同源）。
    pub fn normalize(&self, path: &Path) -> PathBuf {
        PathBuf::from(normalize_path(&path.to_string_lossy()))
    }
}
