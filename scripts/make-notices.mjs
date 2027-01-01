#!/usr/bin/env node
// 阶段③ T21（G-L3）：第三方声明（THIRD-PARTY-NOTICES）与 GPL 字体源码随包。
//
// 两种模式：
//   node scripts/make-notices.mjs            # 从**已入库**的 data/ + LICENSES/ + sources/ 生成
//                                            #   resources/licenses/THIRD-PARTY-NOTICES.md + manifest.json
//   node scripts/make-notices.mjs --check    # CI/复核：重算并与已入库产物逐字节比对（不写文件）
//   node scripts/make-notices.mjs --collect  # 开发机一次性采集：从本机 TeX Live / cargo registry /
//                                            #   vcpkg installed / Tectonic checkout / 已下载的字体源码
//                                            #   生成 data/、LICENSES/、sources/、patches/ 输入（需联网/本机素材）
//
// 为什么分成"采集"与"生成"两段：
// - **生成**必须离线、确定性、可被 CI 复核 ⇒ 只读入库的 `src-tauri/resources/licenses/**`。
// - **采集**依赖本机 TeX Live 2026（tlpdb 做 bundle 包→许可映射）、cargo registry（crate 许可文本）、
//   vcpkg 安装树（port 的 copyright 全文）、Tectonic checkout（TL patch 原文）与 CTAN/GitHub 的字体源码；
//   这些在 CI 上没有。采集结果全部入库（清单 + 文本 + 源码），换 bundle/依赖时重跑采集并提交 diff。
//
// 关键口径（docs/dev/tectonic-licensing.md §5 / §9）：
// - GPL 字体（Fandol）按 GPLv3 §6 随安装包附 **Corresponding Source**（cidfont.ps/AFM/features/…）；
// - 随包 bundle 只含代表集，逐包许可表来自 TL 2026 tlpdb 映射（126 包 + 10 个无归属文件已人工归属）；
// - 被 patch 的 TL 文件：只随包 `latex.ltx`（LPPL1.3c），变更说明 + diff + 原件获取方式；其余 3 个
//   patch 对应的文件不在随包集合内，如实登记。

import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

import {
  BUNDLE_DIR, BUNDLE_ZIP, CHECK, COLLECT, DATA, FANDOL_COMMIT, FANDOL_REPO, FANDOL_SRC,
  HERE, LIC_ROOT, LICENSES, MANIFEST, NOTICE, PATCH_SRC, PATCHES, ROOT, SOURCES, TL, TLPDB,
  VCPKG_SHARE, log, posix, readJson, rel, sha256, walk, writeJson,
} from "./notices-env.mjs";
import { collect } from "./notices-collect.mjs";

// ---------------------------------------------------------------- generate

