// 内嵌 Tectonic 基准的单档测量引擎（自 bench-embedded.mjs 逐字外移）。
//
// 职责：清理与编辑助手（cleanFormats/cleanProject/makeCommentEdit/makeRealEdit）、单次编译记录
// （compileRecord）与单档测量（measureTier：逐条件采样、汇总统计与口径自证）。measureTier 依赖
// compileRecord 与清理助手，故三者同属一个内聚单元一并外移。供 bench-embedded.mjs 主流程共享，
// 本模块无主流程副作用。

import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { CONDITION_ORDER, FORMATS, LOGS, SAMPLES } from "./bench-embedded-config.mjs";
import { dirStats, r1 } from "./bench-util.mjs";
import { summarizeCondition } from "./bench-stats.mjs";
import { rel, runCli } from "./bench-tools.mjs";

// ---------------------------------------------------------------- 清理与编辑

const cleanFormats = () => rmSync(FORMATS, { recursive: true, force: true });

function cleanProject(projectDir) {
  rmSync(join(projectDir, "tmp"), { recursive: true, force: true });
  rmSync(join(projectDir, "main.pdf"), { force: true });
  rmSync(join(projectDir, "main.pdf.tmp"), { force: true });
}

// 注释级编辑：不改排版 ⇒ 页哈希应逐页相同（A 闸门命中的构造）。加在文件末尾对任何文件都安全。
const COMMENT_EDIT = "\n% bench edit (comment-only: 页哈希应逐页相同 -> A 闸门命中)\n";

function makeCommentEdit(original) {
  return original + COMMENT_EDIT;
}

/**
 * 真实改动：在**第一个 `\section{…}` 之后**插一句话（正文开头），让后续内容整体下移，
 * 交叉引用/目录页码可能变化 ⇒ 覆盖真实编辑最容易触发重跑的情形（含转换趟）。
 * 找不到 `\section` 时退回 `\end{document}` 前 / 文件末尾。
 */
function makeRealEdit(original) {
  const sentence = "\nBenchmark edit inserted sentence.\n";
  const m = original.match(/\\section\{[^}]*\}/);
  if (m) {
    const at = original.indexOf(m[0]) + m[0].length;
    return original.slice(0, at) + "\n" + sentence + original.slice(at);
  }
  const idx = original.lastIndexOf("\\end{document}");
  if (idx >= 0) return original.slice(0, idx) + sentence + original.slice(idx);
  return original + sentence;
}

// ---------------------------------------------------------------- 单次编译记录

function compileRecord(label, index, tier, args, logPrefix) {
  const before = dirStats(FORMATS);
  const r = runCli(args, { logPrefix });
  const after = dirStats(FORMATS);
  const phase = r.phase;
  const passesLog = r.passes_log;
  return {
    label,
    index,
    requested: args.includes("--quick") ? "quick" : "full",
    elapsed_ms: r.compile ? r.compile.elapsed_ms : null,
    wall_ms: r.wall_ms,
    process_overhead_ms: r.compile ? r1(r.wall_ms - r.compile.elapsed_ms) : null,
    status: r.compile ? r.compile.status : null,
    exit_code: r.exit_code,
    timed_out: r.timed_out,
    kind: r.compile ? r.compile.kind : null,
    upgraded_from_quick: r.compile ? r.compile.upgraded_from_quick : null,
    pdf_path: r.compile ? r.compile.pdf_path : null,
    engine: r.compile ? r.compile.engine : null,
    errors: r.compile ? r.compile.errors.length : null,
    failure: r.compile ? r.compile.failure : null,
    phase,
    passes_log: passesLog,
    // 口径验证用：edit 应 `reused_pdf=true`（A 命中）；edit2 应 `reused_pdf=false`。
    a_hit: phase ? phase.reused_pdf : null,
    passes: passesLog ? passesLog.passes : phase ? phase.passes : null,
    format_generated: r.format_generated,
    format_path: r.format_path,
    formats_before: before,
    formats_after: after,
    log_json: r.log_json,
    log_err: r.log_err,
  };
}

// ---------------------------------------------------------------- 单档测量

