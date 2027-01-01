//! make-notices 采集层（文件与许可）（模块拆分：自 make-notices.mjs 逐字外移）。
//!
//! TeX Live 源码树补丁采集 / Fandol 字体源 / 许可文本采集；由 ./notices-collect.mjs 的 `collect` 编排调用。

import {
  copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync,
} from "node:fs";
import { join } from "node:path";
import {
  BUNDLE_DIR, DATA, FANDOL_COMMIT, FANDOL_REPO, FANDOL_SRC, LICENSES, NOTICE, PATCH_SRC, PATCHES,
  ROOT, SOURCES, TL, log, rel, sha256, walk, writeJson,
} from "./notices-env.mjs";

export function collectPatchedTlFiles() {
  // ---- 5) 被 patch 的 TL 文件（G-L6）
  const patchFiles = [
    {
      file: "latex.ltx",
      patch: "latex.ltx.diff",
      bundled: true,
      originalSource:
        "TeX Live 2024-03-12 的 latex-base（CTAN macros/latex/base，2024 快照；Tectonic bundles/bundles/texlive2024-0312 取自该版本）",
      license: "LPPL 1.3c",
      changeSummary:
        "Tectonic 对 latex.ltx 打补丁以支持其「格式化/预编译 format」与跨平台确定性输出（见 patches/latex.ltx.diff）；文件名保持 latex.ltx（LPPL 1.3c 允许分发修改版，但须明确标注为修改版并附变更说明）。",
      licenseImpact:
        "修改版仍按 LPPL 1.3c 分发（LICENSES/lppl-1.3c.txt）；变更说明与 diff 随包，原件可从上方 originalSource 获取。",
    },
    {
      file: "listings.sty",
      patch: "listings.sty.diff",
      bundled: false,
      originalSource: "CTAN macros/latex/contrib/listings（TL 2024-03-12）",
      license: "LPPL 1.3",
      changeSummary: "不在随包代表集内（未分发），仅登记 Tectonic 对该文件的 patch 存在。",
      licenseImpact: "未随包 ⇒ 无分发义务；补足完整 bundle 时需重新审计。",
    },
    {
      file: "fontawesome.sty",
      patch: "fontawesome.sty.diff",
      bundled: false,
      originalSource: "CTAN fonts/fontawesome（TL 2024-03-12）",
      license: "LPPL 1.3c / OFL（字体部分）",
      changeSummary: "不在随包代表集内（未分发），仅登记 patch 存在。",
      licenseImpact: "未随包 ⇒ 无分发义务。",
    },
    {
      file: "fithesis-mu-base.sty",
      patch: "fithesis-mu-base.sty.diff",
      bundled: false,
      originalSource: "CTAN macros/latex/contrib/fithesis（TL 2024-03-12）",
      license: "LPPL 1.3c",
      changeSummary: "不在随包代表集内（未分发），仅登记 patch 存在。",
      licenseImpact: "未随包 ⇒ 无分发义务。",
    },
  ];
  for (const p of patchFiles) {
    const src = join(PATCH_SRC, p.patch);
    if (!existsSync(src)) throw new Error(`缺 patch：${src}`);
    mkdirSync(PATCHES, { recursive: true });
    copyFileSync(src, join(PATCHES, p.patch));
    p.patchPath = rel(join(PATCHES, p.patch));
    p.patchSha256 = sha256(readFileSync(src));
    if (p.bundled && existsSync(join(BUNDLE_DIR, p.file))) {
      p.bundledSha256 = sha256(readFileSync(join(BUNDLE_DIR, p.file)));
    }
  }
  writeJson(join(DATA, "patched-tl-files.json"), {
    note: "G-L6：Tectonic 对 TeX Live 的 patch 清单（来自 tectonic-src bundles/bundles/texlive2024-0312/patches/texlive/）。随包集合中实际只包含 latex.ltx。",
    files: patchFiles,
  });
}

