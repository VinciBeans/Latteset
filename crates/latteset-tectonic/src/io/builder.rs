//! TectonicIo 构造与配置（模块拆分：自 io.rs 逐字外移）。
//!
//! `TectonicIo::new` 与 format 趟/取消/注入等辅助方法；I/O 入口实现在 ./provider.rs，
//! 输出捕获结构在 io.rs。私有辅助方法对 io 子树 `pub(super)`（provider/tests 复用）。

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tectonic_bundles::Bundle;
use tectonic_io_base::{InputHandle, InputOrigin};

use super::{CANCEL_MESSAGE, SharedCapture, TectonicIo, format_cache_path};

impl TectonicIo {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project_root: impl Into<PathBuf>,
        mirror_dir: Option<PathBuf>,
        bundle: Option<Box<dyn Bundle>>,
        bundle_digest: Option<String>,
        format_cache_dir: Option<PathBuf>,
        shared: SharedCapture,
        requests: Arc<Mutex<Vec<String>>>,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            mirror_dir,
            injected: HashMap::new(),
            bundle,
            bundle_digest,
            format_cache_dir,
            shared,
            requests,
            cancel,
            format_pass: None,
        }
    }

    /// 挂上 format 趟开关（见字段说明）。runner 在 format 趟前把标志置 `true`、趟后置 `false`。
    pub fn set_format_pass(&mut self, flag: Arc<AtomicBool>) {
        self.format_pass = Some(flag);
    }

    /// 当前是否处于 format 趟。
    pub fn in_format_pass(&self) -> bool {
        self.format_pass.as_ref().is_some_and(|f| f.load(Ordering::Relaxed))
    }

    pub(super) fn note(&mut self, line: String) {
        self.requests.lock().unwrap_or_else(|e| e.into_inner()).push(line);
    }

    /// 取消是否已置位（V-06）。
    pub fn is_cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// 取消时的错误值（`OpenResult::Err` / `write_format` 共用）。
    fn cancel_error(&self) -> tectonic_errors::Error {
        tectonic_errors::Error::msg(CANCEL_MESSAGE)
    }

    /// format 是否已在产品缓存目录里（决定要不要先跑 initex 趟生成，方案 §3.4 第 3 步）。
    ///
    /// 取不到路径（未注入缓存目录 / 拿不到 digest）一律当"没有"：那只是"这次不复用"，
    /// 真正要写缓存时 `write_format` 会显式报错，不静默。
    pub fn format_present(&self) -> bool {
        self.format_path(crate::FORMAT_NAME).map(|p| p.is_file()).unwrap_or(false)
    }

    /// 内存直喂（方案 §4.1 的"可直喂内存输入"；t2 §3.1）。
    pub fn inject(&mut self, name: &str, data: Vec<u8>) {
        self.injected.insert(name.to_owned(), data);
    }

    pub fn has_injected(&self, name: &str) -> bool {
        self.injected.contains_key(name)
    }

    /// 磁盘输入的解析：**项目源文件优先，其次是上一趟留在 `tmp/` 的中间产物**。
    ///
    /// 第二条（2026-09-15 补）是 Quick 档不倒退的关键：latexmk 之所以能在单趟下保住目录/引用，
    /// 就是因为它读得到上一次的 `tmp/<stem>.aux` / `.bbl`。少了它，库形态实测有两个症状：
    /// ① **Full 编译出来的参考文献表会在下一次 Quick 里消失**（读不到上一趟的 `.aux`/`.bbl`）；
    /// ② 每次编译的中间产物都从零开始 ⇒ **永远要跑 2 趟**才稳定。
    ///
    /// 只放行 [`crate::RERUN_EXTENSIONS`] 那几类（会被回读的中间产物），**不含** `.pdf`/`.xdv`：
    /// 产物不该被当成输入来源，否则 `\includegraphics{main.pdf}` 这类写法会读到我们自己的输出。
    pub(super) fn disk_path(&self, name: &str) -> Option<PathBuf> {
        // 绝对路径直接拒绝：本层只认项目根内的相对名字（防止引擎写出项目外，
        // 也与子进程档 cwd = 项目根的相对输入口径一致）。
        let rel = Path::new(name);
        if rel.is_absolute() {
            return None;
        }
        let candidate = self.project_root.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
        if crate::RERUN_EXTENSIONS.iter().any(|ext| name.ends_with(ext)) {
            let previous = self.mirror_dir.as_ref()?.join(rel);
            if previous.is_file() {
                return Some(previous);
            }
        }
        None
    }

    pub(super) fn open_disk_input(&mut self, name: &str) -> Option<InputHandle> {
        let path = self.disk_path(name)?;
        let data = std::fs::read(&path).ok()?;
        self.note(format!("disk:{name}"));
        Some(InputHandle::new(name, Cursor::new(data), InputOrigin::Filesystem))
    }

    /// format 缓存路径（V-02）：`<cache>/formats/{digest}-{format_name}-{FORMAT_SERIAL}.fmt`。
    ///
    /// 无条件用**我们钉定的** [`crate::FORMAT_NAME`] 而不是调用方给的名字：上游在 dump 之后
    /// **有意**按 format 的 stem 而不是 dump 名写缓存（`driver.rs:1836` 的注释
    /// "intentionally pass 'stem', not 'name'"），否则会写出 `{digest}-UNUSED-33.fmt`。
    pub fn format_path(&self, _name: &str) -> Result<PathBuf, String> {
        format_cache_path(
            self.format_cache_dir.as_deref(),
            self.bundle_digest.as_deref(),
            crate::FORMAT_NAME,
        )
    }

    /// 取消检查的统一入口：返回 `Some(err)` 表示本次 I/O 应当立刻失败。
    pub(super) fn abort_if_cancelled(&self) -> Option<tectonic_errors::Error> {
        self.is_cancelled().then(|| self.cancel_error())
    }
}
