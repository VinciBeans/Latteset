//! make-notices 环境层：路径常量、命令行开关与通用小工具（模块拆分：自 make-notices.mjs 逐字外移）。
//!
//! collect / generate 两层共用同一路径口径；`rel` 绑定 `LIC_ROOT`，`walk` 输出 POSIX 相对路径。

import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const HERE = dirname(fileURLToPath(import.meta.url));
export const ROOT = resolve(HERE, "..");
export const LIC_ROOT = join(ROOT, "src-tauri", "resources", "licenses");
export const LICENSES = join(LIC_ROOT, "LICENSES");
export const SOURCES = join(LIC_ROOT, "sources");
export const PATCHES = join(LIC_ROOT, "patches");
export const DATA = join(LIC_ROOT, "data");
export const NOTICE = join(LIC_ROOT, "THIRD-PARTY-NOTICES.md");
export const MANIFEST = join(LIC_ROOT, "manifest.json");
export const BUNDLE_DIR = join(ROOT, "test_file", "tectonic-bundle");
export const BUNDLE_ZIP = join(ROOT, "src-tauri", "resources", "tectonic-bundle.zip");
export const PATCH_SRC = join(ROOT, "test_file", "tectonic-src", "bundles", "bundles", "texlive2024-0312", "patches", "texlive");
export const TL = "C:\\texlive\\2026\\texmf-dist";
export const TLPDB = "C:\\texlive\\2026\\tlpkg\\texlive.tlpdb";
export const VCPKG_SHARE = join(ROOT, "test_file", "vcpkg", "installed", "x64-windows-static-release", "share");
export const FANDOL_SRC = join(ROOT, "test_file", "phase3", "t21-src", "fandol-src");
export const FANDOL_COMMIT = "b93300821373d3092e378e57ae22ecb8e9082c62";
export const FANDOL_REPO = "https://github.com/Yixf-Self/fandol-fonts";

const args = process.argv.slice(2);
export const CHECK = args.includes("--check");
export const COLLECT = args.includes("--collect");
export const log = (m) => console.log(`[make-notices] ${m}`);
export const sha256 = (buf) => createHash("sha256").update(buf).digest("hex");

export const posix = (p) => p.split("\\").join("/");
export const rel = (p) => posix(relative(LIC_ROOT, p));

export function walk(dir, base = dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, e.name);
    if (e.isDirectory()) walk(full, base, out);
    else if (e.isFile()) out.push(posix(relative(base, full)));
  }
  return out;
}
export const readJson = (p) => JSON.parse(readFileSync(p, "utf8"));
export const writeJson = (p, v) => {
  mkdirSync(dirname(p), { recursive: true });
  writeFileSync(p, JSON.stringify(v, null, 2) + "\n");
};
