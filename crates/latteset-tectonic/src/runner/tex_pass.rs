//! TeX 趟执行与外部工具检测（自 runner.rs 逐字外移）。
//!
//! 职责：跑一趟 TeX（`run_tex_pass`）、按 `.aux` 是否含 `\bibdata` 判定要不要跑 BibTeX，
//! 以及 biber / makeindex / glossaries 三类外部工具的检出与能力边界提示
//! （内嵌引擎不运行外部工具，检出即如实说明、不静默降级）。

use std::time::SystemTime;

use tectonic_bridge_core::CoreBridgeLauncher;
use tectonic_engine_xetex::TexEngine;

use crate::io::SharedCapture;

use super::capture::capture_text;

/// 跑一趟 TeX（上游 `tex_pass` 每次新建一个引擎实例，这里照抄）。
///
/// `halt_on_error(true)` 与显式 `build_date` 的理由见调用点注释（D-2 / D4）。
pub(crate) fn run_tex_pass(
    launcher: &mut CoreBridgeLauncher<'_>,
    input: &str,
    what: &str,
) -> Result<(), String> {
    let mut tex = TexEngine::default();
    tex.halt_on_error_mode(true);
    tex.synctex(true); // ≡ 子进程档的 `--synctex`
    tex.build_date(SystemTime::now());
    tex.process(launcher, crate::FORMAT_NAME, input)
        // `Ok(TexOutcome::Errors)` **不在此处失败**：与上游 `tex_pass` 同口径 —— 排版趟的错误由
        // 收尾时的 `.log` 解析成结构化 `ContentError` 交给用户，这里只拦引擎硬错。
        .map(|_outcome| ())
        .map_err(|e| format!("{what}失败：{e:#}"))
}

/// 哪些 `.aux` 要求跑 BibTeX（上游 `is_bibtex_needed`：**`.aux` 里出现 `\bibdata`**）。
///
/// 为什么按 aux 而不是扫源码：`\cite` 配 `thebibliography` 时**不需要** BibTeX，而
/// `\bibliography{refs}` 才会往 `.aux` 写 `\bibdata`。按源码里的 `\cite` 判会白跑一趟。
///
/// 与上游的一处**有意收窄**：上游 `bibtex_pass` 对该层里**所有** `.aux` 各跑一次（`\include`
/// 分章时章 aux 也在内），而章 aux 通常没有 `\bibdata` ⇒ BibTeX 只会吐一句
/// `I found no \bibdata command`。我们只对**含 `\bibdata` 的 aux** 跑：单文件情形与上游完全一致，
/// 分章 + 每章各带 `\bibliography` 的情形也照样覆盖，只是不再产生那句噪音。
pub(crate) fn aux_files_requesting_bibtex(shared: &SharedCapture, primary_aux: &str) -> Vec<String> {
    const BIBDATA: &[u8] = b"\\bibdata";
    let c = shared.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    // 主 aux 排在最前（上游口径：`tex_aux_path` 优先）
    if let Some(f) = c.files.get(primary_aux) {
        if f.windows(BIBDATA.len()).any(|s| s == BIBDATA) {
            out.push(primary_aux.to_owned());
        }
    }
    for (name, f) in c.files.iter() {
        if name.ends_with(".aux")
            && name != primary_aux
            && f.windows(BIBDATA.len()).any(|s| s == BIBDATA)
        {
            out.push(name.clone());
        }
    }
    out
}

/// 捕获表里是否**出现过**某个输出名（`\openout` 打开过它，哪怕内容为空）。
fn has_capture(shared: &SharedCapture, name: &str) -> bool {
    shared.lock().unwrap_or_else(|e| e.into_inner()).files.contains_key(name)
}

/// 是否**真的**请求 biber（上游 `check_biber_requirement`：biblatex 会写 `<主文件名>.run.xml`）。
///
/// ⚠ 判据**不能只看 `.run.xml` 是否存在**（阶段① review E2 实测）：biblatex 的
/// `backend=bibtex` 也写 `.run.xml`，但里面是 `<binary>bibtex</binary>`、`biber` **0 处**，
/// 参考文献照常生成 —— 只看文件存在就会把这类文档误报成"需要 biber"。
/// 上游 Tectonic 自己的判据也是扫 XML 里的 `<binary>` 文本
/// （`test_file/tectonic-src/src/driver.rs:2147-2167`），看不到 `biber` 就不跑 biber。
pub(crate) fn run_xml_requests_biber(shared: &SharedCapture, stem: &str) -> bool {
    let text = capture_text(shared, &format!("{stem}.run.xml"));
    run_xml_binary_requests_biber(&text)
}

/// 纯文本判定（见 [`run_xml_requests_biber`]）：扫每个 `<binary>` 元素的文本，等于 `biber` 才算。
///
/// 读不到 / 没有闭合标签 → **不算**（宁可漏报也不误报：误报会把参考文献已生成的文档说成不支持）。
pub(crate) fn run_xml_binary_requests_biber(text: &str) -> bool {
    const OPEN: &str = "<binary>";
    const CLOSE: &str = "</binary>";
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        rest = &rest[start + OPEN.len()..];
        let Some(end) = rest.find(CLOSE) else { return false };
        if rest[..end].trim() == "biber" {
            return true;
        }
        rest = &rest[end + CLOSE.len()..];
    }
    false
}

