//! SyncTeX 反向定位的**策略层**（roadmap ⑤/㉒/⑥-P0-3）：GUI 命令面与 headless CLI/MCP 共用一份。
//!
//! 背景（2026-09 实测）：`synctex edit` 在**生成内容**上会返回生成它的中间文件——点 `multifile`
//! 第 3 页目录区得到 `tmp/main.toc:15`，而同一屏往上 50pt 就是 `main.tex:37`。直接把生成文件当
//! 跳转目标，用户/Agent 都会拿到一屏"没人写过"的内容。
//!
//! 策略（与 [`super::classify`] 配合）：
//! 1. 先按给定点定位；命中项目内源码 → 直接返回（`note = None`，正常路径零额外开销）；
//! 2. 命中生成产物/项目外文件 → 在 y 方向按 `[0, ±40, ±80]` **就近探测**，取第一个项目内源码，
//!    并在 `note` 里说明"已回落"；
//! 3. 全落空 → `source = None` + 一句人话（生成文件名 / 项目外文件名 / 同步数据缺失）。
//!
//! 为什么放在 core：这段逻辑此前只在 `src-tauri` 命令面里，headless 侧要么复制一份、要么行为漂移；
//! 它只依赖 core 自己的 [`SyncTexProvider`] 抽象，天然属于这里（ADR-0006：core 无 IO，IO 经 trait）。

use super::classify::{classify_inverse_target, InverseTarget};
use super::model::{SourcePosition, SyncTexError, SyncTexPosition};
use super::provider::SyncTexProvider;
use std::path::{Path, PathBuf};

/// 就近探测的 y 偏移（PDF 点；正数 = 页面下方）。顺序即优先级：越靠前越"近"。
pub const FALLBACK_Y_OFFSETS: [f32; 5] = [0.0, -40.0, 40.0, -80.0, 80.0];

/// 反向定位结果（可跳转源码 + 给用户/Agent 的一句话）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InverseResolution {
    /// 可跳转的源码位置；`None` = 该处没有可打开的源码。
    pub source: Option<SourcePosition>,
    /// 失败原因 / 回落说明；`None` = 正常直连。
    pub note: Option<String>,
}

impl InverseResolution {
    fn without_source(note: impl Into<String>) -> Self {
        Self {
            source: None,
            note: Some(note.into()),
        }
    }
}

/// PDF 位置 → 源码位置，命中生成产物时就近回落（见模块文档）。
///
/// `root` = 项目根（用于分类命中目标）；`pdf` = 项目根的 PDF 副本。
pub async fn resolve_inverse(
    provider: &dyn SyncTexProvider,
    root: &Path,
    pdf: &Path,
    page: u32,
    x: f32,
    y: f32,
) -> InverseResolution {
    let mut first_target: Option<InverseTarget> = None;
    let mut last_err: Option<SyncTexError> = None;

    for (i, dy) in FALLBACK_Y_OFFSETS.iter().enumerate() {
        let pos = SyncTexPosition { page, x, y: y + dy };
        match provider.inverse(&pos, pdf).await {
            Ok(hit) => match classify_inverse_target(root, &hit.file) {
                InverseTarget::Source(file) => {
                    let note = (i > 0).then(|| {
                        format!(
                            "此处是自动生成的内容，已回落到最近的源码（{}:{}）",
                            file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                            hit.line
                        )
                    });
                    return InverseResolution {
                        source: Some(SourcePosition {
                            file,
                            line: hit.line,
                            column: hit.column,
                        }),
                        note,
                    };
                }
                other => {
                    // 记录**第一次**命中的非源码目标（原点那次最有信息量，用于提示文案）
                    if first_target.is_none() {
                        first_target = Some(other);
                    }
                }
            },
            Err(e) => {
                // **数据级失败就不必再试位置候选**（roadmap ㊱，2026-09-17）：`Unavailable`（没编译过）
                // 与 `Busy`（正被重写）都是"整份同步数据用不了"—— 换 y 偏移不会变好，继续循环只会把
                // provider 的退避**乘上候选数**（实测 5 × 625 ms ≈ **3.13 s**）。位置级失败（`Parse`：
                // 这个点上没有映射）才继续回落 —— 那正是这几档偏移的用途。
                let data_level = matches!(e, SyncTexError::Unavailable(_) | SyncTexError::Busy(_));
                if last_err.is_none() {
                    last_err = Some(e);
                }
                if data_level {
                    break;
                }
            }
        }
    }

    match first_target {
        Some(InverseTarget::Generated(f)) => InverseResolution::without_source(format!(
            "此处来自自动生成的文件 {}（目录/参考文献/索引等由 LaTeX 生成），没有对应的源码行",
            base_name(&f)
        )),
        Some(InverseTarget::OutsideProject(f)) => InverseResolution::without_source(format!(
            "此处来自项目外的文件 {}（系统宏包/文档类），无法在编辑器里打开",
            base_name(&f)
        )),
        // 一次都没拿到映射：多半是"还没编译过"或同步数据正被重写
        _ => InverseResolution::without_source(match last_err {
            Some(e) => format!("同步失败：{e}"),
            None => "此处没有对应的源码位置".to_string(),
        }),
    }
}

fn base_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// 根文件对应的 PDF 路径（项目根下的同名副本，见 design.md 产物位置）。
///
/// 根文件缺失时退化为 `main.pdf`（与调度的"未确定根文件不编译"配合，不会真的用到）。
pub fn pdf_path_for_root(root: &Path, root_file: Option<&Path>) -> PathBuf {
    let stem = root_file
        .and_then(|f| f.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "main".into());
    root.join(format!("{stem}.pdf"))
}

/// `.synctex.gz` 所在路径（内嵌引擎 OUT_DIR=tmp，runner 镜像产物到 tmp/）。
pub fn synctex_data_path(root: &Path, root_file: Option<&Path>) -> PathBuf {
    let stem = root_file
        .and_then(|f| f.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "main".into());
    root.join("tmp").join(format!("{stem}.synctex.gz"))
}
