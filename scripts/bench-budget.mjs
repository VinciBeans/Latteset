// 内嵌 Tectonic 基准的预算评估与两轮复现比较（自 bench-embedded.mjs 逐字外移）。
//
// 职责：budgetVerdict（单档延迟预算判定）、evaluateBudgets（汇总各档预算行）与 compareWith
// （两轮独立运行的同档同口径 elapsed_ms 中位差比较）。供 bench-embedded.mjs 主流程共享，
// 本模块无主流程副作用。

import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { BUDGET, CONDITION_ORDER, DEBOUNCE_MS, PREVIEW_MS, ROOT } from "./bench-embedded-config.mjs";
import { r1 } from "./bench-util.mjs";
import { rel } from "./bench-tools.mjs";

// ---------------------------------------------------------------- 预算与复现比较

function budgetVerdict(tier, elapsedMs) {
  const b = BUDGET[tier.class] || BUDGET.large;
  const verdict = elapsedMs == null ? "N/A" : elapsedMs <= b.excellent ? "EXCELLENT" : elapsedMs <= b.pass ? "PASS" : "FAIL";
  return { class: tier.class, budget: b, verdict };
}

function evaluateBudgets(tierResults, tiers) {
  const rows = [];
  for (const tier of tiers) {
    const r = tierResults[tier.name];
    if (!r || r.status !== "ok") continue;
    const cold = r.stats["cold-format"]?.elapsed_ms?.median ?? null;
    const edit = r.stats.edit?.elapsed_ms?.median ?? null;
    const edit2 = r.stats.edit2?.elapsed_ms?.median ?? null;
    const coldV = budgetVerdict(tier, cold);
    // edit→出图 = debounce + 编译中位 + 前端预览估算（旧 bench.mjs 的端到端口径）
    const e2eEdit = edit == null ? null : r1(DEBOUNCE_MS + edit + PREVIEW_MS);
    const e2eEdit2 = edit2 == null ? null : r1(DEBOUNCE_MS + edit2 + PREVIEW_MS);
    const edit2V = budgetVerdict(tier, e2eEdit2);
    rows.push({
      tier: tier.name,
      class: tier.class,
      cold_ms: cold,
      cold_verdict: coldV.verdict,
      cold_budget: coldV.budget,
      edit_ms: edit,
      edit2_ms: edit2,
      e2e_edit_ms: e2eEdit,
      e2e_edit2_ms: e2eEdit2,
      e2e_edit2_verdict: edit2V.verdict,
      e2e_budget: edit2V.budget,
      fail: coldV.verdict === "FAIL" || edit2V.verdict === "FAIL",
    });
  }
  return rows;
}

/** 两轮独立运行比较：同档同口径 `elapsed_ms` 中位差（%）。任务口径：<10%。 */
function compareWith(prevPath, report) {
  if (!prevPath) return null;
  const abs = resolve(ROOT, prevPath);
  if (!existsSync(abs)) return { path: rel(abs), exists: false, note: "上一轮 JSON 不存在，跳过比较" };
  let prev;
  try {
    prev = JSON.parse(readFileSync(abs, "utf8"));
  } catch (e) {
    return { path: rel(abs), exists: true, error: String(e), note: "上一轮 JSON 解析失败，跳过比较" };
  }
  const rows = [];
  let maxAbs = 0;
  for (const tier of Object.keys(report.tiers)) {
    const cur = report.tiers[tier];
    const old = prev.tiers ? prev.tiers[tier] : null;
    if (!old) continue;
    for (const cond of CONDITION_ORDER) {
      const a = cur.stats?.[cond]?.elapsed_ms?.median ?? null;
      const b = old.stats?.[cond]?.elapsed_ms?.median ?? null;
      if (a == null || b == null) continue;
      const delta = b === 0 ? 0 : ((a - b) / b) * 100;
      maxAbs = Math.max(maxAbs, Math.abs(delta));
      rows.push({ tier, condition: cond, run1_ms: b, run2_ms: a, delta_pct: r1(delta), within_10pct: Math.abs(delta) <= 10 });
    }
  }
  return {
    path: rel(abs),
    prev_generated_at: prev.generatedAt ?? null,
    rows,
    max_abs_delta_pct: r1(maxAbs),
    within_10pct: rows.every((r) => r.within_10pct),
  };
}

export { evaluateBudgets, compareWith };
