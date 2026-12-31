// bundle 基准脚本的运行配置（路径常量 + 命令行参数；模块拆分：自 gen-bench-bundle.mjs 逐字外移）。
//
// 各阶段（gen/install/validate/main）共用这套路径与运行参数。
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, "..");
const CLI = join(ROOT, "src-tauri", "target", "release", "latteset-cli.exe");
const TMPDIR = join(ROOT, "src-tauri", "target", ".tmp");
const STAGE = join(ROOT, "test_file", ".bundle-gen");
const CACHE = join(STAGE, "cache");
const CONFIG = join(STAGE, "config");
const PROJECTS = join(STAGE, "proj");
const LOGS = join(STAGE, "logs");
const STAGED_BUNDLE = join(STAGE, "bundle");
const TARGET = join(ROOT, "test_file", "tectonic-bundle");
const VALIDATE_CACHE = join(STAGE, "validate-cache");
const VALIDATE_CONFIG = join(STAGE, "validate-config");
const VALIDATE_PROJ = join(STAGE, "validate-proj");
const VALIDATE_LOGS = join(STAGE, "validate-logs");
const SUMMARY = join(STAGE, "summary.json");

// 上游 default bundle 的 URL 由 tectonic_bundles::get_fallback_bundle_url(FORMAT_SERIAL=33)
// 生成（``{prefix}/default_bundle_v{33}.tar``）；下面这条就是它，pin 在脚本里便于核对。
const BUNDLE_URL = "https://relay.fullyjustified.net/default_bundle_v33.tar";
const FORMAT_SERIAL = 33;
// ---------------------------------------------------------------- 参数
const argv = process.argv.slice(2);
const arg = (name, dflt) => {
  const hit = argv.find((a) => a.startsWith(`--${name}=`));
  return hit ? hit.slice(name.length + 3) : dflt;
};
const PHASE = arg("phase", "all");
const SEED_CACHE = arg("seed-cache", "");
const TIMEOUT_SECS = Number(arg("timeout-secs", "900"));
const KEEP_STAGE = argv.includes("--keep-stage");

export {
  HERE, ROOT, CLI, TMPDIR, STAGE, CACHE, CONFIG, PROJECTS, LOGS, STAGED_BUNDLE, TARGET,
  VALIDATE_CACHE, VALIDATE_CONFIG, VALIDATE_PROJ, VALIDATE_LOGS, SUMMARY,
  BUNDLE_URL, FORMAT_SERIAL, PHASE, SEED_CACHE, TIMEOUT_SECS, KEEP_STAGE,
};