export function collectFontSources() {
  // ---- 6) GPL 字体 Corresponding Source（随包）
  log("采集 GPL 字体源码（Fandol）…");
  const FANDOL_FONTS = [
    "FandolSong-Regular", "FandolSong-Bold", "FandolKai-Regular",
    "FandolHei-Regular", "FandolHei-Bold", "FandolFang-Regular",
  ];
  const fandolOut = join(SOURCES, "fandol");
  mkdirSync(fandolOut, { recursive: true });
  const fontSources = [];
  for (const font of FANDOL_FONTS) {
    const from = join(FANDOL_SRC, font);
    const to = join(fandolOut, font);
    mkdirSync(to, { recursive: true });
    const files = readdirSync(from).filter((n) => n !== `${font}.otf`).sort();
    for (const f of files) copyFileSync(join(from, f), join(to, f));
    fontSources.push({
      binary: `${font}.otf`,
      sourceDir: rel(to),
      files: files.map((f) => ({ name: f, bytes: statSync(join(to, f)).size })),
      buildTool: "AFDKO / makeotf（cidfont.ps + AFM + features + fontinfo → OTF）；AFM 头注明 FontForge 生成",
    });
  }
  copyFileSync(join(FANDOL_SRC, "COPYING"), join(fandolOut, "COPYING"));
  writeFileSync(
    join(fandolOut, "SOURCE.md"),
    `# Fandol 字体 Corresponding Source\n\n` +
      `随本安装包分发的 6 个 Fandol OTF 的 **Corresponding Source**（GPLv3 §6）由以下上游源码提供：\n\n` +
      `- 仓库：${FANDOL_REPO}\n` +
      `- 提交（pin）：\`${FANDOL_COMMIT}\`\n` +
      `- 上游项目页：https://fandol.github.io/（作者：Clerk Ma & Jie Su）\n` +
      `- 字体二进制来源：CTAN \`fonts/fandol\`（与上游 OTF 同源；本包只改分包方式，不改字体内容）\n\n` +
      `每个 \`<font>/\` 目录含 \`cidfont.ps\`（CID Type1 轮廓）、\`AFM\`（度量）、\`features\`（OpenType 特性）、\`fontinfo\`、` +
      `\`cidfontinfo\`、\`FontMenuNameDB\`（AFDKO 构建输入）。构建工具链为 Adobe AFDKO（\`makeotf\`），` +
      `对应二进制与源码映射见 \`data/sources.json\`。\n\n` +
      `许可见 \`COPYING\`（GPLv3 + 字体嵌入例外：把本字体嵌入文档不会使文档本身受 GPL 约束）。\n` +
      `复现：用 AFDKO 的 \`makeotf\` 以各目录为工作目录生成 \`<font>.otf\`；产物哈希随包记录在 manifest.json。\n`,
  );

  log("采集 zapfding AFM（pzdr.tfm 的 Corresponding Source）…");
  const zapfOut = join(SOURCES, "zapfding");
  mkdirSync(zapfOut, { recursive: true });
  const pzdrAfm = join(TL, "fonts", "afm", "adobe", "zapfding", "pzdr.afm");
  copyFileSync(pzdrAfm, join(zapfOut, "pzdr.afm"));
  writeFileSync(
    join(zapfOut, "SOURCE.md"),
    `# zapfding（pzdr.tfm）Corresponding Source\n\n` +
      `随包分发的 \`pzdr.tfm\`（TL zapfding 包，GPL 许可）由 \`pzdr.afm\` 经 dvips 的 \`afm2tfm\` 生成。\n` +
      `本目录附 AFM（度量源数据，取自 TeX Live 2026 \`fonts/afm/adobe/zapfding/pzdr.afm\`）。\n\n` +
      `- 生成命令：\`afm2tfm pzdr.afm -v pzdr.vpl -o pzdr.tfm\`（dvips 构建链，参数以 TL 2024-03-12 的 zapfding 包为准）\n` +
      `- 生成器（GPL）源码：https://github.com/TeX-Live/texlive-source 的 \`texk/dvips/\`（TeX Live 2024 分支）\n` +
      `- 注意：\`pzdr.tfm\` 只含 TFM 度量，不含字体轮廓；ZapfDingbats 轮廓由 PDF 阅读器/系统字体提供。\n`,
  );
  const sources = {
    note: "GPL/LGPL 组件的 Corresponding Source（随安装包）。字体二进制 ↔ 源码映射见下。",
    fonts: [
      ...fontSources.map((f) => ({ ...f, package: "fandol", license: "GPL-3.0-or-later WITH font-exception", sourceRoot: rel(fandolOut) })),
      {
        binary: "pzdr.tfm",
        package: "zapfding",
        license: "GPL (TL zapfding)",
        sourceDir: rel(zapfOut),
        files: [{ name: "pzdr.afm", bytes: statSync(join(zapfOut, "pzdr.afm")).size }],
        buildTool: "dvips afm2tfm（GPL）",
      },
    ],
    selfSourced: [
      { package: "cjk", files: ["CJKfntef.sty"], note: "LaTeX 源文件即 preferred form（TL source/latex/cjk 有对应 dtx），随包文件本身可修改" },
      { package: "cslatex", files: ["fonttext.cfg"], note: "配置数据文件；TL 2024-03-12 src cslatex.dtx 可再生成（上游 CTAN systems/cslatex）" },
      { package: "dvipdfmx", files: ["ckx.map"], note: "map 数据文件；生成器 dvipdfmx 源码见 https://github.com/TeX-Live/texlive-source texk/dvipdfmx（GPL）" },
      { package: "hyphen-hungarian", files: ["hyph-hu.tex", "loadhyph-hu.tex"], note: "patterns 文本即对应源码（hyph-utf8，GPL）" },
      { package: "hyphen-serbian", files: ["hyph-sh-cyrl.tex", "hyph-sh-latn.tex", "loadhyph-sr-cyrl.tex", "loadhyph-sr-latn.tex"], note: "patterns 文本即对应源码（GPL）" },
      { package: "hyphen-italian", files: ["hyph-it.tex", "hyph-quote-it.tex", "loadhyph-it.tex"], note: "patterns 文本即对应源码（LGPL）" },
    ],
    totalBytes: walk(SOURCES).reduce((s, f) => s + statSync(join(SOURCES, f)).size, 0),
  };
  writeJson(join(DATA, "sources.json"), sources);
  return fontSources;
}

