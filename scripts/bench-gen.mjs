// bundle 基准的 gen 阶段（模块拆分：自 gen-bench-bundle.mjs 逐字外移）。
//
// gen() = 生成六档工程 → 组装 bundle → 写入 STAGED_BUNDLE 的主流程
//（--phase=gen|all 时由 main 调用；pickCacheDataDir/ensureFixtures/computeDigest 为其内部步骤）。
import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
import {
  CACHE, CLI, CONFIG, KEEP_STAGE, LOGS, PROJECTS, ROOT, SEED_CACHE, STAGE,
  STAGED_BUNDLE, SUMMARY, TARGET, TMPDIR, BUNDLE_URL, FORMAT_SERIAL,
} from "./bench-config.mjs";
import { FIXTURES, REQUIRED } from "./bench-fixtures.mjs";
import { baseEnv, compileOnce, log, posix, prepareProject, rmrf, sha256, walkFiles, writeSettings } from "./bench-utils.mjs";

// ---------------------------------------------------------------- gen
function pickCacheDataDir() {
  const dataRoot = join(CACHE, "data");
  if (!existsSync(dataRoot)) throw new Error(`缓存里没有 data/：${dataRoot}（网络 bundle 没取到文件？）`);
  const dirs = readdirSync(dataRoot, { withFileTypes: true })
    .filter((e) => e.isDirectory())
    .map((e) => join(dataRoot, e.name));
  if (!dirs.length) throw new Error(`缓存 data/ 下没有 digest 目录：${dataRoot}`);
  // 取文件最多的那个（正常情况下只有一个 digest）
  dirs.sort((a, b) => walkFiles(b).length - walkFiles(a).length);
  return { dir: dirs[0], digest: basename(dirs[0]) };
}

/** 夹具缺失（干净 checkout / CI 缓存未命中）⇒ 先由 scripts/gen-bench-projects.mjs 确定性生成。 */
function ensureFixtures() {
  const missing = FIXTURES.filter((fx) => fx.src && !existsSync(join(ROOT, fx.src)));
  if (!missing.length) return;
  log(`夹具缺失 ${missing.length} 个（${missing.map((f) => f.name).join(", ")}）⇒ 先跑 scripts/gen-bench-projects.mjs`);
  const r = spawnSync(process.execPath, [join(ROOT, "scripts", "gen-bench-projects.mjs")], {
    cwd: ROOT,
    env: baseEnv(),
    stdio: "inherit",
  });
  if (r.status !== 0) throw new Error(`gen-bench-projects 失败（exit ${r.status}）`);
  for (const fx of missing) {
    if (!existsSync(join(ROOT, fx.src))) throw new Error(`生成后仍缺夹具：${fx.src}`);
  }
  log("夹具已生成");
}

