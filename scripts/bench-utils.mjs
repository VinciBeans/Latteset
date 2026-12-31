// bundle 基准的工具函数（模块拆分：自 gen-bench-bundle.mjs 逐字外移）。
//
// 各阶段（gen/install/validate/main）共用：哈希/文件系统/CLI 调用/设置写入。
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
import { CLI, ROOT, PROJECTS, TMPDIR, TIMEOUT_SECS } from "./bench-config.mjs";
import { GENERATED } from "./bench-fixtures.mjs";

// ---------------------------------------------------------------- 工具
const sha256 = (buf) => createHash("sha256").update(buf).digest("hex");
const posix = (p) => p.split("\\").join("/");
const exists = (p) => existsSync(p);

function log(msg) {
  console.log(`[gen-bench-bundle] ${msg}`);
}

function walkFiles(dir, base = dir, out = []) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, e.name);
    if (e.isDirectory()) walkFiles(full, base, out);
    else if (e.isFile()) out.push(posix(relative(base, full)));
  }
  return out;
}

function rmrf(p) {
  if (existsSync(p)) rmSync(p, { recursive: true, force: true });
}

/** 环境：DSH 沙箱的 Low 完整性标签要求 TMP 在可写目录（见 docs/dev/build-env REPORT）。 */
function baseEnv() {
  const env = { ...process.env };
  env.TMP = TMPDIR;
  env.TEMP = TMPDIR;
  env.NO_COLOR = "1";
  env.CLICOLOR = "0";
  env.RUST_LOG = "info";
  return env;
}

function settingsFor(bundle, cacheDir) {
  return {
    schema_version: 3,
    compile: {
      mode: "continuous",
      debounce_ms: 500,
      new_file_wizard: true,
      timeout_secs: TIMEOUT_SECS,
    },
    tectonic: { bundle, cache_dir: cacheDir },
    root_file: null,
    ui: { theme: "light" },
  };
}

function writeSettings(dir, bundle, cacheDir) {
  rmrf(dir);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "settings.json"), JSON.stringify(settingsFor(bundle, cacheDir), null, 2));
}

function prepareProject(fx) {
  const dst = join(PROJECTS, fx.name);
  rmrf(dst);
  mkdirSync(dst, { recursive: true });
  if (fx.gen) {
    writeFileSync(join(dst, "main.tex"), GENERATED[fx.gen]);
    return dst;
  }
  const src = join(ROOT, fx.src);
  if (!existsSync(src)) throw new Error(`夹具不存在：${fx.src}`);
  cpSync(src, dst, {
    recursive: true,
    filter: (s) => {
      const name = basename(s);
      // 跳过编译中间物与自带 PDF：避免旧产物干扰（tmp/、.latteset/、顶层 *.pdf）
      if (name === "tmp" || name === ".latteset") return false;
      if (name.toLowerCase().endsWith(".pdf") && dirname(s) === src) return false;
      if (name === "main.fdb_latexmk" || name === "main.fls") return false;
      return true;
    },
  });
  return dst;
}

/** 跑一次 release CLI 编译，stdout/stderr 重定向到文件（DSH 沙箱下 Node 管道 stdio 会 EPERM）。 */
function compileOnce(projDir, configDir, logStem) {
  mkdirSync(dirname(logStem), { recursive: true });
  const outPath = `${logStem}.json`;
  const errPath = `${logStem}.err`;
  const outFd = openSync(outPath, "w");
  const errFd = openSync(errPath, "w");
  const t0 = process.hrtime.bigint();
  const r = spawnSync(CLI, ["--config-dir", configDir, "--project", projDir, "compile"], {
    cwd: ROOT,
    env: baseEnv(),
    stdio: ["ignore", outFd, errFd],
  });
  closeSync(outFd);
  closeSync(errFd);
  const wallMs = Number(process.hrtime.bigint() - t0) / 1e6;
  let report = null;
  try {
    report = JSON.parse(readFileSync(outPath, "utf8"));
  } catch {
    /* 保留原始文件供排查 */
  }
  const compile = report?.compile ?? null;
  const pdf = compile?.pdf_path ? resolve(compile.pdf_path) : null;
  return {
    exit: r.status,
    wallMs,
    status: compile?.status ?? null,
    elapsedMs: compile?.elapsed_ms ?? null,
    kind: compile?.kind ?? null,
    pdf,
    json: outPath,
    err: errPath,
  };
}


export {
  sha256, posix, exists, log, walkFiles, rmrf, baseEnv, settingsFor, writeSettings, prepareProject, compileOnce,
};
