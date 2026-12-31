#!/usr/bin/env node
// 阶段③ T14b：生成"基线测试 bundle"（覆盖代表性文档集的本地 DirBundle）。
//
// 产物：`test_file/tectonic-bundle/`（424+ 文件、带 SHA256SUM 的目录 bundle）。
// 来源：Tectonic 上游 default bundle（`default_bundle_v33.tar`，与格式版本 33 同源）。
//       引擎以 HTTP Range 从该 tar 按需取文件（只取代表性文档集用到的，不下载 2.8 GB 全量），
//       取到的文件落在 `<cache>/data/<digest>/`；本脚本把这些文件 + 旧夹具并集落成目录 bundle。
//
// 用 release CLI 从上游 bundle 按需取文件；**夹具先由 scripts/gen-bench-projects.mjs 生成**
// （六档 + beamer + biblatex/biber + biblatex/bibtex；都 gitignore）。本脚本在夹具缺失时会
// 自动先跑一次 gen-bench-projects，保证干净 checkout（CI 代表集缓存未命中）能自足重建。
//
// 用法（全部命令在仓库根执行；本机 DSH 沙箱需要 TMP 指向工作区，脚本自己设置）：
//   node scripts/gen-bench-bundle.mjs --phase=gen       # 网络取文件 + 组装 staging（慢，首次 5–15 分钟）
//   node scripts/gen-bench-bundle.mjs --phase=install   # 把 staging 合并进 test_file/tectonic-bundle
//   node scripts/gen-bench-bundle.mjs --phase=validate  # 用本地 DirBundle 重编全部夹具 + validate-pdf
//   node scripts/gen-bench-bundle.mjs --phase=all       # 三步串跑（默认 gen 会复用已有 cache）
//
// 可复现性：夹具名单、bundle URL、pin 的格式版本都写在本文件；`--seed-cache` 可把上次生成的
// cache 拷进来避免重复联网。输出 digest 的定义见 computeDigest()（对 "sha256␠␠文件名" 行按文件名
// 排序后拼串再 sha256）——与上游 tar 的 digest 不同，因为这个目录 bundle 是**子集**，digest 只用于
// 本产物自身（format 缓存键）与可复现核对。
//
// 环境：release CLI（`src-tauri/target/release/latteset-cli.exe`，由 `npm run lib:cli` 生成）。
//       必须存在；脚本不自动构建（构建入口是 scripts/with-tectonic-lib.ps1）。

import { spawnSync } from "node:child_process";
import {
  closeSync,
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, relative } from "node:path";
import {
  ROOT, STAGE, STAGED_BUNDLE, TARGET, VALIDATE_CACHE, VALIDATE_CONFIG, VALIDATE_PROJ, VALIDATE_LOGS, PHASE,
} from "./bench-config.mjs";
import { FIXTURES, GENERATED } from "./bench-fixtures.mjs";
import { baseEnv, compileOnce, log, posix, rmrf, walkFiles, writeSettings } from "./bench-utils.mjs";
import { gen } from "./bench-gen.mjs";

// ---------------------------------------------------------------- install
function install() {
  if (!existsSync(join(STAGED_BUNDLE, "SHA256SUM"))) {
    throw new Error(`staging bundle 不存在或不完整：${STAGED_BUNDLE}（先跑 --phase=gen）`);
  }
  const staged = new Set(walkFiles(STAGED_BUNDLE));
  mkdirSync(TARGET, { recursive: true });
  // 先删 target 里 staging 没有的文件（保证 dir 内容 = digest 口径），SHA256SUM 最后写
  for (const name of walkFiles(TARGET)) {
    if (name !== "SHA256SUM" && !staged.has(name)) rmSync(join(TARGET, name), { force: true });
  }
  let copied = 0;
  for (const name of staged) {
    if (name === "SHA256SUM") continue;
    const dst = join(TARGET, name);
    mkdirSync(dirname(dst), { recursive: true });
    copyFileSync(join(STAGED_BUNDLE, name), dst);
    copied++;
  }
  copyFileSync(join(STAGED_BUNDLE, "SHA256SUM"), join(TARGET, "SHA256SUM"));
  const { digest, files, bytes } = computeDigest(TARGET);
  const written = readFileSync(join(TARGET, "SHA256SUM"), "utf8").trim();
  if (written !== digest) throw new Error(`SHA256SUM 校验失败：文件写的是 ${written}，重算是 ${digest}`);
  log(`install 完成：${TARGET} files=${files} bytes=${bytes} digest=${digest}（复制 ${copied} 文件）`);
  return { target: TARGET, digest, files, bytes };
}

