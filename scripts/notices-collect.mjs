//! make-notices 采集层（依赖与编排）（模块拆分：自 make-notices.mjs 逐字外移）。
//!
//! `collect` 编排 + meta/bundle/Rust 依赖/C 依赖采集；文件与许可采集在 ./notices-collect-files.mjs。
//! 只在本机有 TeX Live 2026 / cargo registry / vcpkg installed / tectonic-src 时跑（--collect 模式）。

import { spawnSync } from "node:child_process";
import {
  copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync,
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import {
  BUNDLE_DIR, BUNDLE_ZIP, DATA, LICENSES, NOTICE, PATCHES, ROOT, SOURCES, TL, VCPKG_SHARE,
  log, readJson, rel, sha256, walk, writeJson,
} from "./notices-env.mjs";
import { collectFontSources, collectLicenseTexts, collectPatchedTlFiles } from "./notices-collect-files.mjs";

/** 采集模式：只在本机（有 TL/registry/vcpkg/tectonic-src/已下载字体源码）运行。 */
export function collect() {
  log("--collect：从本机素材采集（需要 TeX Live 2026 / cargo registry / vcpkg installed / tectonic-src）");
  rmrf(LICENSES);
  rmrf(SOURCES);
  rmrf(PATCHES);
  rmrf(DATA);
  for (const d of [LICENSES, SOURCES, PATCHES, DATA]) mkdirSync(d, { recursive: true });

  const { meta, bundleSum, bundleFiles } = collectMeta();
  collectBundlePackages(bundleSum, bundleFiles);
  const rustDeps = collectRustDeps();
  const ports = collectCDeps(meta);
  collectPatchedTlFiles();
  const fontSources = collectFontSources();
  collectLicenseTexts();

  log(`采集完成：Rust crate=${rustDeps.length}，C port=${ports.length}，Fandol 字体源=${fontSources.length}，LICENSES 文件=${walk(LICENSES).length}`);
  return true;
}

function collectMeta() {
  // ---- 1) meta（版本锚点 = G-L9 的 diff 点）
  const zipBytes = existsSync(BUNDLE_ZIP) ? statSync(BUNDLE_ZIP).size : null;
  const bundleSum = readFileSync(join(BUNDLE_DIR, "SHA256SUM"), "utf8").trim();
  // 文件数/字节数从 bundle 实内容派生（不再硬编码；SHA256SUM 是 digest 载体，不计入文件数）
  const bundleNames = walk(BUNDLE_DIR).filter((n) => n !== "SHA256SUM");
  const bundleFiles = bundleNames.length;
  const bundleUncompressedBytes = bundleNames.reduce((s, n) => s + statSync(join(BUNDLE_DIR, n)).size, 0);
  const product = existsSync(join(ROOT, "test_file", "phase3", "product-bundle.json"))
    ? readJson(join(ROOT, "test_file", "phase3", "product-bundle.json"))
    : null;
  const meta = {
    generatedAt: new Date().toISOString(),
    auditDate: "2026-11-20",
    engine: { name: "tectonic", version: "0.17.0", formatSerial: 33, license: "MIT" },
    bundle: {
      product: "src-tauri/resources/tectonic-bundle.zip",
      digest: bundleSum,
      files: bundleFiles,
      uncompressedBytes: bundleUncompressedBytes,
      zipBytes,
      zipSha256: product?.zipSha256 ?? null,
      source: "https://relay.fullyjustified.net/default_bundle_v33.tar",
      texLiveLineage: "tectonic-src/bundles/bundles/texlive2024-0312",
    },
    vcpkg: {
      triplet: "x64-windows-static-release",
      pinRev: "a62ce77d56ee07513b4b67de1ec2daeaebfae51a",
    },
    licensingDoc: "docs/dev/tectonic-licensing.md",
  };
  writeJson(join(DATA, "meta.json"), meta);
  return { meta, bundleSum, bundleFiles };
}

function collectBundlePackages(bundleSum, bundleFiles) {
  // ---- 2) bundle 包→许可（来自 T16 对 TL 2026 tlpdb 的映射结果；committed 快照）
  const audit = readJson(join(ROOT, "test_file", "audit-bundle-map.json"));
  const packages = Object.entries(audit.packages)
    .map(([name, v]) => ({ name, license: v.license, files: v.count }))
    .sort((a, b) => a.name.localeCompare(b.name));
  writeJson(join(DATA, "bundle-packages.json"), {
    note:
      `TL 2026 tlpdb 按 basename 映射随包代表集（${bundleFiles} 文件）；license 取 catalogue-license。同名文件可能命中多个包 ⇒ 全部列出（audit 脚本口径）；10 个无归属文件见 unmatched-files.json。`,
    mappedAt: new Date().toISOString(),
    bundleDigest: bundleSum,
    packageCount: packages.length,
    packages,
  });
  const unmatchedNotes = {
    "SHA256SUM": "本产品目录 bundle 的 digest 文件（非 TL 内容）",
    "dehyphn-x-2022-03-16.pat": "TL hyph-utf8 生成物（TeX Live 构建期由 dehyphn-x 生成）；来源 TL 2024-03-12，许可见 hyph-utf8（LPPL/GPL 组合，逐文件头声明）",
    "dehyphn-x-2022-03-16.tex": "同上",
    "dehypht-x-2022-03-16.pat": "同上",
    "dehypht-x-2022-03-16.tex": "同上",
    "hyph-quote-rm.tex": "TL hyph-utf8（文件头声明，见 LICENSES/gpl-2.0.txt / knuth 相关声明）",
    "kanjix.map": "TL uptex-base 生成物（map 数据，来源 TL 2024-03-12；许可随 uptex-base）",
    "pdftex.map": "TL pdftex 生成物（由 updmap 汇聚各 fontmap；逐包许可见表内各字体/包）",
    "pgfkeysfiltered.code.tex": "TL pgf 生成物（pgf 许可 LPPL1.3c + GPL2 + FDL）",
    "tectonic-format-latex.tex": "Tectonic 自带（MIT，Tectonic 项目）",
  };
  writeJson(join(DATA, "unmatched-files.json"), {
    note: "按 basename 映射不到 TL 包的文件（生成物/产品文件），人工归属如下。",
    files: audit.unmatched.map((name) => ({ name, attribution: unmatchedNotes[name] ?? "见 TL 上游（未归属，发布前复核）" })),
  });
}

function collectRustDeps() {
  // ---- 3) Rust 依赖清单 + 去重许可文本
  log("采集 Rust 依赖（cargo metadata）…");
  const metaRun = spawnSync(cargoBin(), ["metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc"], {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 128 * 1024 * 1024,
  });
  if (metaRun.status !== 0) throw new Error(`cargo metadata 失败：${metaRun.stderr?.slice(0, 500)}`);
  const cargoMeta = JSON.parse(metaRun.stdout);
  const workspaceIds = new Set(cargoMeta.workspace_members);
  const resolveNode = new Map(cargoMeta.resolve.nodes.map((n) => [n.id, n]));
  const reachable = new Set();
  // 只跟 **normal** 依赖（真正链接进二进制的 crate）；build/dev 依赖不进发行物，不列清单 A。
  const walkDeps = (id) => {
    if (reachable.has(id)) return;
    reachable.add(id);
    for (const d of resolveNode.get(id)?.deps ?? []) {
      const kinds = d.dep_kinds ?? [];
      const isRuntime = kinds.length === 0 || kinds.some((k) => k.kind === null || k.kind === "normal");
      if (isRuntime) walkDeps(d.pkg);
    }
  };
  // 根是 workspace（virtual）；从 workspace 成员出发
  for (const id of workspaceIds) if (resolveNode.has(id)) walkDeps(id);
  const pkgs = cargoMeta.packages.filter(
    (p) => reachable.has(p.id) && !workspaceIds.has(p.id) && !p.source?.startsWith("path+"),
  );
  const rustTexts = new Map(); // sha12 -> {file, textRelative}
  const rustDeps = [];
  for (const p of pkgs) {
    const dir = dirname(p.manifest_path);
    const licenseFiles = (existsSync(dir) ? readdirSync(dir) : [])
      .filter((n) => /^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT)/i.test(n))
      .filter((n) => statSync(join(dir, n)).isFile())
      .sort();
    const texts = [];
    for (const f of licenseFiles) {
      const buf = readFileSync(join(dir, f));
      const h = sha256(buf).slice(0, 12);
      if (!rustTexts.has(h)) {
        const target = join(LICENSES, "rust", `${h}-${f}`);
        mkdirSync(dirname(target), { recursive: true });
        writeFileSync(target, buf);
        rustTexts.set(h, target);
      }
      texts.push(rel(rustTexts.get(h)));
    }
    rustDeps.push({
      name: p.name,
      version: p.version,
      license: p.license ?? "（见 license_file）",
      repository: p.repository ?? null,
      licenseFiles: texts,
    });
  }
  rustDeps.sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
  writeJson(join(DATA, "rust-deps.json"), {
    note: "清单 A：随二进制链接的 crates.io 依赖（不含 workspace 成员）。许可文本按文件内容去重存于 LICENSES/rust/。",
    count: rustDeps.length,
    crates: rustDeps,
  });
  return rustDeps;
}

