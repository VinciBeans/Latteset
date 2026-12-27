//! tokio::fs 实现 core 的 FileSystem trait（modules.md §3.2 / D4、ADR-0010）。
//!
//! 基础设施层是**文件系统唯一落点**：上层（src-tauri 命令面）只知道
//! [latteset_core::project::FileSystem] 这组方法，不出现 tokio::fs / std::fs。

use async_trait::async_trait;
use std::io;
use std::path::{Path, PathBuf};
use latteset_core::project::{DirEntry, FileSystem};

/// Windows：`canonicalize` 返回 `\\?\` 前缀的 verbatim 路径，
/// 会破坏前端 `resolvePath` 的绝对路径判定（WSL 遗留：前端只认 `/`/盘符 开头）。
/// 对外暴露（root / root_file / 目录项）前统一剥掉该前缀；内部校验仍可 canonicalize。
pub fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        // \\?\UNC\server\share\... → \\server\share\...
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    p.to_path_buf()
}

/// 真实文件系统实现（由基础设施层注入 core 的 trait 位）。
pub struct TokioFs;

#[async_trait]
impl FileSystem for TokioFs {
    /// 增量读（阶段 2）：seek 到 `offset` 再读到文件尾。原消费者是子进程档的编译期 `.log` 尾随
    /// （已删除）；内嵌形态的日志由 I/O 层镜像，目前无调用方。
    async fn read_appended(&self, path: &Path, offset: u64) -> io::Result<(String, u64)> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};
        let mut file = tokio::fs::File::open(path).await?;
        let len = file.metadata().await?.len();
        // 文件被重写/截断（新一趟编译）→ 从头读
        let start = if offset <= len { offset } else { 0 };
        if start > 0 {
            file.seek(std::io::SeekFrom::Start(start)).await?;
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).await?;
        let next = start + bytes.len() as u64;
        Ok((latteset_core::log_parser::decode_log(&bytes), next))
    }

    async fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntry>> {
        let mut rd = tokio::fs::read_dir(path).await?;
        let mut out = Vec::new();
        while let Some(entry) = rd.next_entry().await? {
            let file_type = entry.file_type().await?;
            out.push(DirEntry {
                path: strip_verbatim(&entry.path()),
                is_dir: file_type.is_dir(),
            });
        }
        Ok(out)
    }

    async fn read_to_string(&self, path: &Path) -> io::Result<String> {
        tokio::fs::read_to_string(path).await
    }

    /// 容错解码覆写：诊断类文件（`.log`）不保证合法 UTF-8——GBK 源文件经 pdflatex
    /// 会把原始字节回显进日志，严格读取会让用户彻底拿不到错误信息（见
    /// `latteset_core::log_parser::decode_log` 的实测说明）。
    async fn read_to_string_lossy(&self, path: &Path) -> io::Result<String> {
        let bytes = tokio::fs::read(path).await?;
        Ok(latteset_core::log_parser::decode_log(&bytes))
    }

    /// 二进制读（`tmp/<stem>.xdv` 的页哈希用；XDV 不能被有损解码）。
    async fn read_bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        tokio::fs::read(path).await
    }

    /// canonicalize 后剥掉 Windows verbatim 前缀：core 的路径策略（D8）与前端
    /// resolvePath 都要求「对外可用形态」，两种形态混用会让 starts_with 判定永远失败。
    async fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(strip_verbatim(&tokio::fs::canonicalize(path).await?))
    }

    async fn is_dir(&self, path: &Path) -> io::Result<bool> {
        Ok(tokio::fs::metadata(path).await?.is_dir())
    }

    async fn exists(&self, path: &Path) -> io::Result<bool> {
        // 用 try_exists 而非 metadata：权限错误等应报错而不是伪装成"不存在"
        tokio::fs::try_exists(path).await
    }

    async fn write(&self, path: &Path, contents: &str) -> io::Result<()> {
        tokio::fs::write(path, contents).await
    }

    /// 单层建目录（roadmap ㊺）：刻意**不用** `create_dir_all` —— 目标已存在时必须报
    /// `AlreadyExists`，命令面才能给出"已存在同名文件或文件夹"而不是静默成功。
    async fn create_dir(&self, path: &Path) -> io::Result<()> {
        tokio::fs::create_dir(path).await
    }

    /// 删文件（roadmap ㊼）。目录走 `remove_dir_all`——用错了只会报错，不会删掉一棵树。
    async fn remove_file(&self, path: &Path) -> io::Result<()> {
        tokio::fs::remove_file(path).await
    }

    /// 递归删目录（roadmap ㊼）：确认弹窗已把内容讲清楚，这里就是执行。
    async fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        tokio::fs::remove_dir_all(path).await
    }

    /// 改名（roadmap ㊽）：`tokio::fs::rename` 在同盘上**会覆盖**已存在的目标
    /// ⇒ 命令面必须先查"目标在不在"，这里不替它决定要不要覆盖。
    async fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        tokio::fs::rename(from, to).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strips_verbatim_drive_prefix() {
        // Windows canonicalize 返回 \\?\ 前缀；对外暴露前必须剥掉，否则前端 resolvePath 判定失败
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\C:\proj\main.tex")),
            Path::new(r"C:\proj\main.tex")
        );
    }

    #[test]
    fn strips_verbatim_unc_prefix() {
        // \\?\UNC\server\share\... → \\server\share\...
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\server\share\a.tex")),
            Path::new(r"\\server\share\a.tex")
        );
    }

    #[test]
    fn keeps_normal_paths_untouched() {
        assert_eq!(
            strip_verbatim(Path::new(r"C:\proj\main.tex")),
            Path::new(r"C:\proj\main.tex")
        );
        assert_eq!(
            strip_verbatim(Path::new("/proj/main.tex")),
            Path::new("/proj/main.tex")
        );
    }

    #[test]
    fn strips_verbatim_with_chinese_components() {
        // canonicalize 的中文路径同样带 \\?\ 前缀；剥离不得破坏中文（前端 resolvePath 依赖无前缀形态）
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\E:\项目\中文测试工程\中文主文件.tex")),
            Path::new(r"E:\项目\中文测试工程\中文主文件.tex")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\服务器\共享\中文目录\a.tex")),
            Path::new(r"\\服务器\共享\中文目录\a.tex")
        );
        // 无前缀的中文路径原样返回
        assert_eq!(
            strip_verbatim(Path::new(r"E:\项目\中文测试工程")),
            Path::new(r"E:\项目\中文测试工程")
        );
    }

    /// 建目录（roadmap ㊺，已落地）：**单层**语义 —— 成功建出一个；已存在 ⇒ `AlreadyExists`
    /// （命令面据此给"已存在同名文件或文件夹"）；父目录不存在 ⇒ 报错（不代建）。
    #[tokio::test]
    async fn create_dir_is_single_level_and_reports_existing() {
        let base = std::env::temp_dir().join(format!("latteset-mkdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let fs = TokioFs;

        let dir = base.join("章节");
        fs.create_dir(&dir).await.expect("第一层该建得出来");
        assert!(dir.is_dir(), "目录确实落盘（中文名也要能建）");

        // 已存在 ⇒ AlreadyExists（不静默成功）
        let err = fs.create_dir(&dir).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);

        // 父目录不存在 ⇒ 报错（不代建多层）
        let deep = base.join("no-such-parent").join("child");
        assert!(fs.create_dir(&deep).await.is_err());

        // 同名文件占位时同样报 AlreadyExists（用户看到的是"已存在同名文件或文件夹"）
        let file = base.join("占位.tex");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(
            fs.create_dir(&file).await.unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