function measureTier(tier, doCrossProject) {
  const editPath = join(tier.dir, tier.editTarget);
  if (!existsSync(editPath)) throw new Error(`缺少 editTarget：${tier.editTarget}（${tier.name}）`);
  const original = readFileSync(editPath, "utf8");
  const safeName = tier.name.replace(/[^\w.-]+/g, "_");
  const tierLogs = join(LOGS, safeName);
  mkdirSync(tierLogs, { recursive: true });

  const out = {
    tier: tier.name,
    dir: rel(tier.dir),
    edit_target: tier.editTarget,
    class: tier.class,
    status: "ok",
    error: null,
    cross_project: null,
    samples: [],
  };

  try {
    // 跨项目 format 命中：本档第一次编译，format 来自**上一档**（若 formats 为空说明是首档，跳过）。
    if (doCrossProject && dirStats(FORMATS).files > 0) {
      cleanProject(tier.dir);
      out.cross_project = compileRecord(
        "cross-project",
        0,
        tier,
        ["--project", tier.dir, "compile"],
        join(tierLogs, "cross-project")
      );
    }

    for (let i = 1; i <= SAMPLES; i++) {
      const sample = { index: i };
      // cold-format：清 formats + 项目产物 ⇒ 真首编（含 format 生成）
      cleanFormats();
      cleanProject(tier.dir);
      sample["cold-format"] = compileRecord("cold-format", i, tier, ["--project", tier.dir, "compile"], join(tierLogs, `s${i}-cold-format`));
      // cold-project：保留 format，只清项目产物 ⇒ 热 format 的首编
      cleanProject(tier.dir);
      sample["cold-project"] = compileRecord("cold-project", i, tier, ["--project", tier.dir, "compile"], join(tierLogs, `s${i}-cold-project`));
      sample.noop = compileRecord("noop", i, tier, ["--project", tier.dir, "compile"], join(tierLogs, `s${i}-noop`));
      sample.noop2 = compileRecord("noop2", i, tier, ["--project", tier.dir, "compile"], join(tierLogs, `s${i}-noop2`));
      // edit：注释级编辑（A 闸门应命中）
      writeFileSync(editPath, makeCommentEdit(original), "utf8");
      sample.edit = compileRecord("edit", i, tier, ["--project", tier.dir, "compile", "--quick"], join(tierLogs, `s${i}-edit`));
      writeFileSync(editPath, original, "utf8");
      // edit2：真实改动（A 不命中，含重跑收敛）
      writeFileSync(editPath, makeRealEdit(original), "utf8");
      sample.edit2 = compileRecord("edit2", i, tier, ["--project", tier.dir, "compile", "--quick"], join(tierLogs, `s${i}-edit2`));
      writeFileSync(editPath, original, "utf8");
      out.samples.push(sample);
    }
  } catch (e) {
    out.status = "error";
    out.error = String(e && e.stack ? e.stack : e);
  } finally {
    // 无论成败都还原被编辑的源文件（不把测量痕迹留在夹具里）
    try {
      writeFileSync(editPath, original, "utf8");
    } catch {
      /* ignore */
    }
  }

  const pick = (cond) => out.samples.map((s) => s[cond]).filter(Boolean);
  out.stats = {};
  for (const cond of CONDITION_ORDER) {
    const recs = pick(cond);
    if (recs.length) out.stats[cond] = summarizeCondition(recs);
  }
  // 口径自证：edit 应全部 A 命中；edit2 应全部 A 不命中。不符时登记 protocol_warning（不伪造）。
  out.protocol_checks = {
    edit_a_hit_all: pick("edit").length > 0 && pick("edit").every((r) => r.a_hit === true),
    edit2_a_miss_all: pick("edit2").length > 0 && pick("edit2").every((r) => r.a_hit === false),
    edit_kinds: pick("edit").map((r) => r.kind),
    edit2_kinds: pick("edit2").map((r) => r.kind),
    edit2_passes: pick("edit2").map((r) => r.passes),
    noop_kinds: pick("noop").map((r) => r.kind),
  };
  const firstCold = pick("cold-format")[0] || null;
  out.pages = firstCold && firstCold.phase ? firstCold.phase.pages : null;
  // 档级失败：cold-format 没成功（编译失败/超时）即视为该档不可测（如 bundle 缺口）。
  const coldFails = pick("cold-format").filter((r) => r.exit_code !== 0 || r.status !== "success");
  if (out.status === "ok" && coldFails.length) {
    out.status = "failed";
    out.error = `cold-format 失败：${coldFails.map((r) => `exit=${r.exit_code} status=${r.status} failure=${r.failure}`).join("; ")}`;
  }
  return out;
}

export { cleanFormats, measureTier };