function collectCDeps(meta) {
  // ---- 4) C 依赖（vcpkg 11 port）的 copyright 全文
  const ports = [
    "freetype", "harfbuzz", "graphite2", "icu", "fontconfig", "libpng",
    "brotli", "bzip2", "dirent", "expat", "zlib",
  ];
  const cDeps = [];
  for (const port of ports) {
    const copyright = join(VCPKG_SHARE, port, "copyright");
    if (!existsSync(copyright)) throw new Error(`缺 vcpkg copyright：${copyright}`);
    const target = join(LICENSES, "c-deps", `${port}.txt`);
    mkdirSync(dirname(target), { recursive: true });
    copyFileSync(copyright, target);
    cDeps.push({ port, copyright: rel(target), bytes: statSync(copyright).size });
  }
  writeJson(join(DATA, "c-deps.json"), {
    note: "清单 B：vcpkg x64-windows-static-release 静态链接的 C/C++ 依赖（11 个直接 port；传递依赖已并入各 port 的 copyright 文本）。",
    triplet: meta.vcpkg.triplet,
    pinRev: meta.vcpkg.pinRev,
    ports: cDeps,
  });
  return ports;
}

/** 极简限流 cargo 可执行（PATH 上有 cargo；本机 DSH 环境也满足）。 */
function cargoBin() {
  return process.platform === "win32" ? "cargo.exe" : "cargo";
}

function rmrf(p) {
  if (existsSync(p)) rmSync(p, { recursive: true, force: true });
}