// ---------------------------------------------------------------- validate
function validate() {
  if (!existsSync(join(TARGET, "SHA256SUM"))) throw new Error(`目标 bundle 不完整：${TARGET}`);
  ensureFixtures();
  rmrf(VALIDATE_CACHE);
  rmrf(VALIDATE_PROJ);
  mkdirSync(VALIDATE_CACHE, { recursive: true });
  mkdirSync(VALIDATE_PROJ, { recursive: true });
  // 用 file:/// URL（绝对路径直写会被上游当 URL scheme；见 crates/latteset-tectonic/src/bundle.rs）
  const bundleUrl = `file:///${posix(TARGET).replace(/^\//, "")}`;
  writeSettings(VALIDATE_CONFIG, bundleUrl, VALIDATE_CACHE);
  log(`validate：bundle=${bundleUrl} cache=${VALIDATE_CACHE}`);

  const results = [];
  for (const fx of FIXTURES) {
    const proj = join(VALIDATE_PROJ, fx.name);
    rmrf(proj);
    mkdirSync(proj, { recursive: true });
    if (fx.gen) writeFileSync(join(proj, "main.tex"), GENERATED[fx.gen]);
    else {
      const src = join(ROOT, fx.src);
      cpSync(src, proj, {
        recursive: true,
        filter: (s) => {
          const name = basename(s);
          if (name === "tmp" || name === ".latteset") return false;
          if (name.toLowerCase().endsWith(".pdf") && dirname(s) === src) return false;
          return true;
        },
      });
    }
    const stem = join(VALIDATE_LOGS, fx.name);
    const r = compileOnce(proj, VALIDATE_CONFIG, stem);
    let pdfCheck = null;
    if (r.pdf && existsSync(r.pdf)) {
      pdfCheck = runValidatePdf(r.pdf, stem);
    }
    const ok = r.exit === 0 && r.status === "success" && pdfCheck?.ok === true;
    results.push({ name: fx.name, ok, ...r, pdfCheck });
    log(
      `  ${ok ? "PASS" : "FAIL"} ${fx.name}: exit=${r.exit} status=${r.status} ` +
        `elapsed=${r.elapsedMs}ms pdfCheck=${pdfCheck ? (pdfCheck.ok ? "ok" : "fail") : "none"}`,
    );
  }
  const summary = {
    ok: results.every((r) => r.ok),
    phase: "validate",
    bundle: TARGET,
    digest: readFileSync(join(TARGET, "SHA256SUM"), "utf8").trim(),
    fixtures: results.map((r) => ({
      name: r.name,
      ok: r.ok,
      exit: r.exit,
      status: r.status,
      elapsedMs: r.elapsedMs,
      pdfBytes: r.pdf && existsSync(r.pdf) ? statSync(r.pdf).size : 0,
      pdfChecks: r.pdfCheck?.checks ?? null,
      json: posix(relative(ROOT, r.json)),
      err: posix(relative(ROOT, r.err)),
    })),
  };
  writeFileSync(join(STAGE, "validate-summary.json"), JSON.stringify(summary, null, 2));
  log(`validate 完成：ok=${summary.ok}（${results.filter((r) => r.ok).length}/${results.length}）`);
  if (!summary.ok) process.exitCode = 1;
}

/** 用仓库的 scripts/validate-pdf.mjs 复核产物；返回 {ok, checks}。 */
function runValidatePdf(pdfPath, stem) {
  const outPath = `${stem}.validate.json`;
  const errPath = `${stem}.validate.err`;
  const outFd = openSync(outPath, "w");
  const errFd = openSync(errPath, "w");
  const r = spawnSync(process.execPath, [join(ROOT, "scripts", "validate-pdf.mjs"), "--pdf", pdfPath, "--json"], {
    cwd: ROOT,
    env: baseEnv(),
    stdio: ["ignore", outFd, errFd],
  });
  closeSync(outFd);
  closeSync(errFd);
  try {
    const report = JSON.parse(readFileSync(outPath, "utf8"));
    const noFffd = report.checks?.find((c) => c.name === "无 U+FFFD");
    return { ok: r.status === 0 && report.ok === true && noFffd?.ok === true, checks: report.checks ?? [], json: outPath };
  } catch {
    return { ok: false, checks: [], json: null, err: errPath };
  }
}

// ---------------------------------------------------------------- main
try {
  if (PHASE === "gen" || PHASE === "all") gen();
  if (PHASE === "install" || PHASE === "all") install();
  if (PHASE === "validate" || PHASE === "all") validate();
  if (!["gen", "install", "validate", "all"].includes(PHASE)) {
    console.error(`未知 --phase=${PHASE}（gen|install|validate|all）`);
    process.exit(2);
  }
} catch (e) {
  console.error(`[gen-bench-bundle] 失败：${e?.stack ?? e}`);
  process.exit(1);
}
