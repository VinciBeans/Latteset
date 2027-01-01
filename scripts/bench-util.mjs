// bench-util.mjs — bench-embedded.mjs 的纯函数工具层（模块拆分：逐字外移）。
//
// 下列函数不引用任何顶层常量（ROOT/CLI/BUDGET 等），可独立成模块：
//   · 计时/取整/统计：hrtimeMs / r1 / median / stats
//   · 目录与 .tex 枚举：dirStats / listTex（依赖 node:fs / node:path）
//   · CLI stderr 解析：parsePhase / parsePasses / parseFormatPath
// 主脚本 bench-embedded.mjs 经 import 复用；rel / runCli 依赖顶层常量仍留主脚本。

import { existsSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";

const hrtimeMs = () => Number(process.hrtime.bigint()) / 1e6;
const r1 = (x) => (x == null ? null : Math.round(x * 10) / 10);
const median = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  const n = s.length;
  if (!n) return null;
  return n % 2 ? s[(n - 1) / 2] : (s[n / 2 - 1] + s[n / 2]) / 2;
};

function stats(xs) {
  const ok = xs.filter((x) => typeof x === "number" && Number.isFinite(x));
  if (!ok.length) return { n: 0, min: null, median: null, max: null };
  return { n: ok.length, min: r1(Math.min(...ok)), median: r1(median(ok)), max: r1(Math.max(...ok)) };
}

function dirStats(p) {
  if (!existsSync(p)) return { exists: false, files: 0, bytes: 0 };
  let files = 0;
  let bytes = 0;
  for (const name of readdirSync(p)) {
    const q = join(p, name);
    try {
      const st = statSync(q);
      if (st.isFile()) {
        files += 1;
        bytes += st.size;
      }
    } catch {
      /* 忽略瞬时文件（编译时可能正在写） */
    }
  }
  return { exists: true, files, bytes };
}

function listTex(dir, base = dir, out = []) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    const st = statSync(p);
    if (st.isDirectory()) {
      if (name !== "tmp") listTex(p, base, out);
    } else if (name.endsWith(".tex")) {
      out.push(p);
    }
  }
  return out;
}

/** 解析 tracing 的一行：`format_ms=997 typeset_ms=76 ...`（ANSI 已由 NO_COLOR/CLICOLOR 避开）。 */
function parsePhase(stderr) {
  let hit = null;
  for (const line of stderr.split(/\r?\n/)) {
    if (line.includes("库形态分阶段耗时")) hit = line;
  }
  if (!hit) return null;
  const get = (k) => {
    const m = hit.match(new RegExp(`(?:^|[\\s(])${k}=([^\\s]+)`));
    return m ? m[1] : null;
  };
  const num = (k) => {
    const v = get(k);
    if (v == null) return null;
    const n = Number(v);
    return Number.isFinite(n) ? n : null;
  };
  const flagOf = (k) => get(k) === "true";
  return {
    format_ms: num("format_ms"),
    typeset_ms: num("typeset_ms"),
    convert_ms: num("convert_ms"),
    engine_total_ms: num("engine_total_ms"),
    // T14 新增打点：prep（bundle 打开 + 主文件读）/ post（PDF 原子替换 + 页哈希缓存写）/
    // preview（编译中流式出图累计耗时，计入 typeset 窗口内）。
    prep_ms: num("prep_ms"),
    post_ms: num("post_ms"),
    preview_ms: num("preview_ms"),
    preview_paints: num("preview_paints"),
    format_cached: flagOf("format_cached"),
    passes: num("passes"),
    pages: num("pages"),
    reused_pdf: flagOf("reused_pdf"),
    req_ram: num("req_ram"),
    req_mem: num("req_mem"),
    req_disk: num("req_disk"),
    req_bundle: num("req_bundle"),
    req_miss: num("req_miss"),
    bundle_read_ms: num("bundle_read_ms"),
    bundle_read_n: num("bundle_read_n"),
    format_read_ms: num("format_read_ms"),
  };
}

/** `库形态排版趟数 passes=2 stable=true converged=true requested=Full` */
function parsePasses(stderr) {
  for (const line of stderr.split(/\r?\n/)) {
    if (!line.includes("库形态排版趟数")) continue;
    const get = (k) => {
      const m = line.match(new RegExp(`(?:^|[\\s(])${k}=([^\\s]+)`));
      return m ? m[1] : null;
    };
    return {
      passes: Number(get("passes")),
      stable: get("stable") === "true",
      converged: get("converged") === "true",
      requested: get("requested"),
    };
  }
  return null;
}

/** `format 已生成并落产品缓存（…） … path=<file>`（只有冷缓存那一趟才有）。 */
function parseFormatPath(stderr) {
  for (const line of stderr.split(/\r?\n/)) {
    if (!line.includes("format 已生成并落产品缓存")) continue;
    const m = line.match(/path=([^\s]+)/);
    if (m) return m[1];
  }
  return null;
}

export { hrtimeMs, r1, median, stats, dirStats, listTex, parsePhase, parsePasses, parseFormatPath };