function buildNotice() {
  const meta = readJson(join(DATA, "meta.json"));
  const bundlePkgs = readJson(join(DATA, "bundle-packages.json"));
  const unmatched = readJson(join(DATA, "unmatched-files.json"));
  const rust = readJson(join(DATA, "rust-deps.json"));
  const cDeps = readJson(join(DATA, "c-deps.json"));
  const patched = readJson(join(DATA, "patched-tl-files.json"));
  const sources = readJson(join(DATA, "sources.json"));
  const licenseTexts = readJson(join(DATA, "license-texts.json"));

  const licFile = (id) => licenseTexts.texts.find((t) => t.id === id)?.file ?? null;
  const L = [];
  const h = (n, s) => L.push(`${"#".repeat(n)} ${s}`, "");
  const p = (s = "") => L.push(s);

  h(1, "Latteset 第三方声明（THIRD-PARTY-NOTICES）");
  p(`本安装包包含第三方软件与字体。本文件列出其版权与许可信息；完整许可文本见同目录 \`LICENSES/\`，`);
  p(`GPL/LGPL 组件的对应源码见 \`sources/\`，被修改过的 TeX Live 文件补丁见 \`patches/\`。`);
  p();
  p(`- 生成时间：${meta.generatedAt}`);
  p(`- 审计日期：${meta.auditDate}（G-L1..G-L9，见仓库 \`${meta.licensingDoc}\`）`);
  p(`- 引擎：${meta.engine.name} ${meta.engine.version}（format serial ${meta.engine.formatSerial}，MIT）`);
  p(`- 内置精简宏包集（bundle）：digest \`${meta.bundle.digest}\`，${meta.bundle.files} 文件 / ${meta.bundle.uncompressedBytes} B（zip ${meta.bundle.zipBytes} B，sha256 \`${meta.bundle.zipSha256}\`）`);
  p(`- bundle 来源：${meta.bundle.source}（TeX Live 血统：${meta.bundle.texLiveLineage}）`);
  p(`- C 依赖：vcpkg ${meta.vcpkg.triplet}（pin \`${meta.vcpkg.pinRev}\`）`);
  p();
  p(`> 若本文件与随包文件不一致，以 \`manifest.json\` 记录的 sha256 为准（\`node scripts/make-notices.mjs --check\` 可复核）。`);
  p();

  h(2, "Tectonic（MIT）");
  p("本产品的 TeX 引擎 Tectonic 以 MIT 许可分发：");
  p();
  p("```");
  p(readFileSync(join(LIC_ROOT, licFile("MIT-Tectonic")), "utf8").trim());
  p("```");
  p();

  h(2, "Rust 依赖（清单 A）");
  p(`随二进制链接的 crates.io 运行时依赖共 **${rust.count}** 个（不含本仓库 workspace 成员）。逐 crate 的许可标识与许可文本路径：`);
  p();
  const byLicense = new Map();
  for (const c of rust.crates) {
    const key = c.license;
    if (!byLicense.has(key)) byLicense.set(key, []);
    byLicense.get(key).push(c);
  }
  p("| 许可标识 | crate 数 | crate（name version） |");
  p("|---|---|---|");
  for (const [lic, list] of [...byLicense.entries()].sort((a, b) => b[1].length - a[1].length)) {
    p(`| \`${lic}\` | ${list.length} | ${list.slice(0, 12).map((c) => `\`${c.name} ${c.version}\``).join("、")}${list.length > 12 ? "、…" : ""} |`);
  }
  p();
  p("> 逐个 crate 的版权行/许可原文：见 `LICENSES/rust/`（按文件内容去重，路径与 crate 的对应关系见 `data/rust-deps.json`）。");
  p("> MPL-2.0 组件（如 `windows`/`winapi` 系、`option-ext` 等）按 MPL-2.0 §3.1 以**未修改**形式静态链接；其源码可从 crates.io 对应版本获取（`Cargo.lock` 钉版本）。");
  p();

  h(2, "C/C++ 依赖（清单 B：vcpkg 静态链接，11 个 port）");
  p("| port | 许可摘要 | 版权/许可全文 |");
  p("|---|---|---|");
  for (const c of cDeps.ports) {
    p(`| \`${c.port}\` | 见全文（${c.bytes} B） | \`${c.copyright}\` |`);
  }
  p();
  p("- FreeType 采用 **FTL**（FreeType License，BSD 风格）或其 GPLv2 双许可；本产品选择 **FTL**，因此不触发 GPL 传染。");
  p("- fontconfig / graphite2 为 **MPL-2.0**；本产品未修改其源码，按 MPL-2.0 静态链接。");
  p("- ICU 为 Unicode License；harfbuzz/brotli/dirent/expat/zlib/bzip2/libpng 为宽松许可。全文见上表文件。");
  p("- `fontconfig` 的 `nls` 特性**未开启**（避免引入 LGPL 的 gettext-libintl，见许可审计 §3 约束②）。");
  p();

  h(2, "内置精简宏包集（bundle）逐包许可证");
  p(`随包 bundle 共 ${bundlePkgs.packageCount} 个 TL 包（归属自 TL 2026 tlpdb 映射；10 个生成物/产品文件见文末）。许可分布与全文：`);
  p();
  const licHist = new Map();
  for (const b of bundlePkgs.packages) {
    const key = b.license ?? "(none)";
    licHist.set(key, (licHist.get(key) ?? 0) + 1);
  }
  p("| 许可证 | 包数 | 对应规范全文 |");
  p("|---|---|---|");
  const licMap = {
    "lppl1.3c": "LPPL-1.3c",
    "lppl1.3": "LPPL-1.3c",
    "lppl1.3c_gpl2_fdl": "LPPL-1.3c + GPL-2.0 + GFDL-1.3",
    "lppl1.3c_gpl2": "LPPL-1.3c + GPL-2.0",
    lppl: "LPPL-1.3c",
    gpl2: "GPL-2.0",
    gpl: "GPL-2.0",
    gpl2plus: "GPL-2.0",
    lgpl: "LGPL-2.1",
    ofl: "OFL-1.1",
    gfl: "GFL-1.0",
    knuth: "Knuth（见 §6 说明）",
    pd: "公有领域（无义务）",
    mit: "LICENSES/rust/ 或上游（见 §3）",
    x11: "X11/MIT 风格（见 §3 LICENSES/rust/）",
    other_free: "各包自带的 free 许可（见包名与 TL 上游）",
    none: "无 catalogue-license 字段：文件头声明见 §5.3 表",
  };
  for (const [lic, n] of [...licHist.entries()].sort((a, b) => b[1] - a[1])) {
    const ref = licMap[lic.replace(/ /g, "_")] ?? licMap[lic] ?? "见该包 TL 上游";
    p(`| \`${lic}\` | ${n} | ${ref} |`);
  }
  p();
  p("### 5.1 完整文本文件");
  p();
  for (const id of ["lppl-1.3c", "gpl-2.0", "gpl-3.0", "lgpl-2.1", "gfl-1.0", "ofl-1.1", "gfdl-1.3", "mpl-2.0"]) {
    const f = licFile(id);
    if (f) p(`- \`${f}\` — ${id}`);
  }
  p();
  p("### 5.2 字体类许可（G-L5）");
  p();
  p("- **Fandol**（6 个 OTF）：GPLv3 + 字体嵌入例外 ⇒ 见 §7 的 Corresponding Source；全文 `LICENSES/gpl-3.0-fandol.txt`。");
  p("- **Latin Modern**（lmroman/lmsans/lmmono，GFL-1.0）：GFL 全文 `LICENSES/gfl-1.0.txt`；本产品未改字体名、未修改字体文件。");
  p("- **AMS fonts**（amsfonts，OFL-1.1）：`LICENSES/ofl-1.1.txt`（含 Reserved Font Names 清单，未改名）。");
  p("- **Computer Modern 系**（cm/mm/cm-super 的 TFN/PFB，Knuth 许可）：按 §6 说明分发；未修改。");
  p("- **zapfding**（pzdr.tfm，GPL）：源码见 §7；AFM 随包。");
  p();
  p("### 5.3 无 catalogue-license 文件（47 项）的文件头声明");
  p();
  p("TL 的 hyph-utf8 系列（`hyphen-*` patterns）与 `tlperl.windows`（Unicode 数据文件）在 tlpdb 里无 `catalogue-license` 字段，但**逐文件头**均有版权/许可声明（GPL 或 LPPL 或 Unicode 许可）。审计脚本 `test_file/audit_bundle_heads.py` 的输出（47/47 覆盖，0 项无声明）见许可审计 §8.3；随包文本：`dehyph*-x-2022-03-16.*`、`hyph-quote-rm.tex`、`SpecialCasing.txt`、`CaseFolding.txt`、`UnicodeData.txt` 等。");
  p();

  h(2, "Knuth 字体许可（Computer Modern / TeX 字体）");
  p("随包 bundle 含 Computer Modern 家族（`cmr10.pfb`、`cmmi*.pfb`、`cmsy*.pfb` 等，tlpdb 许可证字段 `knuth`）。");
  p("Knuth 的 TeX 字体许可允许**未修改**分发并用于排版文档，但要求：① 分发不得修改文件内容；② 必须附带本声明（本文件即声明）；");
  p("③ 完整许可原文以上游为准：CTAN `systems/knuth/dist/` 的 `license` 文本（https://ctan.org/pkg/knuth）。");
  p("本产品**未修改**这些字体文件（逐文件 sha256 由 `data/bundle-packages.json` + bundle SHA256SUM 锚定）。");
  p();

  h(2, "GPL 字体的 Corresponding Source（随包）");
  p("GPL 许可要求随二进制提供**对应源码**（GPLv3 §6）。本安装包 `licenses/sources/` 内附：");
  p();
  p("| 随包二进制 | 包/许可 | 源码目录 | 文件数 / 字节 |");
  p("|---|---|---|---|");
  for (const s of sources.fonts) {
    const bytes = s.files.reduce((a, b) => a + b.bytes, 0);
    p(`| \`${s.binary}\` | ${s.package} / ${s.license} | \`${s.sourceDir}/\` | ${s.files.length} / ${bytes} |`);
  }
  p();
  p("- Fandol 源码来自上游仓库 `" + FANDOL_REPO + "`（pin commit `" + FANDOL_COMMIT + "`），含 `cidfont.ps`/`AFM`/`features`/`fontinfo` 等 AFDKO 构建输入；见 `sources/fandol/SOURCE.md`。");
  p("- 字体嵌入例外：Fandol 的 GPL 附「将字体嵌入文档不使文档受 GPL 约束」例外（`LICENSES/gpl-3.0-fandol.txt` 文末）。");
  p("- 可复现：用 Adobe AFDKO `makeotf` 在各字目录生成 OTF；构建工具与步骤见 SOURCE.md。");
  p();
  p("其余 GPL/LGPL 组件（CJKfntef.sty / fonttext.cfg / ckx.map / hyphen 系列 patterns）的 preferred form 即文本文件本身或其上游 TL 源（cslatex.dtx、dvipdfmx、hyph-utf8），见 `data/sources.json` 的 `selfSourced`。");
  p();

  h(2, "被修改的 TeX Live 文件（G-L6）");
  p("Tectonic 对 TeX Live 打补丁；本随包代表集里**实际包含**的 patch 文件如下（原件获取方式与变更说明）：");
  p();
  for (const f of patched.files) {
    p(`### ${f.file}${f.bundled ? "（随包）" : "（未随包）"}`);
    p();
    p(`- 许可：${f.license}`);
    p(`- 变更说明：${f.changeSummary}`);
    p(`- 许可影响：${f.licenseImpact}`);
    p(`- 补丁：\`${f.patchPath}\`（sha256 \`${f.patchSha256}\`）`);
    if (f.bundledSha256) p(`- 随包文件 sha256：\`${f.bundledSha256}\``);
    p(`- 原件：${f.originalSource}`);
    p();
  }
  p("> LPPL 1.3c 允许分发修改版，但要求明确标注为修改版并给出变更说明（本文件即该声明）；补丁与原件获取方式随包。");
  p();

  h(2, "无法归属的文件（10 项）");
  p("下列文件按 basename 映射不到 TL 包（多为生成物/产品文件），人工归属如下：");
  p();
  p("| 文件 | 归属 |");
  p("|---|---|");
  for (const f of unmatched.files) p(`| \`${f.name}\` | ${f.attribution} |`);
  p();

  h(2, "声明获取与联系方式");
  p("- 本文件与全文位于安装目录的 `licenses/` 下；源码在 `licenses/sources/`。");
  p("- 复审与生成：仓库 `scripts/make-notices.mjs`（`--check` 可对随包物复核；`--collect` 用于换 bundle/依赖后重采集）。");
  p("- 许可审计与门禁记录：仓库 `docs/dev/tectonic-licensing.md`（G-L1..G-L9）与 `docs/adr/0016-ship-bundle-offline.md`。");
  p();

  return L.join("\n");
}

