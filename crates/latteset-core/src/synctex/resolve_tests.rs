//! `resolve` 的回归测试（反向定位策略 + 根文件路径推导）。
//!
//! （模块拆分：自 resolve.rs 内联 `mod tests` 逐字外移，逻辑与断言不变；
//!   与 `log_parser/diagnosis_tests.rs` 同款先例。）
use super::resolve::{pdf_path_for_root, resolve_inverse, synctex_data_path, FALLBACK_Y_OFFSETS};
use super::{SourcePosition, SyncTexError, SyncTexPosition};
use crate::synctex::SyncTexProvider;
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 按 y 值回答的假 provider：`[0]=Err`, 其余 y → 指定文件/行。
struct FakeProvider {
    /// (y 偏移 → (文件, 行))；用 `None` 表示该点报错
    answers: Mutex<Vec<(f32, Option<(String, u32)>)>>,
    calls: Mutex<Vec<f32>>,
}

impl FakeProvider {
    fn new(base_y: f32, answers: Vec<(f32, Option<(&str, u32)>)>) -> Self {
        Self {
            answers: Mutex::new(
                answers
                    .into_iter()
                    .map(|(dy, v)| (base_y + dy, v.map(|(f, l)| (f.to_string(), l))))
                    .collect(),
            ),
            calls: Mutex::new(Vec::new()),
        }
    }
    fn calls(&self) -> Vec<f32> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl SyncTexProvider for FakeProvider {
    async fn forward(&self, _src: &SourcePosition, _pdf: &Path) -> Result<SyncTexPosition, SyncTexError> {
        unreachable!()
    }
    async fn inverse(&self, pos: &SyncTexPosition, _pdf: &Path) -> Result<SourcePosition, SyncTexError> {
        self.calls.lock().unwrap().push(pos.y);
        let answers = self.answers.lock().unwrap();
        match answers.iter().find(|(y, _)| (*y - pos.y).abs() < 0.01) {
            Some((_, Some((file, line)))) => Ok(SourcePosition {
                file: PathBuf::from(file),
                line: *line,
                column: -1,
            }),
            _ => Err(SyncTexError::Io("文件被占用".into())),
        }
    }
}

const ROOT: &str = "/proj";
const PDF: &str = "/proj/main.pdf";

/// 固定返回同一种错误的假 provider（用来量"候选回落循环跑了几次"，roadmap ㊱）。
struct FailingProvider {
    err: SyncTexError,
    calls: Mutex<u32>,
}

#[async_trait]
impl SyncTexProvider for FailingProvider {
    async fn forward(&self, _src: &SourcePosition, _pdf: &Path) -> Result<SyncTexPosition, SyncTexError> {
        unreachable!()
    }
    async fn inverse(&self, _pos: &SyncTexPosition, _pdf: &Path) -> Result<SourcePosition, SyncTexError> {
        *self.calls.lock().unwrap() += 1;
        Err(self.err.clone())
    }
}

/// **数据级失败**（同步数据不存在 / 正被重写）⇒ 立刻放弃位置回落，只查一次。
#[tokio::test]
async fn data_level_failure_stops_the_fallback_loop() {
    for err in [
        SyncTexError::Unavailable("还没编译过".into()),
        SyncTexError::Busy("正被重写".into()),
    ] {
        let want = err.to_string();
        let p = FailingProvider { err, calls: Mutex::new(0) };
        let r = resolve_inverse(&p, Path::new(ROOT), Path::new(PDF), 3, 100.0, 600.0).await;
        assert!(r.source.is_none());
        assert_eq!(*p.calls.lock().unwrap(), 1, "数据级失败不该把 5 个 y 候选都试一遍");
        assert!(r.note.unwrap().contains(&want), "提示要带原始原因");
    }
}

/// **位置级失败**（这个点上没有映射）⇒ 5 档偏移照旧全试（㉒ 的回落行为不能回归）。
#[tokio::test]
async fn parse_miss_keeps_trying_all_candidates() {
    let p = FailingProvider {
        err: SyncTexError::Parse("此处没有可用的源码映射".into()),
        calls: Mutex::new(0),
    };
    let r = resolve_inverse(&p, Path::new(ROOT), Path::new(PDF), 3, 100.0, 600.0).await;
    assert!(r.source.is_none());
    assert_eq!(
        *p.calls.lock().unwrap() as usize,
        FALLBACK_Y_OFFSETS.len(),
        "位置级失败要继续回落（候选表有几档就试几档）"
    );
}

#[tokio::test]
async fn direct_hit_has_no_note_and_single_call() {
    let p = FakeProvider::new(600.0, vec![(0.0, Some(("/proj/chapters/a.tex", 12)))]);
    let r = resolve_inverse(&p, Path::new(ROOT), Path::new(PDF), 3, 100.0, 600.0).await;
    assert_eq!(r.source.unwrap().line, 12);
    assert!(r.note.is_none(), "正常命中不该有提示");
    assert_eq!(p.calls().len(), 1, "正常路径只查一次");
}

#[tokio::test]
async fn generated_hit_falls_back_to_nearest_source() {
    // 原点命中 tmp/main.toc，向上 40pt 命中 main.tex（复刻 multifile 目录区的实测形态）
    let p = FakeProvider::new(
        600.0,
        vec![
            (0.0, Some(("/proj/tmp/main.toc", 15))),
            (-40.0, Some(("/proj/main.tex", 37))),
        ],
    );
    let r = resolve_inverse(&p, Path::new(ROOT), Path::new(PDF), 3, 100.0, 600.0).await;
    let src = r.source.expect("应回落到源码");
    assert_eq!(src.file, PathBuf::from("/proj/main.tex"));
    assert_eq!(src.line, 37);
    assert!(r.note.unwrap().contains("已回落"));
}

#[tokio::test]
async fn generated_only_reports_which_file_instead_of_jumping() {
    // 五个探测点全落在生成文件上 → 不给源码，只在提示里点名文件
    let p = FakeProvider::new(
        600.0,
        FALLBACK_Y_OFFSETS
            .iter()
            .map(|dy| (*dy, Some(("/proj/tmp/main.toc", 15))))
            .collect(),
    );
    let r = resolve_inverse(&p, Path::new(ROOT), Path::new(PDF), 3, 100.0, 600.0).await;
    assert!(r.source.is_none(), "生成文件不该被当源码返回");
    let note = r.note.unwrap();
    assert!(note.contains("main.toc"), "{note}");
    assert!(note.contains("自动生成"), "{note}");
}

#[tokio::test]
async fn outside_project_is_reported_not_opened() {
    let p = FakeProvider::new(600.0, vec![(0.0, Some(("C:/texlive/base/article.cls", 9)))]);
    let r = resolve_inverse(&p, Path::new(ROOT), Path::new(PDF), 1, 10.0, 600.0).await;
    assert!(r.source.is_none());
    assert!(r.note.unwrap().contains("article.cls"));
}

#[tokio::test]
async fn all_calls_failing_reports_sync_error() {
    let p = FakeProvider::new(600.0, vec![]); // 所有点都 Err
    let r = resolve_inverse(&p, Path::new(ROOT), Path::new(PDF), 1, 10.0, 600.0).await;
    assert!(r.source.is_none());
    assert!(r.note.unwrap().contains("同步失败"));
    assert_eq!(p.calls().len(), FALLBACK_Y_OFFSETS.len(), "失败也会按偏移扫一遍");
}

#[test]
fn pdf_and_synctex_paths_follow_root_stem() {
    let root = Path::new("/proj");
    assert_eq!(
        pdf_path_for_root(root, Some(Path::new("/proj/css/thesis.tex"))),
        PathBuf::from("/proj/thesis.pdf")
    );
    assert_eq!(
        synctex_data_path(root, Some(Path::new("/proj/css/thesis.tex"))),
        PathBuf::from("/proj/tmp/thesis.synctex.gz")
    );
    // 嵌套根文件只取 stem（与 runner 的 tmp/<stem>.pdf 约定一致）
    assert_eq!(pdf_path_for_root(root, None), PathBuf::from("/proj/main.pdf"));
}
