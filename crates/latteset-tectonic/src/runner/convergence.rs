//! 收敛与 quick-pass 判定（自 runner.rs 逐字外移）。
//!
//! 职责：重跑上限 / quick-pass 预算常量与收敛判定、中间产物快照 / 预热、捕获表字节数。

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::io::SharedCapture;

/// 重跑上限（上游 `DEFAULT_MAX_TEX_PASSES = 6`）：防"每趟都在变"的文档把编译拖死。
pub(crate) const MAX_TEX_PASSES: usize = 6;

/// **编辑触发档的收敛预算**（2026-09-15）：把「草稿」从固定档变成**判定结果**。
///
/// 编辑触发的请求原先无条件单趟即停（"引用/目录落后一趟"就是草稿的语义，由 ㉘ 的
/// 「引用待更新」+ 空闲收敛兜底）。库形态里这个前提不成立：重跑循环与中间产物指纹本来就在，
/// 而"这一趟到底落没落后"是**可判定**的 ⇒ 让它在预算内自己跑到稳定，收敛就报 `Full`。
/// 前端 `draft` 取自**实际**强度（`scheduler/actor.rs` 终态按 `outcome.kind` 报）⇒ 不亮提示，
/// 且 `useIdleConvergence` 只看 `draft` ⇒ 也不会再排一次多余的 Full。
///
/// 预算取 2000 ms **与前端空闲收敛的 `DELAY_MS` 同值**：编辑触发档只要能在"那 2 s 等待"之内
/// 收敛，就严格优于"先给落后档、等 2 s 再补一趟"。超预算（或第 1 趟本身就慢，见
/// [`QUICK_FIRST_PASS_MAX`]）⇒ 停在草稿态，行为与今天完全一致。
pub(crate) const QUICK_CONVERGENCE_BUDGET: Duration = Duration::from_millis(2000);

/// 编辑触发档最多跑几趟（`Full` 的上限仍是 [`MAX_TEX_PASSES`]）。
/// 取 3 的依据：实测冷启收敛档最坏就是 3 趟（`cite` 夹具 954 ms），再多就该交给空闲收敛。
pub(crate) const QUICK_MAX_PASSES: usize = 3;

/// 编辑触发档"继续追收敛"的**额外前提：第 1 趟本身要够快**（= [`QUICK_CONVERGENCE_BUDGET`] 的一半，
/// 关系由单测钉住 —— `Duration` 的除法不是 const fn，这里只能写字面量）。
///
/// 为什么不能只看总预算：预算是**跑完一趟之后**才检查的。实测反例（125 页 / 462 KB 夹具，
/// 2026-09-15）：一趟 1.7 s，`elapsed < 预算` 成立 ⇒ 又跑了一趟，两次共 **3846 ms**，而中间产物
/// 仍在变 ⇒ 最终还是 `Quick`（草稿态）。也就是说只看总预算时，大文档要**白付一趟**才能回到原行为。
///
/// 所以文档一旦"一趟就接近预算"，就停在草稿态（与 ㉘ 原样一致），正确性交给空闲收敛去追。
/// 1 s 的取舍：一趟 ≤1 s 的文档，"编辑触发档自己收敛"（1–3 趟、≤2 s）严格快于
/// "草稿 + 2 s 等待 + 再补一趟"；一趟 >1 s 的文档，多跑一趟的代价已经吃掉全部好处。
pub(crate) const QUICK_FIRST_PASS_MAX: Duration = Duration::from_millis(1000);

/// 超时后给协作式取消的**收尾等待**：置标志 → 引擎在下一个 I/O 回调处中止 → `.log`/状态环
/// 才完整。超过这个上界就不再等（引擎可能卡在 C 侧一段长计算里，那正是需要如实报告的情形）。
pub(crate) const TIMEOUT_CANCEL_GRACE: Duration = Duration::from_millis(1500);

/// 编辑触发档还能不能再跑一趟（纯函数：单测直接打边界）。
///
/// `passes` 是**已经跑完**的趟数（≥1），`first_pass` 是第 1 趟的墙钟，`loop_elapsed` 从排版循环
/// 开始计时（不含 format 趟 —— 冷缓存生成 `.fmt` 的开销不该吃掉编辑触发档的额度）。
pub(crate) fn quick_pass_allowed(passes: usize, first_pass: Duration, loop_elapsed: Duration) -> bool {
    passes < QUICK_MAX_PASSES
        && first_pass < QUICK_FIRST_PASS_MAX
        && loop_elapsed < QUICK_CONVERGENCE_BUDGET
}

/// 快照 rerun 相关中间产物的内容摘要（名字 → 摘要）。两趟之间比较它决定要不要再跑。
///
/// 覆盖哪些后缀见 [`crate::RERUN_EXTENSIONS`]（那张表同时决定"哪些 `tmp/` 副本可以当输入"）。
pub(crate) fn rerun_snapshot(shared: &SharedCapture) -> std::collections::BTreeMap<String, u64> {
    use std::hash::{Hash, Hasher};
    let c = shared.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::collections::BTreeMap::new();
    for (name, data) in c.files.iter() {
        if crate::RERUN_EXTENSIONS.iter().any(|ext| name.ends_with(ext)) {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            data.hash(&mut h);
            out.insert(name.clone(), h.finish());
        }
    }
    out
}

/// 把**上一趟留在 `tmp/` 的中间产物预热进内存层**。
///
/// 为什么需要：重跑判据是"这一趟写出来的 vs 这一趟开始前已有的"，而"开始前已有的"如果不含
/// `tmp/` 里的上一趟副本，就永远是空的 ⇒ **每次编译都必跑 2 趟**（实测：清 tmp 后 2 趟、
/// 不清也是 2 趟）。预热之后，重复编译一份**已经收敛**的文档只需 1 趟。
///
/// 与 [`TectonicIo::disk_path`] 的 `tmp/` 兜底是同一件事的两面：那个让引擎读得到，
/// 这个让重跑判据看得见。两处都用 [`crate::RERUN_EXTENSIONS`]，不会漂移。
///
/// **必须递归**：`\include` 分章时子目录里也有要回读的中间产物（`chapters/chNN.aux`），
/// 只看 `tmp/` 顶层会让它们每趟都算"新出现" ⇒ 多文件档永远收敛不了（实测：28 页 8 章档
/// 去掉递归后每轮都稳定多跑一趟排版）。键要用引擎的**相对名**（正斜杠），
/// 否则 `chapters\ch01.aux` 与引擎写的 `chapters/ch01.aux` 对不上、预热等于没做。
pub(crate) fn seed_previous_intermediates(shared: &SharedCapture, tmp_dir: &Path) {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let mut stack = vec![tmp_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue; // 首次编译没有 tmp/，正常
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Ok(rel) = path.strip_prefix(tmp_dir) else {
                continue;
            };
            let name = rel.to_string_lossy().replace('\\', "/");
            if crate::RERUN_EXTENSIONS.iter().any(|ext| name.ends_with(ext)) {
                found.push((name, path));
            }
        }
    }
    // 读盘在锁外做完再入库：捕获表的锁在编译期是热的，不该抱着它做 IO。
    let mut c = shared.lock().unwrap_or_else(|e| e.into_inner());
    for (name, path) in found {
        if let Ok(bytes) = std::fs::read(&path) {
            c.files.insert(name, bytes);
        }
    }
}

/// 捕获表里某个输出已写的字节数。
pub(crate) fn capture_len(shared: &SharedCapture, name: &str) -> usize {
    shared.lock().unwrap_or_else(|e| e.into_inner()).files.get(name).map_or(0, Vec::len)
}