function buildManifest() {
  const files = walk(LIC_ROOT).filter((f) => f !== "manifest.json");
  const entries = files
    .sort()
    .map((f) => ({ path: f, bytes: statSync(join(LIC_ROOT, f)).size, sha256: sha256(readFileSync(join(LIC_ROOT, f))) }));
  return {
    generatedBy: "scripts/make-notices.mjs",
    notice: "THIRD-PARTY-NOTICES.md",
    files: entries,
    totalFiles: entries.length,
    totalBytes: entries.reduce((a, b) => a + b.bytes, 0),
  };
}

function generate() {
  mkdirSync(LIC_ROOT, { recursive: true });
  const noticeText = buildNotice();
  writeFileSync(NOTICE, noticeText);
  const manifest = buildManifest();
  writeJson(MANIFEST, manifest);
  log(`生成完成：${rel(NOTICE)}（${statSync(NOTICE).size} B），manifest 共 ${manifest.totalFiles} 文件 / ${manifest.totalBytes} B`);
}

function check() {
  const expectedNotice = buildNotice();
  if (!existsSync(NOTICE)) throw new Error("缺 THIRD-PARTY-NOTICES.md（先跑 node scripts/make-notices.mjs）");
  const actual = readFileSync(NOTICE, "utf8");
  if (actual !== expectedNotice) {
    throw new Error("THIRD-PARTY-NOTICES.md 与 data/LICENSES/sources 不一致（重跑 node scripts/make-notices.mjs 并提交）");
  }
  const manifest = buildManifest();
  const committed = readJson(MANIFEST);
  const same = sha256(JSON.stringify(manifest)) === sha256(JSON.stringify(committed));
  if (!same) throw new Error("manifest.json 与当前 licenses/ 内容不一致（重跑 make-notices 并提交）");
  // 关键完整性：GPL 字体源码必须存在
  for (const s of readJson(join(DATA, "sources.json")).fonts) {
    if (!existsSync(join(LIC_ROOT, s.sourceDir))) throw new Error(`缺 GPL 字体源码目录：${s.sourceDir}`);
    for (const f of s.files) {
      if (!existsSync(join(LIC_ROOT, s.sourceDir, f.name))) throw new Error(`缺源码文件：${s.sourceDir}/${f.name}`);
    }
  }
  for (const t of readJson(join(DATA, "license-texts.json")).texts) {
    if (t.file && !existsSync(join(LIC_ROOT, t.file))) throw new Error(`缺许可文本：${t.file}`);
  }
  // 随包 bundle 一致性：bundle 存在（通常仅 CI build-windows 生成）时，校验 meta 记录的 digest 与实 SHA256SUM 一致；
  // 本地 bundle 不入库、缺席则跳过，避免误报（这是「NOTICE 描述了错误 bundle 却 --check 通过」的根因补丁）
  const bundleSumPath = join(BUNDLE_DIR, "SHA256SUM");
  if (existsSync(bundleSumPath)) {
    const meta = readJson(join(DATA, "meta.json"));
    const actualSum = readFileSync(bundleSumPath, "utf8").trim();
    if (meta.bundle.digest !== actualSum) {
      throw new Error(`bundle digest 不一致：meta.json 记录 ${meta.bundle.digest}，实 SHA256SUM 为 ${actualSum}（重采集并重生成 licenses）`);
    }
  }
  log(
    `--check 通过：NOTICE ${actual.length} B；licenses 共 ${manifest.totalFiles} 文件 / ` +
      `${(manifest.totalBytes / 1024 / 1024).toFixed(2)} MiB；sources ${readJson(join(DATA, "sources.json")).fonts.length} 组`,
  );
}

try {
  if (COLLECT) {
    collect();
    generate();
    check();
  } else if (CHECK) {
    check();
  } else {
    generate();
    check();
  }
} catch (e) {
  console.error(`[make-notices] 失败：${e?.stack ?? e}`);
  process.exit(1);
}
