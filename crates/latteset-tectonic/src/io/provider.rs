//! TectonicIo 的 IoProvider 实现与输出写句柄（模块拆分：自 io.rs 逐字外移）。
//!
//! `CaptureWriter`（写进共享捕获表、可选镜像落盘）与全部 I/O 入口；构造在 ./builder.rs。

use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};

use tectonic_io_base::{InputHandle, InputOrigin, IoProvider, OpenResult, OutputHandle};
use tectonic_status_base::StatusBackend;

use super::{OBSERVE_CHUNK, SharedCapture, TectonicIo, format_primary_source};

/// 写句柄：写进共享捕获表；`mirror`（若给定）同时**追加**写到磁盘上的同一路径。
struct CaptureWriter {
    shared: SharedCapture,
    name: String,
    mirror: Option<std::fs::File>,
}

impl Write for CaptureWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        {
            let mut c = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            c.files.entry(self.name.clone()).or_default().extend_from_slice(buf);
            let total = c.files.get(&self.name).map_or(0, Vec::len);
            c.written.insert(self.name.clone(), total);
            // 每累积到一块就记一条（观察者据此在**运行中**解析 XDV）
            let last = c.chunks.iter().rev().find(|(n, _)| n == &self.name).map(|(_, l)| *l);
            if last.map_or(true, |l| total >= l + OBSERVE_CHUNK) {
                c.chunks.push((self.name.clone(), total));
            }
        }
        if let Some(f) = self.mirror.as_mut() {
            f.write_all(buf)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(f) = self.mirror.as_mut() {
            f.flush()?;
        }
        Ok(())
    }
}

impl IoProvider for TectonicIo {
    fn output_open_name(&mut self, name: &str) -> OpenResult<OutputHandle> {
        if let Some(e) = self.abort_if_cancelled() {
            return OpenResult::Err(e);
        }
        // format 趟的输出（dump 名是 `UNUSED.fmt` 这个占位）**不镜像**：它不是项目产物，
        // 上游在 format 趟结束后把整个内存层清空（`driver.rs:1840-1841`）。字节仍留在捕获表里，
        // 由 runner 收走并写进产品缓存（`driver.rs:1825-1838`）。
        let mirror = match (&self.mirror_dir, Path::new(name).is_absolute(), self.in_format_pass()) {
            (Some(dir), false, false) => {
                let path = dir.join(name);
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::File::create(&path).ok()
            }
            _ => None,
        };
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_for_output(name);
        OpenResult::Ok(OutputHandle::new(
            name,
            CaptureWriter { shared: self.shared.clone(), name: name.to_owned(), mirror },
        ))
    }

    /// xdvipdfmx 硬性要求：`_dpx_ensure_output_handle`（`pdf_io/dpx-error.c:48-57`）
    /// 会调 `ttstub_output_open_stdout()`，拿到无效句柄就直接死（t5 实测）。
    fn output_open_stdout(&mut self) -> OpenResult<OutputHandle> {
        if let Some(e) = self.abort_if_cancelled() {
            return OpenResult::Err(e);
        }
        const NAME: &str = "<stdout>";
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_for_output(NAME);
        OpenResult::Ok(OutputHandle::new(
            NAME,
            CaptureWriter { shared: self.shared.clone(), name: NAME.to_owned(), mirror: None },
        ))
    }

    fn input_open_name(
        &mut self,
        name: &str,
        status: &mut dyn StatusBackend,
    ) -> OpenResult<InputHandle> {
        if let Some(e) = self.abort_if_cancelled() {
            return OpenResult::Err(e);
        }
        // ① 内存直喂
        if let Some(data) = self.injected.get(name) {
            let data = data.clone();
            self.note(format!("ram:{name}"));
            return OpenResult::Ok(InputHandle::new(name, Cursor::new(data), InputOrigin::Other));
        }
        // ② **本次编译的产物层**（上游 `BridgeState` 的 mem 层）。顺序依据：上游的
        //    `bridgestate_ioprovider_cascade`（`src/driver.rs`）是
        //    primary_input → **mem** → filesystem → … → bundle。
        //
        //    少了这一层的实测症状：CJK 夹具在页 1 shipout 之后 abort ——
        //    `failed to open input file "zh-min.aux"`。原因：LaTeX 在 `\end{document}` 用
        //    **TeX 原语** `\@@input\jobname.aux` 回读刚写出的 `.aux`（`latex.ltx`；
        //    `atveryend.sty` 也有一处 `\input\jobname.aux`），那是**不过 `\IfFileExists` 的硬输入**；
        //    而我们的产物在捕获表/`tmp/`、不在项目根 ⇒ 只查"项目磁盘 + bundle"必然找不到。
        if let Some(data) = {
            let c = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            c.files.get(name).cloned()
        } {
            self.note(format!("mem:{name}"));
            return OpenResult::Ok(InputHandle::new(name, Cursor::new(data), InputOrigin::Other));
        }
        // ③ 项目磁盘
        if let Some(h) = self.open_disk_input(name) {
            return OpenResult::Ok(h);
        }
        // ④ bundle（宏包/字体/cmap）
        match self.bundle.as_mut() {
            Some(b) => {
                // 计时（LIB-2 的 bundle 段）：常驻档能否省掉它，取决于 bundle 是否常驻。
                let t = std::time::Instant::now();
                let r = b.input_open_name(name, status);
                let elapsed = t.elapsed().as_nanos();
                {
                    let mut c = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    c.bundle_read_ns += elapsed;
                    c.bundle_read_n += 1;
                }
                match r {
                    OpenResult::Ok(h) => {
                        self.note(format!("bundle:{name}"));
                        OpenResult::Ok(h)
                    }
                    OpenResult::NotAvailable => {
                        self.note(format!("missing:{name}"));
                        OpenResult::NotAvailable
                    }
                    e => e,
                }
            }
            None => {
                self.note(format!("nobundle:{name}"));
                OpenResult::NotAvailable
            }
        }
    }