function gen() {
  if (!existsSync(CLI)) {
    throw new Error(`缺 release CLI：${CLI}（先跑 npm run lib:cli，入口 scripts/with-tectonic-lib.ps1）`);
  }
  ensureFixtures();
  if (KEEP_STAGE) log("--keep-stage：保留 staging/cache");
  else rmrf(STAGE);
  for (const d of [CACHE, CONFIG, PROJECTS, LOGS, TMPDIR, STAGED_BUNDLE]) mkdirSync(d, { recursive: true });

  // 把上次的 cache 拷进来（省一次联网；format 与已取文件都复用）
  if (SEED_CACHE) {
    const seed = resolve(ROOT, SEED_CACHE);
    if (!existsSync(seed)) throw new Error(`--seed-cache 不存在：${seed}`);
    log(`seed cache：${seed} → ${CACHE}`);
    cpSync(seed, CACHE, { recursive: true });
  }

  // 网络 bundle + 独立 config（bundle=URL、cache=STAGE/cache、timeout=--timeout-secs）
  writeSettings(CONFIG, BUNDLE_URL, CACHE);
  log(`bundle 源：${BUNDLE_URL}（format serial=${FORMAT_SERIAL}）`);
  log(`CLI：${CLI}`);
  log(`夹具 ${FIXTURES.length} 个：${FIXTURES.map((f) => f.name).join(", ")}`);

  const results = [];
  for (const fx of FIXTURES) {
    const proj = prepareProject(fx);
    const stem = join(LOGS, fx.name);
    log(`→ 编译 ${fx.name} …`);
    const r = compileOnce(proj, CONFIG, stem);
    const ok = r.exit === 0 && r.status === "success" && r.pdf && existsSync(r.pdf);
    results.push({ ...fx, ...r, ok });
    log(
      `  ${ok ? "PASS" : "FAIL"} ${fx.name}: exit=${r.exit} status=${r.status} elapsed=${r.elapsedMs}ms ` +
        `wall=${Math.round(r.wallMs)}ms pdf=${r.pdf ? statSync(r.pdf).size : 0}B`,
    );
  }

  // 组装 staging bundle：旧夹具（并集基底）+ 本次网络缓存取到的文件
  const base = TARGET;
  if (existsSync(join(base, "SHA256SUM"))) {
    for (const name of walkFiles(base)) {
      if (name === "SHA256SUM") continue;
      const dst = join(STAGED_BUNDLE, name);
      mkdirSync(dirname(dst), { recursive: true });
      copyFileSync(join(base, name), dst);
    }
    log(`基底：${base}（${walkFiles(base).length} 文件，取并集）`);
  }
  const { dir: dataDir, digest: upstreamDigest } = pickCacheDataDir();
  const fetched = walkFiles(dataDir);
  for (const name of fetched) {
    const dst = join(STAGED_BUNDLE, name);
    mkdirSync(dirname(dst), { recursive: true });
    copyFileSync(join(dataDir, name), dst);
  }
  log(`网络缓存：${dataDir}（${fetched.length} 文件，upstream digest=${upstreamDigest}）`);

  // 覆盖清单静态检查
  const names = new Set(walkFiles(STAGED_BUNDLE));
  const missing = REQUIRED.filter((n) => !names.has(n));
  if (missing.length) {
    log(`✗ 覆盖清单缺 ${missing.length} 项：${missing.join(", ")}`);
  } else {
    log(`✓ 覆盖清单 ${REQUIRED.length} 项全部命中`);
  }

  // 写 SHA256SUM（digest 定义见文件头）
  const { digest, files, bytes, manifestLines } = computeDigest(STAGED_BUNDLE);
  writeFileSync(join(STAGED_BUNDLE, "SHA256SUM"), digest + "\n");
  const summary = {
    ok: missing.length === 0 && results.every((r) => r.ok),
    phase: "gen",
    source: BUNDLE_URL,
    formatSerial: FORMAT_SERIAL,
    upstreamDigest,
    digest,
    files,
    bytes,
    manifestLines,
    stagedBundle: STAGED_BUNDLE,
    cache: CACHE,
    seedCache: SEED_CACHE || null,
    fixtures: results.map((r) => ({
      name: r.name,
      ok: r.ok,
      exit: r.exit,
      status: r.status,
      elapsedMs: r.elapsedMs,
      pdfBytes: r.pdf && existsSync(r.pdf) ? statSync(r.pdf).size : 0,
      json: posix(relative(ROOT, r.json)),
      err: posix(relative(ROOT, r.err)),
    })),
    missingRequired: missing,
  };
  writeFileSync(SUMMARY, JSON.stringify(summary, null, 2));
  log(`staging 完成：digest=${digest} files=${files} bytes=${bytes}（manifest ${manifestLines} 行）`);
  log(`summary：${SUMMARY}`);
  if (!summary.ok) process.exitCode = 1;
}

/** digest = sha256( 对每个文件 "sha256  <相对路径>\n"，按相对路径（UTF-8 字节序）排序后拼接 )。 */
function computeDigest(dir) {
  const names = walkFiles(dir)
    .filter((n) => n !== "SHA256SUM")
    .sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)));
  let bytes = 0;
  const lines = [];
  for (const name of names) {
    const buf = readFileSync(join(dir, name));
    bytes += buf.length;
    lines.push(`${sha256(buf)}  ${name}\n`);
  }
  const manifest = lines.join("");
  return { digest: sha256(manifest), files: names.length, bytes, manifestLines: lines.length };
}


export { gen };