/// 三类外部工具（biber / makeindex / glossaries）的检出：内嵌形态不跑外部工具 ⇒ 检出后
/// **不得声称已收敛**（kind 会退回 Quick）。检出信号取上游口径：
/// biber = `.run.xml` 里真的写 `<binary>biber</binary>`（`check_biber_requirement`），
/// 不是只看文件存在（backend=bibtex 也写 `.run.xml`）。
/// 多信号同时命中时取**最后一个**（与原内联三段 if 的赋值顺序一致）。
/// （run_engines 原子拆分②：从排版循环逐字抽出，语义不变。）
pub(crate) fn detect_unsupported_tools(shared: &SharedCapture, stem: &str) -> Option<&'static str> {
    let mut tool = None;
    if run_xml_requests_biber(shared, stem) {
        tool = Some("biber（biblatex）");
    }
    if has_capture(shared, &format!("{stem}.idx")) {
        tool = Some("makeindex（`.idx`）");
    }
    if has_capture(shared, &format!("{stem}.glo")) {
        tool = Some("glossaries（`.glo`）");
    }
    tool
}

/// 三类外部工具的**能力边界提示**（D3①；ADR-0015 第 4 条：检出即如实说明，不静默降级）。
///
/// 判据是工具自己的中间产物：`<stem>.run.xml` 里真的请求了 `<binary>biber</binary>`（biblatex）、
/// `<stem>.idx`（makeindex）、`<stem>.glo`（glossaries）。
///
/// 三类工具的实际形态不同（阶段② T9 真机实测，2026-11）：
/// - **biber**：**外部程序**（不随本产品分发），而**内嵌引擎不运行外部工具**（没有上游子进程驱动的
///   `external_tool_pass`）⇒ biber 在 PATH 上也不会被跑、不产 `.bbl`，引用/参考文献可能停在未解析状态。
///   **不得沿用子进程形态的「引擎调用 biber、缺失/版本不匹配才失败」口径**（那是子进程的事实）；
///   出路是 biblatex 改 `backend=bibtex`（走内建 BibtexEngine）或先自行生成 `.bbl`。
/// - **makeindex / glossaries**：引擎**不会**自动运行它们（只跳过那一步）⇒ "编译成功但索引/术语表为空"。
///
/// 文案只给**本产品内真实可行的出路**（Tectonic 自带 bundle、不依赖 TeX Live；"换用完整 TeX Live"
/// 在产品里没有对应操作，等于没给出路）。
pub(crate) const BIBER_NOTICE: &str = "检测到该文档需要外部 biber（biblatex）：Latteset 内嵌引擎不运行外部工具，\
     引用/参考文献可能停在未解析状态（不会生成 .bbl）。出路：① biblatex 写 \
     \\usepackage[backend=bibtex]{biblatex}（走内建 BibTeX，正常生成 .bbl，改动最小）；\
     ② 或改用传统 \\bibliography{...} + \\bibliographystyle{...}（同样走内建 BibTeX）；\
     ③ 留在 biber 上：先在本机命令行用 biber 生成 .bbl 再编译（引擎会读项目里的 .bbl；\
     本机 biber 的版本要与文档的 biblatex 匹配），或改用支持外部工具的其它构建流程；\
     ④ 先接受引用显示为空。";

const MAKEINDEX_NOTICE: &str = "检测到文档需要 makeindex（索引）：Latteset 内嵌引擎不会自动运行 makeindex，\
     生成的 PDF 里索引为空。出路：暂时去掉 \\makeindex/\\printindex（在正文里手工列出条目），或在命令行对项目里 \
     该文档的 <stem>.idx 跑一次 makeindex 后再编译；也可以接受索引为空。";

const GLOSSARIES_NOTICE: &str = "检测到文档需要 glossaries（术语表）：Latteset 内嵌引擎不会自动运行 \
     makeglossaries，术语表为空。出路：暂时去掉 \\makeglossaries/\\printglossaries，或在命令行跑一次 \
     makeglossaries 后再编译；也可以接受术语表为空。";

/// 编译**成功后**要报给用户的外部工具提示（无命中 = 空表；顺序即提示顺序）。
pub(crate) fn external_tool_notices(shared: &SharedCapture, stem: &str) -> Vec<&'static str> {
    let mut notices = Vec::new();
    if run_xml_requests_biber(shared, stem) {
        notices.push(BIBER_NOTICE);
    }
    if has_capture(shared, &format!("{stem}.idx")) {
        notices.push(MAKEINDEX_NOTICE);
    }
    if has_capture(shared, &format!("{stem}.glo")) {
        notices.push(GLOSSARIES_NOTICE);
    }
    notices
}
