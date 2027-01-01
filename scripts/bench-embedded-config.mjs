// 内嵌 Tectonic 基准（bench-embedded.mjs）的顶层配置（逐字外移）。
//
// 职责：路径常量、命令行参数解析（arg/flag）与派生常量、静态档位/预算/口径数据、运行环境。
// 供 bench-embedded.mjs 与各外移段共享；本模块无主流程副作用。

import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, "..");
const CLI = join(ROOT, "src-tauri", "target", "release", "latteset-cli.exe");
const BENCH_ROOT = join(ROOT, "test_file", "projects", "bench");
const MANIFEST = join(BENCH_ROOT, "bench-manifest.json");
const PHASE3 = join(ROOT, "test_file", "phase3");
const TMPDIR = join(ROOT, "src-tauri", "target", ".tmp");

// ---------------------------------------------------------------- 参数

function arg(name, dflt) {
  const hit = process.argv.find((a) => a.startsWith(`--${name}=`));
  return hit ? hit.slice(name.length + 3) : dflt;
}
const flag = (name) => process.argv.includes(`--${name}`);

const SAMPLES = Number(arg("samples", "3"));
const DEBOUNCE_MS = Number(arg("debounce", "500"));
const PREVIEW_MS = Number(arg("preview", "100"));
const OUT_JSON = resolve(ROOT, arg("out", "test_file/phase3/baseline.json"));
const OUT_MD = resolve(ROOT, arg("md", "test_file/phase3/BASELINE.md"));
const COMPARE = arg("compare", "");
const ALLOW_OVER_BUDGET = flag("allow-over-budget");
const ALLOW_DRIFT = flag("allow-drift");
const ONLY = arg("tiers", "")
  .split(",")
  .map((s) => s.trim())
  .filter(Boolean);
const SKIP = arg("skip", "")
  .split(",")
  .map((s) => s.trim())
  .filter(Boolean);
const SKIP_REASON = arg("skip-reason", "未指定原因");
const BUNDLE = arg("bundle", "test_file/tectonic-bundle");
const BUNDLE_ABS = resolve(ROOT, BUNDLE);
const CACHE = resolve(ROOT, arg("cache", "test_file/phase3/tcache"));
const FORMATS = join(CACHE, "formats");
const CONFIG = resolve(ROOT, arg("config", "test_file/phase3/config"));
const LOGS = resolve(ROOT, arg("logs", "test_file/phase3/logs-embedded"));

// 档位顺序（由小到大；跨项目 format 命中依赖这个顺序：后一档用前一档留下的 format）
const TIER_ORDER = ["tiny", "small-article", "multifile", "graphics", "large", "thesis"];

// 预算：design.md §2.6（按 manifest 的文档规模意图分类）
const BUDGET = {
  small: { excellent: 1000, pass: 2000 },
  large: { excellent: 3000, pass: 5000 },
};

// 每个口径的说明（写进 JSON meta，也写进 Markdown §1.3）
const PROTOCOL = {
  "cold-format": "清空 <cache>/formats + 项目 tmp/ 与主 PDF → Full（真首编：含 format 生成）",
  "cold-project": "保留 formats、只清项目 tmp/ 与主 PDF → Full（format 命中的首编）",
  noop: "紧接 cold-project 再 Full（无改动；同一项目第二次 Full）",
  noop2: "再 Full 一次（稳态）",
  edit: "注释级编辑（不改排版）→ --quick；A 闸门命中（页哈希逐页相同 ⇒ 跳过转换）",
  edit2: "真实改动（正文插一句话，改变 PDF）→ --quick；A 不命中，含重跑收敛",
  "cross-project": "本档第一次编译时 format 由上一档留下（跨项目命中）",
};
const CONDITION_ORDER = ["cold-format", "cold-project", "noop", "noop2", "edit", "edit2"];

// ---------------------------------------------------------------- 环境

const ENV = {
  ...process.env,
  TMP: TMPDIR,
  TEMP: TMPDIR,
  LATTESET_TECTONIC_BUNDLE: BUNDLE,
  LATTESET_TECTONIC_CACHE: CACHE,
  LATTESET_CONFIG_DIR: CONFIG,
  RUST_LOG: "info",
  NO_COLOR: "1",
  CLICOLOR: "0",
};

export { HERE, ROOT, CLI, BENCH_ROOT, MANIFEST, PHASE3, TMPDIR, SAMPLES, DEBOUNCE_MS, PREVIEW_MS, OUT_JSON, OUT_MD, COMPARE, ALLOW_OVER_BUDGET, ALLOW_DRIFT, ONLY, SKIP, SKIP_REASON, BUNDLE, BUNDLE_ABS, CACHE, FORMATS, CONFIG, LOGS, TIER_ORDER, BUDGET, PROTOCOL, CONDITION_ORDER, ENV };
