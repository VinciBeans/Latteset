//! Session 的文件/大纲域方法（模块拆分：自 lib.rs 逐字外移）。
//!
//! `outline`/`list_tex_files`/`tree`/`read`/`write`：headless 侧的项目文件操作（D8 项目根约束）。
use super::*;

impl Session {
    /// 文档大纲（源结构树）：与 GUI 同一实现（`core::outline`），headless 直接读盘、无缓冲。
    ///
    /// 走**增量缓存**（roadmap ⑦a）：headless 没有编辑器缓冲，每次读盘取内容，但内容未变的文件
    /// 复用上次的扫描结果——常驻的 MCP server 连续查询大纲时不再整张 include 图重扫。
    pub async fn outline(&mut self) -> Result<Vec<OutlineNode>, ServerError> {
        let project = self.project_or_err()?.clone();
        let buffers = std::collections::HashMap::new();
        let fallback = if project.root_file.is_none() {
            Some(self.list_tex_files().await?)
        } else {
            None
        };
        Ok(load_cached(
            &OutlineInput {
                root: &project.root,
                root_file: project.root_file.as_deref(),
                changed_buffers: &buffers,
                open_paths: None,
                fallback_files: fallback.as_deref(),
            },
            &mut self.outline_cache,
            self.fs.as_ref(),
        )
        .await)
    }

    /// 项目内 `.tex` 文件（绝对路径，排除 `tmp/` 与隐藏项）——与根文件探测同一套排除规则。
    pub async fn list_tex_files(&self) -> Result<Vec<PathBuf>, ServerError> {
        let project = self.project_or_err()?;
        latteset_core::project::collect_tex_files(self.fs.as_ref(), &project.root)
            .await
            .map_err(|e| ServerError::Internal(format!("扫描项目失败：{e}")))
    }

    /// 项目文件树（递归；`all = false` 时只列 `.tex`，`true` 时列全部非排除文件）。
    pub async fn tree(&self, all: bool) -> Result<Vec<String>, ServerError> {
        let project = self.project_or_err()?;
        let mut out = Vec::new();
        let mut stack = vec![project.root.clone()];
        while let Some(dir) = stack.pop() {
            let entries = self
                .fs
                .read_dir(&dir)
                .await
                .map_err(|e| ServerError::Internal(format!("读目录失败（{}）：{e}", dir.display())))?;
            for e in entries {
                if is_tree_excluded(&e.path, &project.root) {
                    continue;
                }
                if e.is_dir {
                    stack.push(e.path);
                } else if all || e.path.extension().is_some_and(|x| x.eq_ignore_ascii_case("tex")) {
                    out.push(e.path.to_string_lossy().into_owned());
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// 读文件（D8：必须在项目根内）。
    pub async fn read(&self, path: &Path) -> Result<String, ServerError> {
        let project = self.project_or_err()?;
        let resolved = resolve_in_project(self.fs.as_ref(), &project.root, path)
            .await
            .map_err(|e| path_err(e, path, "文件"))?;
        self.fs.read_to_string(&resolved).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidData {
                ServerError::Invalid(format!(
                    "{} 不是 UTF-8 编码（中文旧文件常见 GBK/GB18030）；请先转成 UTF-8 再改",
                    resolved.display()
                ))
            } else {
                ServerError::Internal(format!("读文件失败（{}）：{e}", resolved.display()))
            }
        })
    }

    /// 写文件（D8：目标可以不存在，但**父目录必须在项目内且已存在**）。
    ///
    /// 与 GUI 的 `save_all` 同一契约：不代建目录（Agent 要新建子目录时先建目录再写）。
    pub async fn write(&self, path: &Path, content: &str) -> Result<PathBuf, ServerError> {
        let project = self.project_or_err()?;
        let target = resolve_creatable_in_project(self.fs.as_ref(), &project.root, path)
            .await
            .map_err(|e| match e {
                latteset_core::project::PathError::NotFound => ServerError::NotFound(format!(
                    "写入路径的父目录不存在：{}（本工具不代建目录：先在项目内创建该目录，或写到已存在的目录）",
                    path.display()
                )),
                other => path_err(other, path, "写入路径"),
            })?;
        self.fs
            .write(&target, content)
            .await
            .map_err(|e| ServerError::Internal(format!("写文件失败（{}）：{e}", target.display())))?;
        Ok(target)
    }
}