export function collectLicenseTexts() {
  // ---- 7) 规范许可证文本（canonical，供 NOTICE 引用）
  const licenseTexts = [
    { id: "MIT-Tectonic", from: join(ROOT, "test_file", "tectonic-src", "LICENSE"), to: "mit-tectonic.txt", note: "Tectonic 项目 MIT 全文" },
    { id: "LPPL-1.3c", from: join(TL, "doc", "latex", "base", "lppl.txt"), to: "lppl-1.3c.txt", note: "LPPL 1.3c 2008-05-04" },
    { id: "GPL-2.0", from: join(TL, "doc", "latex", "beamer", "licenses", "gpl-2.0.txt"), to: "gpl-2.0.txt", note: "GPLv2 全文" },
    { id: "GPL-3.0", from: join(TL, "doc", "fonts", "aesupp", "gpl-3.0.txt"), to: "gpl-3.0.txt", note: "GPLv3 全文" },
    { id: "LGPL-2.1", from: join(TL, "doc", "latex", "songbook", "LesserGPL.txt"), to: "lgpl-2.1.txt", note: "LGPL 2.1 全文" },
    { id: "GFL-1.0", from: join(TL, "doc", "fonts", "lm", "GUST-FONT-LICENSE.TXT"), to: "gfl-1.0.txt", note: "GUST Font License 1.0（= LPPL1.3c + 改名请求）" },
    { id: "OFL-1.1", from: join(TL, "doc", "fonts", "amsfonts", "OFL.txt"), to: "ofl-1.1.txt", note: "SIL OFL 1.1 + AMS Reserved Font Names（随包 OFL 内容为 amsfonts）" },
    { id: "GFDL-1.3", from: join(TL, "doc", "latex", "beamer", "licenses", "fdl.txt"), to: "gfdl-1.3.txt", note: "GNU FDL 1.3（beamer/pgf 文档部分）" },
    { id: "GPL-3.0-Fandol", from: join(FANDOL_SRC, "COPYING"), to: "gpl-3.0-fandol.txt", note: "GPLv3 全文 + Fandol 字体嵌入例外（Fandol COPYING 原文）" },
    { id: "MPL-2.0", from: findRegistryLicenseText("Mozilla Public License Version 2.0"), to: "mpl-2.0.txt", note: "MPL 2.0 全文（取自 cargo registry 中 MPL-2.0 crate 的许可文件，去重后）" },
    {
      id: "Knuth-TeX-fonts",
      from: join(TL, "fonts", "source", "public", "cm", "cmbase.mf"),
      to: "knuth-tex-fonts.txt",
      note: "Knuth TeX/CM 字体许可声明（逐字取自 TL 的 CM 源文件 cmbase.mf 文件头；Knuth 许可的实质就是「未改名不得修改」的短声明 + 允许未修改分发）",
      // 只抽文件头的许可声明，不把 29KB 的 METAFONT 源码当许可文本
      extract: (text) =>
        text
          .split("\n")
          .filter((l) => /MUST NOT BE MODIFIED|OFFICIAL COMPUTER MODERN SOURCE/.test(l))
          .join("\n") +
        "\n\n（以上为 Computer Modern / TeX 字体许可声明原文，摘自 TeX Live 2026 " +
        "fonts/source/public/cm/cmbase.mf 文件头。该许可要求：可以复制与分发**未修改**的文件；" +
        "修改后必须更改文件名。完整上游发布见 CTAN systems/knuth（https://ctan.org/pkg/knuth）。" +
        "本安装包内的 CM 字体文件（cmr*.pfb/tfm、cmmi*、cmsy*、cmex* 等）未做任何修改。）\n",
    },
  ];
  mkdirSync(LICENSES, { recursive: true });
  for (const t of licenseTexts) {
    if (!t.from) throw new Error(`缺许可文本来源：${t.id}`);
    if (!existsSync(t.from)) throw new Error(`缺许可文本：${t.from}`);
    if (t.extract) {
      writeFileSync(join(LICENSES, t.to), t.extract(readFileSync(t.from, "utf8")));
    } else {
      copyFileSync(t.from, join(LICENSES, t.to));
    }
  }
  writeJson(join(DATA, "license-texts.json"), {
    note: "规范许可证全文（canonical）。Rust crate 的逐 crate 许可文本去重存 LICENSES/rust/，C 依赖见 LICENSES/c-deps/。",
    texts: licenseTexts.map((t) => ({
      id: t.id,
      file: t.from ? rel(join(LICENSES, t.to)) : null,
      note: t.note,
      sha256: t.from ? sha256(readFileSync(join(LICENSES, t.to))) : null,
    })),
  });
}

function firstExisting(...ps) {
  return ps.find((p) => p && existsSync(p)) ?? null;
}

/** 在 cargo registry 的 crate 源码里找含指定许可正文的文件（用于 MPL/Unicode/CDLA 等规范全文）。 */
function findRegistryLicenseText(needle) {
  const srcRoot = join(process.env.USERPROFILE ?? process.env.HOME ?? "", ".cargo", "registry", "src");
  if (!existsSync(srcRoot)) return null;
  for (const reg of readdirSync(srcRoot)) {
    const regDir = join(srcRoot, reg);
    let crates = [];
    try {
      crates = readdirSync(regDir);
    } catch {
      continue;
    }
    for (const crate of crates.slice(0, 4000)) {
      const dir = join(regDir, crate);
      let entries = [];
      try {
        entries = readdirSync(dir);
      } catch {
        continue;
      }
      for (const f of entries) {
        if (!/^(LICEN[CS]E|COPYING)/i.test(f)) continue;
        const p = join(dir, f);
        try {
          if (statSync(p).isFile() && readFileSync(p, "utf8").includes(needle)) return p;
        } catch {
          /* 跳过二进制/不可读 */
        }
      }
    }
  }
  return null;
}