    /// 带绝对路径的输入（SyncTeX 需要真实源码路径，上游 `io_base` 文档 `:458-483`）。
    fn input_open_name_with_abspath(
        &mut self,
        name: &str,
        status: &mut dyn StatusBackend,
    ) -> OpenResult<(InputHandle, Option<PathBuf>)> {
        if let Some(e) = self.abort_if_cancelled() {
            return OpenResult::Err(e);
        }
        if let Some(abs) = self.disk_path(name) {
            return match self.input_open_name(name, status) {
                OpenResult::Ok(h) => OpenResult::Ok((h, Some(abs))),
                OpenResult::Err(e) => OpenResult::Err(e),
                OpenResult::NotAvailable => OpenResult::NotAvailable,
            };
        }
        match self.input_open_name(name, status) {
            OpenResult::Ok(h) => OpenResult::Ok((h, None)),
            OpenResult::Err(e) => OpenResult::Err(e),
            OpenResult::NotAvailable => OpenResult::NotAvailable,
        }
    }

    /// 主输入（`TexEngine::process` 的 `input_file_name`）：内存直喂优先（方案 §4.1 HL-1）。
    ///
    /// **format 趟例外**：置位期间返回合成的 [`format_primary_source`]，与上游
    /// `BufferedPrimaryIo` 同形（空名字 + `InputOrigin::Other`，`io_base/src/stdstreams.rs:140-147`）。
    fn input_open_primary(&mut self, status: &mut dyn StatusBackend) -> OpenResult<InputHandle> {
        if let Some(e) = self.abort_if_cancelled() {
            return OpenResult::Err(e);
        }
        if self.in_format_pass() {
            let text = format_primary_source(crate::FORMAT_NAME);
            self.note(format!("ram:{text}（format 趟合成主输入）"));
            return OpenResult::Ok(InputHandle::new(
                "",
                Cursor::new(text.into_bytes()),
                InputOrigin::Other,
            ));
        }
        let primary = self
            .injected
            .keys()
            .find(|k| k.ends_with(".tex"))
            .cloned();
        match primary {
            Some(name) => self.input_open_name(&name, status),
            None => OpenResult::NotAvailable,
        }
    }

    /// format 命中即复用（t3 §2.1 第 7 行）——**只查我们自己的产品缓存目录**，名字带 digest。
    fn input_open_format(
        &mut self,
        name: &str,
        _status: &mut dyn StatusBackend,
    ) -> OpenResult<InputHandle> {
        if let Some(e) = self.abort_if_cancelled() {
            return OpenResult::Err(e);
        }
        // 读不到路径（未注入缓存目录 / 无 digest）只是"这次不复用"，不是错误。
        let Some(path) = self.format_path(name).ok() else {
            return OpenResult::NotAvailable;
        };
        // 计时（LIB-2 的 format 段里**属于我们 I/O 层**的那部分）：读 `.fmt`（本机 24.45 MB，每趟一次）。
        // 引擎侧对 dump 的**解析**在 C 里（`tt_engine_xetex_main`），本层量不到 —— 如实只报这一段。
        let t = std::time::Instant::now();
        let read = std::fs::read(&path);
        let elapsed = t.elapsed().as_nanos();
        if read.is_ok() {
            self.shared.lock().unwrap_or_else(|e| e.into_inner()).format_read_ns += elapsed;
        }
        match read {
            Ok(data) => {
                self.note(format!("format:{}", path.display()));
                OpenResult::Ok(InputHandle::new(name, Cursor::new(data), InputOrigin::Other))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => OpenResult::NotAvailable,
            Err(e) => OpenResult::Err(e.into()),
        }
    }

    /// format 落**产品缓存目录**（HL-11：绝不能落项目目录），文件名带 **bundle digest**（V-02）。
    ///
    /// 名字用我们钉定的 format（见 [`TectonicIo::format_path`]）。**注意**：正常流程里写缓存的是
    /// runner —— 它按上游口径在 format 趟结束后从捕获表收 `*.fmt` 再落盘
    /// （`driver.rs:1825-1838`），不依赖桥是否回调本方法；本方法是 `IoProvider` 契约的实现，
    /// 保证"若被回调，落点也一定正确"。
    fn write_format(
        &mut self,
        name: &str,
        data: &[u8],
        _status: &mut dyn StatusBackend,
    ) -> tectonic_errors::Result<()> {
        if let Some(e) = self.abort_if_cancelled() {
            return Err(e);
        }
        // 用 `Error::msg` 而不是 `anyhow!` 宏：`tectonic_errors` 0.3.0 不再 re-export
        // `anyhow` 这个模块名（`pub use anyhow;` 在该版本里没有），但 `Error` 类型本身
        // 就是 `anyhow::Error` 的 re-export（`crates/errors/src/lib.rs:25`）⇒ `msg` 可用。
        let path = self.format_path(name).map_err(tectonic_errors::Error::msg)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, data)?;
        self.note(format!("write_format:{}", path.display()));
        Ok(())
    }
}
