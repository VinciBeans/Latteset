// 基准统计助手（自 bench-embedded.mjs 逐字外移）。
//
// 职责：对单口径的编译记录做相位统计、离群标记与口径汇总。
// 仅依赖 bench-util 的 median/stats/r1；无路径/进程等顶层状态。

import { median, stats, r1 } from "./bench-util.mjs";

function phaseStats(records) {
  const ok = records.map((r) => r.phase).filter(Boolean);
  const col = (k) => stats(ok.map((p) => p[k]));
  const total = col("engine_total_ms");
  const share = (k) => {
    const v = col(k);
    if (!v.median || !total.median) return null;
    return Math.round((v.median / total.median) * 1000) / 10;
  };
  return {
    n: ok.length,
    format_ms: col("format_ms"),
    typeset_ms: col("typeset_ms"),
    convert_ms: col("convert_ms"),
    engine_total_ms: total,
    prep_ms: col("prep_ms"),
    post_ms: col("post_ms"),
    preview_ms: col("preview_ms"),
    preview_paints: col("preview_paints"),
    format_read_ms: col("format_read_ms"),
    bundle_read_ms: col("bundle_read_ms"),
    format_cached: ok.map((p) => p.format_cached),
    passes: ok.map((p) => p.passes),
    pages: ok.map((p) => p.pages),
    reused_pdf: ok.map((p) => p.reused_pdf),
    share_pct: {
      format: share("format_ms"),
      typeset: share("typeset_ms"),
      convert: share("convert_ms"),
      preview: share("preview_ms"),
    },
  };
}

/**
 * 离群检测（**保留并标注**，不剔除）：同口径同档 N 次里，某次与中位偏差 > 阈值即标出。
 * 阈值按口径给：cold 类固定成本大，20% 才说明真异常；noop/edit 热路径波动小，25%。
 */
function flagOutliers(records) {
  const vals = records.map((r) => r.elapsed_ms).filter((x) => typeof x === "number");
  const med = median(vals);
  const out = [];
  if (!med) return out;
  for (const r of records) {
    if (typeof r.elapsed_ms !== "number" || !med) continue;
    const dev = Math.abs(r.elapsed_ms - med) / med;
    if (dev > 0.2) out.push({ index: r.index, label: r.label, elapsed_ms: r.elapsed_ms, median_ms: r1(med), deviation_pct: r1(dev * 100) });
  }
  return out;
}

function summarizeCondition(records) {
  const elapsed = records.map((r) => r.elapsed_ms).filter((x) => typeof x === "number");
  return {
    n: records.length,
    elapsed_ms: stats(elapsed),
    wall_ms: stats(records.map((r) => r.wall_ms)),
    process_overhead_ms: stats(records.map((r) => r.process_overhead_ms)),
    phase: phaseStats(records),
    kinds: records.map((r) => r.kind),
    a_hit: records.map((r) => r.a_hit),
    passes: records.map((r) => r.passes),
    exit_codes: records.map((r) => r.exit_code),
    outliers: flagOutliers(records),
  };
}

export { summarizeCondition };
