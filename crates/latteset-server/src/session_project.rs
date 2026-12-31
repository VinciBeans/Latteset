//! Session 的项目域方法（模块拆分：自 lib.rs 逐字外移）。
//!
//! `project`/`open_project`/`project_report`/`settings`/`last_report`：项目打开与状态访问。
//! `project_or_err` 私有助手留在 lib.rs（crate 根定义，全 crate 可见）。
use super::*;

impl Session {
    pub fn project(&self) -> Option<&ProjectState> {
        self.project.as_ref()
    }

    /// 打开项目（等价 GUI 的 `open_project`）：解析项目根 + 读项目覆盖 + 合并设置 + 探测根文件。
    pub async fn open_project(&mut self, folder: &Path) -> Result<ProjectReport, ServerError> {
        let root = resolve_project_root(self.fs.as_ref(), folder)
            .await
            .map_err(|e| path_err(e, folder, "项目目录"))?;
        let overrides = self.storage.load_overrides(self.fs.as_ref(), &root).await;
        let global = self.storage.load_global(self.fs.as_ref()).await;
        let settings = SettingsStorage::effective(&global, &overrides);
        self.timeout_secs = settings.compile.timeout_secs as u64;

        let (root_file, candidates) = match settings.root_file.clone() {
            Some(rel) => {
                let joined = root.join(&rel);
                let resolved = resolve_in_project(self.fs.as_ref(), &root, &joined)
                    .await
                    .map_err(|e| path_err(e, &rel, "root_file 指向的文件"))?;
                (Some(resolved), Vec::new())
            }
            None => {
                let resolution = detect_root(self.fs.as_ref(), &root)
                    .await
                    .map_err(|e| ServerError::Internal(format!("扫描项目失败：{e}")))?;
                (resolution.unique(), resolution.candidates())
            }
        };

        self.project = Some(ProjectState {
            root: root.clone(),
            root_file: root_file.clone(),
        });
        self.settings = settings.clone();
        Ok(ProjectReport {
            root: root.to_string_lossy().into_owned(),
            root_file: root_file.map(|p| p.to_string_lossy().into_owned()),
            root_candidates: candidates
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            settings,
        })
    }

    /// 当前项目报告（与 GUI 的 `get_project` 同语义）：未用覆盖时重新探测候选。
    pub async fn project_report(&self) -> Result<ProjectReport, ServerError> {
        let project = self.project_or_err()?;
        let candidates = if project.root_file.is_some() {
            Vec::new() // 已定根文件（含手动覆盖）→ 不再探测（与 GUI 一致）
        } else {
            detect_root(self.fs.as_ref(), &project.root)
                .await
                .map_err(|e| ServerError::Internal(format!("扫描项目失败：{e}")))?
                .candidates()
        };
        Ok(ProjectReport {
            root: project.root.to_string_lossy().into_owned(),
            root_file: project.root_file.as_ref().map(|p| p.to_string_lossy().into_owned()),
            root_candidates: candidates
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            settings: self.settings.clone(),
        })
    }

    /// 生效设置（只读）。
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// 最近一次编译结果（本进程内）。
    pub fn last_report(&self) -> Option<&CompileReport> {
        self.last.as_ref()
    }
}
