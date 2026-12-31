// bundle 基准的夹具名单（模块拆分：自 gen-bench-bundle.mjs 逐字外移——纯数据，零路径/常量依赖）。
//
// ---------------------------------------------------------------- 夹具名单
//
// 覆盖目标（任务书验收）：六档（tiny / small-article / multifile / graphics / large / thesis）
// + beamer + biblatex/biber + bibtex + 中文默认（Fandol 四款）+ lmodern 全字号。
// 其中 `small-article` 用生成器**原版**（带 abstract：10pt 下 \small ⇒ 9pt ⇒ 需要 lmroman9），
// 不再需要 T14 早期 harness 的 fixtures/small 覆盖件。
const FIXTURES = [
  { name: "tiny", src: "test_file/projects/bench/tiny" },
  { name: "small-article", src: "test_file/projects/bench/small-article" },
  { name: "multifile", src: "test_file/projects/bench/multifile" },
  { name: "graphics", src: "test_file/projects/bench/graphics" },
  { name: "large", src: "test_file/projects/bench/large" },
  { name: "thesis", src: "test_file/projects/bench/thesis" },
  { name: "beamer", src: "test_file/projects/beamer工程" },
  { name: "biber", src: "test_file/acc/fixtures/biber工程" },
  { name: "bibtex", src: "test_file/acc/fixtures/bibtex工程" },
  { name: "chinese-fandol4", gen: "fandol4" },
  { name: "lmodern-sizes", gen: "lmodernSizes" },
];

// 生成型夹具（不依赖 test_file 里的历史夹具，保证脚本自足可复现）
const GENERATED = {
  // 中文默认路径：ctexart 默认 fontset=fandol；显式使用四款字体族 + 粗体，
  // 覆盖 FandolSong-Regular / FandolSong-Bold / FandolKai / FandolHei / FandolFang。
  fandol4: String.raw`\documentclass[UTF8]{ctexart}
\begin{document}
\section{中文字体四款}

宋体：你好，Latteset 内嵌 Tectonic 基线夹具。\par
{\heiti 黑体：覆盖 FandolHei 字形。}\par
{\kaishu 楷体：覆盖 FandolKai 字形。}\par
{\fangsong 仿宋：覆盖 FandolFang 字形。}\par
{\bfseries 宋体加粗：覆盖 FandolSong-Bold 字形。}\par

中文默认段落，含数字 123 与标点：，。！？《》——用于文本层校验。

\end{document}
`,
  // lmodern 光学字号全覆盖：article 10pt 下 \tiny…\Huge 会落到 5/6/7/8/9/10/12/17pt 的
  // lmroman* 字体；abstract 在 10pt 下用 9pt（就是 T14 早期 harness 缺失的 lmroman9）。
  lmodernSizes: String.raw`\documentclass{article}
\begin{document}
\begin{abstract}
Abstract at 9pt (small in 10pt article) --- exercises lmroman9.
\end{abstract}
\noindent{\tiny tiny 5}\par
\noindent{\scriptsize scriptsize 7}\par
\noindent{\footnotesize footnotesize 8}\par
\noindent{\small small 9}\par
\noindent{\normalsize normal 10}\par
\noindent{\large large 12}\par
\noindent{\Large Large 14}\par
\noindent{\LARGE LARGE 17}\par
\noindent{\huge huge 20}\par
\noindent{\Huge Huge 25}\par
\end{document}
`,
};

// 覆盖清单：生成后必须存在，否则算失败（验收口径的静态部分）
const REQUIRED = [
  // 六档常用
  "latex.ltx",
  "xelatex.ini",
  "article.cls",
  "book.cls",
  "pdftex.map",
  "hyperref.sty",
  "graphicx.sty",
  "booktabs.sty",
  "pgf.sty",
  "tikz.sty",
  // lmodern 全字号（小字号 9pt 是 T14 早期缺口）
  "lmroman5-regular.otf",
  "lmroman6-regular.otf",
  "lmroman7-regular.otf",
  "lmroman8-regular.otf",
  "lmroman9-regular.otf",
  "lmroman10-regular.otf",
  "lmroman12-regular.otf",
  "lmroman17-regular.otf",
  // beamer
  "beamer.cls",
  "beamerbaseframe.sty",
  "beamerbasefont.sty",
  // biblatex / biber 文档（内嵌形态不跑外部 biber，但要能载入 biblatex）
  "biblatex.sty",
  "biblatex.def",
  "blx-bibtex.def",
  "english.lbx",
  "numeric.bbx",
  "numeric.cbx",
  "biblatex.bst",
  "etoolbox.sty",
  // 中文默认（ctex + Fandol 四款）
  "ctexart.cls",
  "xeCJK.sty",
  "fontspec-xetex.sty",
  "FandolSong-Regular.otf",
  "FandolSong-Bold.otf",
  "FandolKai-Regular.otf",
  "FandolHei-Regular.otf",
  "FandolFang-Regular.otf",
];

export { FIXTURES, GENERATED, REQUIRED };
