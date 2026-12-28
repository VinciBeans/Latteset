//! `latteset-cli` 黑盒测试：拉起**真二进制**、喂参数，钉住「stdout 只有 JSON + 退出码」的对外契约。
//!
//! 与 [`mcp_stdio`](./mcp_stdio.rs) 同一打法（把一个最小 client 固化进仓库）：CLI 是 Agent/脚本的
//! 入口，失败模式多是「退出码对了、JSON 字段名/形状错了」。这里直接 spawn `latteset-cli`、逐条断言
//! stdout JSON 与 exit code——改参数面或报告结构都能立刻发现回归，而不依赖任何内部函数。
//!
//! 对外契约（见 `src/bin/latteset-cli.rs` 头注）：
//! - stdout 只有一条 JSON（日志走 stderr）；`help`/无命令例外，打印纯文本用法。
//! - 退出码：0=成功（`compile` 仅当 status==success）；1=编译未通过；2=用法/路径类错误；3=内部错误。
//!
//! 需要真实编译的用例（`compile`/`math`/`forward`/`inverse`）标 `#[ignore]`，闸门 =「有可用 bundle」，
//! 与 `mcp_stdio.rs` 的 compile 用例同口径。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

/// 一次性夹具：临时项目目录（`main.tex` + `chapters/a.tex` + `.config/`），Drop 即清理。
/// 与 `mcp_stdio.rs` 的 Fixture 同构，前缀区分为 `latteset-cli-` 以免两条测试互踩。
struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("latteset-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".config")).unwrap();
        std::fs::write(
            dir.join("main.tex"),
            "\\documentclass{article}\n\\begin{document}\n\\section{一}\n内容\n\\end{document}\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("chapters")).unwrap();
        std::fs::write(dir.join("chapters/a.tex"), "子文件\n").unwrap();
        Self { dir }
    }

    /// 无根夹具：目录里没有任何 `.tex`（验证根检测边界：root_file 应为 null）。
    fn bare(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("latteset-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".config")).unwrap();
        std::fs::write(dir.join("README.txt"), "没有 tex\n").unwrap();
        Self { dir }
    }

    fn project(&self) -> &Path {
        &self.dir
    }

    fn config(&self) -> PathBuf {
        self.dir.join(".config")
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 跑一条 CLI 命令（一次性进程），返回 `(exit_code, stdout, stderr)`。
/// 始终带 `--project`/`--config-dir` 指向夹具——既隔离真实配置目录，又覆盖"全局旗标位置无关"。
fn run_cli(f: &Fixture, args: &[&str]) -> (i32, String, String) {
    let exe = env!("CARGO_BIN_EXE_latteset-cli");
    let out = Command::new(exe)
        .arg("--project")
        .arg(f.project())
        .arg("--config-dir")
        .arg(f.config())
        .args(args)
        .output()
        .expect("启动 latteset-cli 失败");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// stdout 必须是合法 JSON（黑盒契约：一条命令一个 JSON 对象）。解析失败直接把原文抖出来。
fn json_of(stdout: &str) -> Value {
    serde_json::from_str(stdout)
        .unwrap_or_else(|e| panic!("stdout 必须是合法 JSON：{e}\n--- stdout ---\n{stdout}"))
}

// ---- 用法 / 错误面：退出码 2，提示走 stderr，stdout 无 JSON ----

#[test]
fn help_prints_usage_and_exits_zero() {
    let f = Fixture::new("help");
    let (code, stdout, _err) = run_cli(&f, &["help"]);
    assert_eq!(code, 0, "help 应退出码 0");
    assert!(stdout.contains("latteset-cli"), "help 应打印用法：{stdout}");
    assert!(stdout.contains("用法"), "help 应含「用法」段：{stdout}");
}

#[test]
fn no_command_prints_help() {
    let f = Fixture::new("no-cmd");
    let (code, stdout, _) = run_cli(&f, &[]);
    assert_eq!(code, 0);
    assert!(stdout.contains("用法"), "无命令应回退到用法：{stdout}");
}

#[test]
fn unknown_command_exits_2_with_hint_on_stderr() {
    let f = Fixture::new("unknown");
    let (code, stdout, stderr) = run_cli(&f, &["nope"]);
    assert_eq!(code, 2, "未知命令应退出码 2");
    assert!(stderr.contains("未知命令"), "stderr 应提示未知命令：{stderr}");
    assert!(stdout.trim().is_empty(), "用法错误时 stdout 不应有 JSON：{stdout}");
}

#[test]
fn missing_argument_exits_2_with_hint() {
    let f = Fixture::new("missing-arg");
    let (code, _stdout, stderr) = run_cli(&f, &["read"]);
    assert_eq!(code, 2, "缺参数应退出码 2");
    assert!(stderr.contains("read 需要"), "stderr 应提示缺什么：{stderr}");
}

// ---- open / 项目作用域 ----

#[test]
fn open_reports_root_file_and_settings() {
    let f = Fixture::new("open");
    let (code, stdout, _err) = run_cli(&f, &["open"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    let root_file = v["project"]["root_file"]
        .as_str()
        .unwrap_or_else(|| panic!("root_file 应为字符串：{v}"));
    assert!(root_file.contains("main.tex"), "夹具根应指向 main.tex：{root_file}");
    assert!(v["project"]["settings"].is_object(), "open 应带生效设置：{v}");
}

#[test]
fn tree_lists_tex_files_with_count() {
    let f = Fixture::new("tree");
    let (code, stdout, _err) = run_cli(&f, &["tree"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    let files = v["files"].as_array().expect("files 应为数组");
    assert!(
        files.iter().any(|p| p.as_str().map_or(false, |s| s.contains("main.tex"))),
        "默认应列出 .tex（含 main.tex）：{v}"
    );
    assert_eq!(v["count"], json!(files.len()), "count 应等于 files 长度");
}

#[test]
fn read_write_roundtrip_within_project() {
    let f = Fixture::new("rw");
    let (code, stdout, _err) = run_cli(&f, &["write", "chapters/b.tex", "正文一\n"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    assert!(f.path("chapters/b.tex").exists(), "write 应落盘到项目内");

    let (code, stdout, _err) = run_cli(&f, &["read", "chapters/b.tex"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    assert_eq!(v["content"], json!("正文一\n"), "read 应原样取回内容");
    assert_eq!(v["bytes"], json!("正文一\n".len()), "bytes 应为 UTF-8 字节数");
}

#[test]
fn settings_returns_effective_settings() {
    let f = Fixture::new("settings");
    let (code, stdout, _err) = run_cli(&f, &["settings"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    assert!(v["settings"].is_object(), "settings 应为对象：{v}");
}

#[test]
fn status_and_errors_before_compile_report_none() {
    let f = Fixture::new("status-none");
    let (code, stdout, _err) = run_cli(&f, &["status"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    assert_eq!(v["status"], json!("none"), "未编译过应报 none：{v}");

    let (code, stdout, _err) = run_cli(&f, &["errors"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["status"], json!("none"));
    assert_eq!(v["errors"], json!([]), "未编译过 errors 应为空数组");
}

// ---- 错误形状：ServerError 序列化为 {code, message}，与 GUI 命令面同形 ----

#[test]
fn read_missing_file_reports_structured_error() {
    let f = Fixture::new("read-missing");
    let (code, stdout, _err) = run_cli(&f, &["read", "no-such-file.tex"]);
    assert_eq!(code, 2, "路径类错误应退出码 2");
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(false));
    let err = &v["error"];
    assert!(err.get("code").is_some(), "错误应带 code：{v}");
    assert!(err.get("message").is_some(), "错误应带 message：{v}");
}

#[test]
fn outline_lists_document_sections() {
    let f = Fixture::new("outline");
    let (code, stdout, _err) = run_cli(&f, &["outline"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    let outline = v["outline"].as_array().expect("outline 应为数组");
    assert!(!outline.is_empty(), "夹具含 \\section{{一}}，大纲不应为空：{v}");
}

#[test]
fn write_accepts_stdin_marker() {
    // `write <路径> -`：内容从 stdin 读（躲开 shell 对特殊字符的展开）。
    let f = Fixture::new("write-stdin");
    use std::io::Write;
    use std::process::Stdio;
    let exe = env!("CARGO_BIN_EXE_latteset-cli");
    let mut child = Command::new(exe)
        .arg("--project")
        .arg(f.project())
        .arg("--config-dir")
        .arg(f.config())
        .args(["write", "chapters/stdin.tex", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 latteset-cli 失败");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all("从 stdin 写入\n".as_bytes())
        .unwrap(); // 句柄在此 drop ⇒ 管道关闭 ⇒ CLI 读到 EOF
    let out = child.wait_with_output().expect("等待子进程");
    assert!(out.status.success(), "write - 应成功：{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).expect("stdout JSON");
    assert_eq!(v["ok"], json!(true));
    assert_eq!(
        std::fs::read_to_string(f.path("chapters/stdin.tex")).unwrap(),
        "从 stdin 写入\n",
        "stdin 内容应落盘"
    );
}

#[test]
fn open_without_tex_root_reports_no_root_file() {
    let f = Fixture::bare("no-root");
    let (code, stdout, _err) = run_cli(&f, &["open"]);
    assert_eq!(code, 0);
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    assert!(
        v["project"]["root_file"].is_null(),
        "目录无 .tex 时 root_file 应为 null：{v}"
    );
}

// ---- 引擎类（真编）：需可用 bundle，标 #[ignore]；跑法 `cargo test -p latteset-server --test cli_e2e -- --ignored` ----

/// 真编闸门（与 `mcp_stdio.rs` 同口径）：env `LATTESET_TECTONIC_BUNDLE` → 回退工作区夹具
/// `test_file/tectonic-bundle`（被 gitignore）。不再探测 PATH 上的 `tectonic`。
fn bundle_fixture() -> Option<String> {
    if let Ok(v) = std::env::var("LATTESET_TECTONIC_BUNDLE") {
        let t = v.trim();
        let disabled = matches!(t.to_ascii_lowercase().as_str(), "" | "none" | "off" | "0" | "false");
        if !disabled {
            return Some(t.to_owned());
        }
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().ok()?;
    let dir = repo.join("test_file/tectonic-bundle");
    if !dir.join("SHA256SUM").is_file() {
        return None;
    }
    let url = dir.to_string_lossy().replace('\\', "/");
    let url = match url.strip_prefix("//?/") {
        Some(stripped) => stripped.to_owned(),
        None => url,
    };
    Some(format!("file:///{url}"))
}

/// 把夹具全局设置（v3）写成"用本机 bundle + 工作区缓存"——验证 CLI 子进程读设置面（而非只看环境变量）。
/// 返回 `false` = 没有可用 bundle（调用方跳过用例）。
fn configure_embedded(f: &Fixture) -> bool {
    let Some(bundle) = bundle_fixture() else {
        return false;
    };
    let cache = f.dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let settings = json!({
        "schema_version": 3,
        "compile": { "mode": "continuous", "debounce_ms": 500, "timeout_secs": 120, "new_file_wizard": true },
        "tectonic": { "bundle": bundle, "cache_dir": cache.to_string_lossy() },
        "ui": { "theme": "light" },
        "notices": [],
        "root_file": null
    });
    std::fs::write(f.config().join("settings.json"), serde_json::to_string_pretty(&settings).unwrap()).unwrap();
    true
}

#[test]
#[ignore]
fn compile_success_produces_pdf() {
    let f = Fixture::new("compile-ok");
    if !configure_embedded(&f) {
        eprintln!("跳过：没有可用 bundle（设 LATTESET_TECTONIC_BUNDLE 或放 test_file/tectonic-bundle 夹具）");
        return;
    }
    let (code, stdout, _err) = run_cli(&f, &["compile"]);
    assert_eq!(code, 0, "编译成功应退出码 0");
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(true));
    let report = &v["compile"];
    assert_eq!(report["status"], json!("success"), "{report}");
    assert_eq!(report["engine"], json!("tectonic"), "引擎恒为 tectonic");
    assert!(report["elapsed_ms"].as_u64().unwrap_or(0) > 0, "应有耗时读数");
    let pdf = report["pdf_path"].as_str().expect("成功应有 pdf_path");
    assert!(Path::new(pdf).exists(), "PDF 应存在：{pdf}");
}

#[test]
#[ignore]
fn compile_failure_reports_structured_errors_with_diagnosis() {
    let f = Fixture::new("compile-fail");
    if !configure_embedded(&f) {
        eprintln!("跳过：没有可用 bundle");
        return;
    }
    // 写坏：缺宏包 → 期望结构化错误 + 诊断（.log 权威）
    std::fs::write(
        f.path("main.tex"),
        "\\documentclass{article}\n\\begin{document}\n\\usepackage{nosuchpackagexyz}\n\\end{document}\n",
    )
    .unwrap();
    let (code, stdout, _err) = run_cli(&f, &["compile"]);
    assert_eq!(code, 1, "编译未通过应退出码 1（JSON 照常输出）");
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(false));
    let report = &v["compile"];
    assert_eq!(report["status"], json!("failed"), "{report}");
    let errors = report["errors"].as_array().expect("errors 应为数组");
    assert!(!errors.is_empty(), "应有结构化错误：{report}");
    assert!(
        errors.iter().any(|e| e.get("diagnosis").is_some()),
        "错误应带诊断（原因+怎么改）：{errors:?}"
    );
}

#[test]
#[ignore]
fn synctex_forward_then_inverse_roundtrips() {
    let f = Fixture::new("synctex");
    if !configure_embedded(&f) {
        eprintln!("跳过：没有可用 bundle");
        return;
    }
    // 先编译出 PDF + synctex 数据
    let (code, _, _) = run_cli(&f, &["compile"]);
    assert_eq!(code, 0, "synctex 用例需先编译成功");
    // forward：源码位置 → PDF 页/坐标
    let (code, stdout, _err) = run_cli(&f, &["forward", "main.tex", "4"]);
    assert_eq!(code, 0);
    let fwd = json_of(&stdout);
    assert_eq!(fwd["ok"], json!(true));
    let page = fwd["page"].as_u64().expect("forward 应给页码");
    assert!(page >= 1, "页码应 ≥ 1：{fwd}");
    // inverse：PDF 页 → 源码位置（往返能落回某处源码即可，不钉死行号）
    let (code, stdout, _err) = run_cli(&f, &["inverse", &page.to_string()]);
    assert_eq!(code, 0);
    let inv = json_of(&stdout);
    assert_eq!(inv["ok"], json!(true), "inverse 应能定位源码：{inv}");
    let source = &inv["source"];
    assert!(
        source.get("file").is_some() && source.get("line").is_some(),
        "source 应带 file/line：{inv}"
    );
}

// ---- ②负向 bundle：不静默换源（ADR-0016 决策 2）----

/// settings 配一个**不存在**的本地 bundle：headless 编译必须显式报 `io_error`（可行动文案），
/// 绝不静默成功、绝不静默改在线。开 bundle 即失败——不需要真 bundle / 引擎 / 网络，
/// 故**不标 `#[ignore]`、不进 bundle 闸门**，可直接进 CI（与上面三条真编用例不同）。
#[test]
fn compile_with_missing_bundle_reports_actionable_io_error() {
    let f = Fixture::new("compile-bad-bundle");
    // 不存在的本地 bundle：file:/// 指向夹具目录下不存在的子目录（跨平台、与 CWD 无关）。
    let bad = format!(
        "file:///{}",
        f.dir.join("no-such-bundle").to_string_lossy().replace('\\', "/")
    );
    let cache = f.dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let settings = json!({
        "schema_version": 3,
        "compile": { "mode": "continuous", "debounce_ms": 500, "timeout_secs": 120, "new_file_wizard": true },
        "tectonic": { "bundle": bad, "cache_dir": cache.to_string_lossy() },
        "ui": { "theme": "light" },
        "notices": [],
        "root_file": null
    });
    std::fs::write(
        f.config().join("settings.json"),
        serde_json::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();

    let (code, stdout, _err) = run_cli(&f, &["compile"]);
    assert_eq!(code, 1, "无效 bundle 应编译失败（退出码 1），实际 {code}");
    let v = json_of(&stdout);
    assert_eq!(v["ok"], json!(false));
    let report = &v["compile"];
    assert_eq!(
        report["status"],
        json!("io_error"),
        "无效 bundle 应报 io_error（不静默成功/换源）：{report}"
    );
    assert_eq!(report["failure"], json!("io"));
    let errors = report["errors"].as_array().expect("errors 应为数组");
    assert!(!errors.is_empty(), "io_error 应带错误条目：{report}");
    let msg = errors[0]["message"].as_str().expect("io_error 应带 message");
    assert!(
        msg.contains("宏包集") || msg.contains("bundle") || msg.contains("路径") || msg.contains("Bundle"),
        "错误应可行动（提及宏包集/bundle/路径）：{msg}"
    );
    assert!(report["pdf_path"].is_null(), "失败不应有 pdf_path");
}
