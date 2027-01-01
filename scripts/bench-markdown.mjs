// 内嵌 Tectonic 基准的 Markdown 报告渲染（自 bench-embedded.mjs 逐字外移）。
//
// 职责：把基准报告对象渲染成 BASELINE.md 文本（renderMarkdown）。
// OLD_BASELINE 为上一轮基线，仅供本文件内的复现对比段落使用。

import { r1, median, stats } from "./bench-util.mjs";

// 旧基线（latexmk/xelatex 时代，design.md §2.8；仅供对比解释，不是当前实现的承诺）
const OLD_BASELINE = {
  tiny: { cold: 2307, noop: 500, edit: 1625 },
  "small-article": { cold: 6476, noop: 502, edit: 2593 },
  multifile: { cold: 6465, noop: 495, edit: 2463 },
  graphics: { cold: 2631, noop: 499, edit: 1826 },
  large: { cold: 13532, noop: 486, edit: 4104 },
  thesis: { cold: 9412, noop: 507, edit: 3143 },
};

function renderMarkdown(report) {
  const L = [];
  const t = (x) => (x == null ? "–" : String(x));
  const m = (s) => (s && s.median != null ? `${t(s.min)} / **${t(s.median)}** / ${t(s.max)}` : "–");
  const tiers = report.tier_order.map((name) => report.tiers[name]).filter((x) => x && x.status === "ok");
  const all = report.tier_order.map((name) => report.tiers[name]).filter(Boolean);
  const failed = all.filter((x) => x.status !== "ok");
  const coldFormatMed = tiers.map((x) => x.stats["cold-format"]?.phase?.format_ms?.median).filter((x) => x != null);

  L.push("# 内嵌 Tectonic（release CLI）六档性能基线");
  L.push("");
  L.push("> 由 `scripts/bench-embedded.mjs` 一条命令生成（JSON + 本 Markdown）。这是**内嵌唯一形态**的");
  L.push("> cold/noop/edit 基线，供 [docs/design.md](../../docs/design.md) §2.8 替换「内嵌形态 `[未测]`」、");
  L.push("> 并给阶段③优化（T17/T18）提供可回归的数字。夹具不入库、脚本入库。");
  L.push("");
  L.push(`- 生成时间：${report.generatedAt}`);
  L.push(`- 产品构建：HEAD \`${report.meta.cli.git_head}\`，release CLI sha256 \`${report.meta.cli.sha256.slice(0, 16)}…\`（${report.meta.cli.bytes} B，mtime ${report.meta.cli.mtime}）`);
  L.push(`- 产品代码 dirty：${report.meta.cli.product_code_dirty.length ? "`" + report.meta.cli.product_code_dirty.join("`、`") + "`（**含 T14 打点改动**）" : "无"}`);
  L.push(`- bundle：\`${report.meta.bundle.path}\`（${report.meta.bundle.exists ? `${report.meta.bundle.files} 文件 / ${report.meta.bundle.bytes} B${report.meta.bundle.digest ? `，digest \`${report.meta.bundle.digest.slice(0, 16)}…\`` : ""}` : "**缺失**"}）；缓存 \`${report.meta.env.LATTESET_TECTONIC_CACHE}\``);
  L.push(`- 采样：每档每口径 **${report.meta.samples_per_tier} 次**，报 min / **median** / max，原始值在 JSON`);
  L.push(`- 机器：${report.meta.machine ? `${report.meta.machine.cpu}（${report.meta.machine.logical} 逻辑核）/ ${report.meta.machine.ram_gb} GB / ${report.meta.machine.os}` : "未知"}`);
  L.push("");

  // ---- 0 摘要
  L.push("## 0. 结论摘要");
  L.push("");
  L.push(`- **冷编译的固定成本 = format 生成**：${tiers.length} 档 \`format_ms\` 中位 ${coldFormatMed.length ? `${Math.min(...coldFormatMed)}–${Math.max(...coldFormatMed)} ms` : "–"}（与文档规模几乎无关）；命中后每次读回 \`.fmt\` 只需 ${(() => { const xs = tiers.map((x) => x.stats.noop?.phase?.format_read_ms?.median).filter((x) => x != null); return xs.length ? `${Math.min(...xs)}–${Math.max(...xs)} ms` : "–"; })()}。`);
  L.push(`- **进程地板**：\`help\` ${report.process_floor ? m(report.process_floor.help.wall_ms) : "–"} ms；每次编译的进程开销（墙钟 − elapsed）中位 ${(() => { const xs = tiers.map((x) => x.stats["cold-format"]?.process_overhead_ms?.median).filter((x) => x != null); return xs.length ? `${Math.min(...xs)}–${Math.max(...xs)} ms` : "–"; })()}。`);
  L.push(`- **真实编辑（edit2, Quick）**：${tiers.map((x) => `\`${x.tier}\` ${t(x.stats.edit2?.elapsed_ms?.median)}ms`).join(" / ")}；**注释编辑（edit, A 命中）**：${tiers.map((x) => `\`${x.tier}\` ${t(x.stats.edit?.elapsed_ms?.median)}ms`).join(" / ")}。`);
  L.push(`- **编辑→出图预算（debounce ${report.meta.params.debounce_ms} + edit2 + preview ${report.meta.params.preview_render_ms}）**：${report.budget.map((b) => `\`${b.tier}\` ${t(b.e2e_edit2_ms)}ms ${b.e2e_edit2_verdict}`).join("；")}。`);
  if (report.budget.some((b) => b.fail)) {
    L.push(`- ⚠ **超预算档**：${report.budget.filter((b) => b.fail).map((b) => `\`${b.tier}\`（cold ${b.cold_verdict} / e2e ${b.e2e_edit2_verdict}）`).join("、")}——这是阶段③优化（T17/T18）的输入，不是测量失败。`);
  }
  if (report.reproducibility) {
    L.push(`- **两轮复现**：同档同口径中位差最大 **${report.reproducibility.max_abs_delta_pct}%**（阈值 10%）⇒ ${report.reproducibility.within_10pct ? "**可复现**" : "**超出阈值，需复测**"}。`);
  }
  if (report.protocol_checks_warnings.length) {
    L.push(`- 口径自证告警：${report.protocol_checks_warnings.join("；")}`);
  }
  L.push("");

  // ---- 1 口径
  L.push("## 1. 测量口径与环境");
  L.push("");
  L.push("### 1.1 六档夹具");
  L.push("");
  L.push("| 档 | 夹具 | 文件（.tex） | .tex 字节 | 实测页数 | 规模意图（预算类） |");
  L.push("|---|---|---:|---:|---:|---|");
  for (const f of report.fixtures) {
    L.push(`| \`${f.tier}\` | \`${f.dir}\` | ${f.tex_files} | ${f.tex_bytes} | ${t(f.pages)} | ${f.class} |`);
  }
  L.push("");
  L.push("### 1.2 环境");
  L.push("");
  L.push("| 项 | 值 |");
  L.push("|---|---|");
  for (const [k, v] of Object.entries(report.meta.env)) L.push(`| \`${k}\` | \`${v}\` |`);
  L.push(`| 计时 | CLI JSON \`elapsed_ms\`（产品口径）；墙钟 = Node spawnSync 前后 hrtime（spawn→退出） |`);
  L.push(`| 分阶段 | stderr \`库形态分阶段耗时\`：format / typeset / convert / engine_total / **prep**（bundle 打开+主文件读）/ **post**（PDF 原子替换+页哈希缓存写）/ **preview**（编译中流式出图） |`);
  L.push("");
  L.push("### 1.3 每个采样内部的口径");
  L.push("");
  L.push("| 口径 | 做法 |");
  L.push("|---|---|");
  for (const [k, v] of Object.entries(report.meta.protocol)) L.push(`| \`${k}\` | ${v} |`);
  L.push(`| \`进程地板\` | \`help\` / \`settings\` / \`open\` 各 ${report.meta.samples_per_tier} 次（spawn→退出→JSON 可见的墙钟） |`);
  L.push("");
  if (report.meta.skipped_tiers.length) {
    L.push(`> **本报告未含档**：${report.meta.skipped_tiers.map((s) => `\`${s.tier}\`（${s.reason}）`).join("、")}。`);
    L.push("");
  }

  // ---- 2 主表
  L.push("## 2. 六档 × 口径：CLI `elapsed_ms`（min / **median** / max，n=" + report.meta.samples_per_tier + "）");
  L.push("");
  L.push("| 档 | 页数 | cold-format（含 format） | cold-project（format 命中） | noop | noop2 | edit（A 命中） | edit2（真实改动） |");
  L.push("|---|---:|---:|---:|---:|---:|---:|---:|");
  for (const x of tiers) {
    const s = x.stats;
    L.push(`| \`${x.tier}\` | ${t(x.pages)} | ${m(s["cold-format"]?.elapsed_ms)} | ${m(s["cold-project"]?.elapsed_ms)} | ${m(s.noop?.elapsed_ms)} | ${m(s.noop2?.elapsed_ms)} | ${m(s.edit?.elapsed_ms)} | ${m(s.edit2?.elapsed_ms)} |`);
  }
  L.push("");
  L.push("## 3. 墙钟与进程开销");
  L.push("");
  L.push("| 档 | cold-format wall | noop wall | edit2 wall | 进程开销（wall − elapsed，cold 中位） |");
  L.push("|---|---:|---:|---:|---:|");
  for (const x of tiers) {
    const s = x.stats;
    L.push(`| \`${x.tier}\` | ${m(s["cold-format"]?.wall_ms)} | ${m(s.noop?.wall_ms)} | ${m(s.edit2?.wall_ms)} | ${t(s["cold-format"]?.process_overhead_ms?.median)} ms |`);
  }
  L.push("");

  // ---- 4 分阶段
  L.push("## 4. 分阶段分解（median ms；T14 打点含 prep / post / preview）");
  L.push("");
  L.push("| 档 | 口径 | format | typeset | convert | engine_total | prep | post | preview | 其他\\* | format 命中 | 趟数 | 页数 |");
  L.push("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|");
  for (const x of tiers) {
    for (const cond of ["cold-format", "cold-project", "noop", "edit", "edit2"]) {
      const st = x.stats[cond];
      if (!st) continue;
      const p = st.phase;
      const other = p.engine_total_ms.median == null ? null : r1(st.elapsed_ms.median - p.engine_total_ms.median);
      L.push(
        `| \`${x.tier}\` | ${cond} | ${t(p.format_ms.median)} | ${t(p.typeset_ms.median)} | ${t(p.convert_ms.median)} | ${t(p.engine_total_ms.median)} | ${t(p.prep_ms.median)} | ${t(p.post_ms.median)} | ${t(p.preview_ms.median)} | ${t(other)} | ${p.format_cached[0]} | ${p.passes.join("/")} | ${t(p.pages[0])} |`
      );
    }
  }
  L.push("");
  L.push("\\* 其他 = `elapsed_ms − engine_total_ms`（调用层 + 收尾里未计入 engine 的部分）。");
  L.push("");
  L.push("- `preview` = 编译中流式出图的累计耗时（**已包含在 typeset 窗口内**），不是前端 pdf.js 重载；它是 T17 预览闸门的输入。");
  L.push("- `prep` = bundle 打开 + 主文件读；`post` = PDF 原子替换 + 页哈希缓存写。两者都应远小于 typeset；若某档变大，先查 bundle/磁盘。");
  L.push("");

  // ---- 5 format 命中
  L.push("## 5. format 命中与跨项目");
  L.push("");
  L.push("| 档 | 未命中：生成 format（median） | 命中：读回 `.fmt`（noop） | 命中一次省下 |");
  L.push("|---|---:|---:|---:|");
  for (const x of tiers) {
    const gen = x.stats["cold-format"]?.phase?.format_ms?.median ?? null;
    const hit = x.stats.noop?.phase?.format_read_ms?.median ?? null;
    L.push(`| \`${x.tier}\` | ${t(gen)} | ${t(hit)} | ${gen != null && hit != null ? r1(gen - hit) : "–"} |`);
  }
  L.push("");
  L.push("### 5.1 跨项目 format 命中（本档第一次编译，format 来自上一档）");
  L.push("");
  L.push("| 档 | elapsed_ms | format_ms | typeset_ms | 命中 | 对照本档 cold-format |");
  L.push("|---|---:|---:|---:|---|---:|");
  for (const x of tiers) {
    const c = x.cross_project;
    const gen = x.stats["cold-format"]?.phase?.format_ms?.median ?? null;
    if (!c) {
      L.push(`| \`${x.tier}\` | – | – | – | 首档（无前序 format） | ${t(gen)} |`);
      continue;
    }
    L.push(`| \`${x.tier}\` | ${t(c.elapsed_ms)} | ${t(c.phase?.format_ms)} | ${t(c.phase?.typeset_ms)} | ${c.phase?.format_cached} | ${t(gen)} |`);
  }
  L.push("");
  const crossHit = tiers.filter((x) => x.cross_project?.phase?.format_cached === true).length;
  const crossTotal = tiers.filter((x) => x.cross_project).length;
  L.push(`跨项目命中 **${crossHit}/${crossTotal}**（首档之外全部命中）。format 缓存键 = bundle digest：换 bundle 会重新生成。`);
  L.push("");

  // ---- 6 edit 口径自证
  L.push("## 6. 编辑口径自证（A 闸门 / Quick 实报 kind）");
  L.push("");
  L.push("| 档 | edit A 命中（应全部 `reused_pdf=true`） | edit 实报 kind | edit2 A 不命中（应全部 `reused_pdf=false`） | edit2 实报 kind | edit2 趟数 |");
  L.push("|---|---|---|---|---|---|");
  for (const x of tiers) {
    const pc = x.protocol_checks;
    const fmtA = (flagOk, hits) => `${flagOk ? "✅" : "❌"}（a_hit=${hits.join("/")}）`;
    L.push(`| \`${x.tier}\` | ${fmtA(pc.edit_a_hit_all, x.stats.edit?.a_hit)} | ${pc.edit_kinds.join("/")} | ${fmtA(pc.edit2_a_miss_all, x.stats.edit2?.a_hit)} | ${pc.edit2_kinds.join("/")} | ${pc.edit2_passes.join("/")} |`);
  }
  L.push("");
  L.push("> `edit` = 注释级编辑：页哈希逐页相同 ⇒ A 闸门跳过 XDV→PDF 转换（`reused_pdf=true`），");
  L.push("> 这就是「内容没变的编辑」的快速路径。`edit2` = 真实改正文：A 不命中、转换必跑；");
  L.push("> 多文件/目录档通常需要 2 趟（第一趟后页码/引用还在变）。");
  L.push("");
  if (report.outliers && report.outliers.length) {
    L.push("### 6.1 离群值（**保留并标注**，不剔除）");
    L.push("");
    L.push("| 档 | 口径 | 样本 | 实测 | 中位 | 偏差 |");
    L.push("|---|---|---:|---:|---:|---:|");
    for (const o of report.outliers) {
      L.push(`| \`${o.tier}\` | ${o.condition} | #${o.index} | ${t(o.elapsed_ms)} | ${t(o.median_ms)} | ${t(o.deviation_pct)}% |`);
    }
    L.push("");
  } else {
    L.push("**离群值**：本次无（同口径样本与中位偏差均 ≤20%）。");
    L.push("");
  }
  if (report.meta.machine_load.length) {
    const loads = report.meta.machine_load.map((x) => x.cpu_load_pct).filter((x) => typeof x === "number");
    const mems = report.meta.machine_load.map((x) => x.free_mb).filter((x) => typeof x === "number");
    const st = stats(loads);
    const sm = stats(mems);
    L.push("### 6.2 机器负载（每档前后采样）");
    L.push("");
    L.push(`- CPU 负载 %：min ${t(st.min)} / median ${t(st.median)} / max ${t(st.max)}（${loads.length} 个采样点）`);
    L.push(`- 空闲内存 MB：min ${t(sm.min)} / median ${t(sm.median)} / max ${t(sm.max)}`);
    L.push("");
  }

  // ---- 7 预算
  L.push("## 7. 预算判定（design.md §2.6：小文档 1s 优秀/2s 及格；大文档 3s 优秀/5s 及格）");
  L.push("");
  L.push("| 档 | 规模类 | cold-format 中位 | cold 判定 | edit2 中位 | 编辑→出图 e2e | e2e 判定 |");
  L.push("|---|---|---:|---|---:|---:|---|");
  for (const b of report.budget) {
    L.push(`| \`${b.tier}\` | ${b.class} | ${t(b.cold_ms)} | ${b.cold_verdict} | ${t(b.edit2_ms)} | ${t(b.e2e_edit2_ms)} | ${b.e2e_edit2_verdict} |`);
  }
  L.push("");
  L.push(`说明：cold 判定用 \`cold-format\`（真首编）；编辑→出图 = debounce(${report.meta.params.debounce_ms}) + edit2 中位 + preview 估算(${report.meta.params.preview_render_ms})。`);
  L.push("阈值来自 [docs/design.md](../../docs/design.md) §2.6 的产品约束；**大文档 cold 超 5 s 属「预算口径待复核」**（T19 决策点），不是回归。");
  L.push("");

  // ---- 8 复现
  L.push("## 8. 两轮独立运行复现性（同档同口径 `elapsed_ms` 中位差，阈值 10%）");
  L.push("");
  if (!report.reproducibility) {
    L.push("_本次未指定 `--compare=<上一轮 JSON>`，未做复现比较。_");
  } else if (report.reproducibility.rows) {
    L.push(`对照：\`${report.reproducibility.path}\`（上一轮生成于 ${report.reproducibility.prev_generated_at}）。`);
    L.push("");
    L.push("| 档 | 口径 | 上一轮 | 本轮 | Δ% | ≤10% |");
    L.push("|---|---|---:|---:|---:|---|");
    for (const row of report.reproducibility.rows) {
      L.push(`| \`${row.tier}\` | ${row.condition} | ${t(row.run1_ms)} | ${t(row.run2_ms)} | ${t(row.delta_pct)} | ${row.within_10pct ? "✅" : "❌"} |`);
    }
    L.push("");
    L.push(`**最大绝对差 ${report.reproducibility.max_abs_delta_pct}%** ⇒ ${report.reproducibility.within_10pct ? "两轮可复现 ✅" : "超阈值 ❌（需排查机器负载/后台进程后复测）"}。`);
  } else {
    L.push(`_比较未执行：${report.reproducibility.note || "上一轮数据不可用"}。_`);
  }
  L.push("");

  // ---- 9 与旧基线
  L.push("## 9. 与旧基线对比（仅供解释，不是当前实现的承诺）");
  L.push("");
  L.push("旧数字 = latexmk/xelatex 时代（[docs/design.md](../../docs/design.md) §2.8），命令与驱动都已删除。");
  L.push("");
  L.push("| 档 | cold 旧 → 新 | noop 旧 → 新 | edit 旧 → 新（本次 edit2） |");
  L.push("|---|---|---|---|");
  for (const x of tiers) {
    const cold = x.stats["cold-format"]?.elapsed_ms?.median;
    const noop = x.stats.noop?.elapsed_ms?.median;
    const edit2 = x.stats.edit2?.elapsed_ms?.median;
    const o = OLD_BASELINE[x.tier];
    const f = (now, old) => (now == null || old == null ? "–" : `${old} → **${now}**（×${(now / old).toFixed(2)}）`);
    L.push(`| \`${x.tier}\` | ${f(cold, o?.cold)} | ${f(noop, o?.noop)} | ${f(edit2, o?.edit)} |`);
  }
  L.push("");
  L.push("> `noop` 变慢不是回归：旧 `noop` = latexmk 判定 up-to-date、**什么都不做**；现行 Full 的 `noop` 语义是**完整刷一遍**（排版 + 转换）。");
  L.push("");

  // ---- 10 未覆盖
  L.push("## 10. 未覆盖项");
  L.push("");
  L.push("| 项 | 状态 | 原因 / 下一步 |");
  L.push("|---|---|---|");
  for (const u of report.uncovered) L.push(`| ${u.item} | ${u.status} | ${u.reason} |`);
  L.push("");

  // ---- 11 复现
  L.push("## 11. 复现");
  L.push("");
  L.push("```powershell");
  L.push("# 前置：release CLI（唯一入口，需要 vcpkg 前置）");
  L.push("$env:TMP = $env:TEMP = 'E:\\Works\\tex-presso\\src-tauri\\target\\.tmp'");
  L.push("npm run lib:cli");
  L.push("node scripts/gen-bench-projects.mjs      # 六档夹具（不入库）");
  L.push("");
  L.push("# 一条命令：六档 × 3 次 → JSON + Markdown（约 2–3 分钟）");
  L.push(`node scripts/bench-embedded.mjs --out=${report.meta.outputs.json} --md=${report.meta.outputs.md}`);
  L.push("");
  L.push("# 第二遍并做复现比较（同档同口径中位差 <10% 才通过）");
  L.push(`node scripts/bench-embedded.mjs --out=${report.meta.outputs.json.replace(/\.json$/, "-run2.json")} --md=${report.meta.outputs.md.replace(/\.md$/, "-run2.md")} --compare=${report.meta.outputs.json}`);
  L.push("```");
  L.push("");
  L.push("退出码：`0` 全部门禁通过；`1` 有档超出预算 / 复现差 >10% / 有档编译失败；`2` 前置缺失（manifest 或 release CLI）。");
  L.push("");
  L.push(`原始数据：\`${report.meta.outputs.json}\`；逐次日志：\`${report.meta.outputs.logs}/\`。`);
  L.push("");

  return L.join("\n") + "\n";
}

export { renderMarkdown };
