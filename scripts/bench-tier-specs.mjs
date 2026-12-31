// 基准工程六档构造（档位规格：class/editTarget/files；模块拆分：自 gen-bench-projects.mjs 逐字外移）。
//
// 确定性伪随机 + 固定文案 ⇒ 每次生成的各档内容逐字节一致，测量才可回归。
// 落盘（writeTier/writeExternalTier）与 manifest 逻辑仍留在 gen-bench-projects.mjs。

/** 确定性伪随机（线性同余）：保证每次生成的内容逐字节一致，测量才可回归。 */
function makeRng(seed) {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 0x100000000;
  };
}

/** 中文/英文填充句（可复现：由 rng 选词，不用 Date/Math.random）。 */
const CN_WORDS = ["排版", "编译", "文档", "章节", "公式", "参考文献", "图表", "结论", "方法", "实验", "分析", "讨论"];
const EN_WORDS = ["typesetting", "compilation", "document", "section", "formula", "reference", "figure", "conclusion", "method", "experiment"];

function filler(rng, words, count) {
  const out = [];
  for (let i = 0; i < count; i++) out.push(words[Math.floor(rng() * words.length)]);
  return out.join("");
}

/** 生成一段中文段落（约 lines 行）。 */
function cnParagraphs(rng, lines) {
  const out = [];
  for (let i = 0; i < lines; i++) out.push(filler(rng, CN_WORDS, 28) + "。");
  return out.join("\n\n");
}

/** 生成一段英文段落。 */
function enParagraphs(rng, lines) {
  const out = [];
  for (let i = 0; i < lines; i++) out.push(filler(rng, EN_WORDS, 10) + " " + filler(rng, EN_WORDS, 10) + ".");
  return out.join("\n\n");
}

function tikzFigure(name) {
  return String.raw`\begin{figure}[htbp]
\centering
\begin{tikzpicture}[scale=0.9]
  \draw[thick] (0,0) -- (3,0) -- (3,2) -- (0,2) -- cycle;
  \draw[thick] (1,0.4) -- (1,1.6) -- (2,1.6) -- (2,0.4) -- cycle;
  \foreach \x in {0.5,1.5,2.5} { \draw (\x,2) -- (\x,2.4); }
  \node at (1.5,-0.4) {${name}};
\end{tikzpicture}
\caption{Benchmark figure ${name}}
\end{figure}`;
}

// ---------------------------------------------------------------- 各档构造

const TIERS = {};

TIERS.tiny = {
  class: "small",
  editTarget: "main.tex",
  files: {
    "main.tex": String.raw`\documentclass{article}
\begin{document}
\section{Tiny}
Hello Latteset benchmark.
\end{document}
`,
  },
};

TIERS["small-article"] = () => {
  const rng = makeRng(1001);
  const body = [1, 2, 3].map((i) => String.raw`\section{Section ${i}}
${enParagraphs(rng, 4)}

${i === 2 ? tikzFigure(i) : ""}`).join("\n\n");
  return {
    class: "small",
    editTarget: "main.tex",
    files: {
      "main.tex": String.raw`\documentclass{article}
\usepackage{graphicx}
\usepackage{tikz}
\usepackage{booktabs}
\begin{document}
\title{Benchmark: journal-style article}
\author{Latteset}
\maketitle
\begin{abstract}
${enParagraphs(rng, 2)}
\end{abstract}
\tableofcontents
${body}

\begin{table}[htbp]
\centering
\begin{tabular}{lrrr}
\toprule
Item & A & B & C \\
\midrule
${Array.from({ length: 12 }, (_, i) => `row${i} & ${i} & ${i * 2} & ${i * 3} \\\\`).join("\n")}
\bottomrule
\end{tabular}
\caption{Benchmark table}
\end{table}

As shown in~\cite{knuth1984} and~\cite{lamport1994}, ${enParagraphs(rng, 3)}

\bibliographystyle{plain}
\bibliography{refs}
\end{document}
`,
      "refs.bib": String.raw`@book{knuth1984, author={Donald E. Knuth}, title={The TeXbook}, year={1984}, publisher={Addison-Wesley}}
@book{lamport1994, author={Leslie Lamport}, title={LaTeX: A Document Preparation System}, year={1994}, publisher={Addison-Wesley}}
`,
    },
  };
};

TIERS.multifile = () => {
  const rng = makeRng(2002);
  const N = 20;
  const files = {
    "main.tex": String.raw`\documentclass[UTF8]{ctexbook}
\usepackage{tikz}
\title{多文件基准工程}
\author{Latteset}
\begin{document}
\maketitle
\tableofcontents
${Array.from({ length: N }, (_, i) => String.raw`\include{chapters/ch${String(i + 1).padStart(2, "0")}}`).join("\n")}
\end{document}
`,
  };
  for (let i = 1; i <= N; i++) {
    const id = String(i).padStart(2, "0");
    files[`chapters/ch${id}.tex`] = String.raw`\chapter{第 ${i} 章 基准章节}
${cnParagraphs(rng, 6)}

\section{小节 ${i}.1}
${cnParagraphs(rng, 6)}

\section{小节 ${i}.2}
${cnParagraphs(rng, 6)}
`;
  }
  return { class: "small", editTarget: "chapters/ch03.tex", files };
};

TIERS.graphics = () => {
  const rng = makeRng(3003);
  const figs = Array.from({ length: 30 }, (_, i) => tikzFigure(i + 1)).join("\n\n");
  const table = String.raw`\begin{table}[htbp]
\centering
\begin{tabular}{lrrrrrr}
\hline
${Array.from({ length: 60 }, (_, i) => `r${i} & ${i} & ${i + 1} & ${i + 2} & ${i + 3} & ${i + 4} & ${i + 5} \\\\`).join("\n")}
\hline
\end{tabular}
\caption{Long benchmark table}
\end{table}`;
  return {
    class: "large",
    editTarget: "main.tex",
    files: {
      "main.tex": String.raw`\documentclass{article}
\usepackage{tikz}
\usepackage{booktabs}
\begin{document}
\section{Graphics-heavy benchmark}
${enParagraphs(rng, 5)}

${figs}

${table}

${enParagraphs(rng, 5)}
\end{document}
`,
    },
  };
};

TIERS.large = () => {
  const rng = makeRng(4004);
  const N = 120; // 每节约 2.5 页 → 约 300 页
  const body = Array.from({ length: N }, (_, i) => String.raw`\section{Section ${i + 1}}
${enParagraphs(rng, 22)}`).join("\n\n");
  return {
    class: "large",
    editTarget: "main.tex",
    files: {
      "main.tex": String.raw`\documentclass{article}
\begin{document}
\tableofcontents
${body}
\end{document}
`,
    },
  };
};

TIERS.thesis = () => {
  const rng = makeRng(5005);
  const N = 8;
  const files = {
    "main.tex": String.raw`\documentclass[UTF8,oneside]{ctexbook}
\usepackage{amsmath,amssymb}
\usepackage{tikz}
\title{学位论文基准（合成）}
\author{Latteset}
\begin{document}
\maketitle
\frontmatter
\tableofcontents
\mainmatter
${Array.from({ length: N }, (_, i) => String.raw`\include{chapters/ch${String(i + 1).padStart(2, "0")}}`).join("\n")}
\backmatter
\bibliographystyle{plain}
\bibliography{refs}
\end{document}
`,
    "refs.bib": Array.from({ length: 30 }, (_, i) => `@article{ref${i}, author={Author ${i}}, title={Title ${i}}, journal={J}, year={20${String(i).padStart(2, "0")}}}`).join("\n"),
  };
  for (let i = 1; i <= N; i++) {
    const id = String(i).padStart(2, "0"); // 补零：与 editTarget `chapters/ch03.tex` 对齐
    files[`chapters/ch${id}.tex`] = String.raw`\chapter{第 ${i} 章 研究内容}
${cnParagraphs(rng, 8)}

\section{方法}
${cnParagraphs(rng, 8)}

\begin{equation}
E = mc^2 + \sum_{k=1}^{n} \frac{\alpha_k}{\beta_k}
\end{equation}

\section{实验}
${cnParagraphs(rng, 8)}
本文引用~\cite{ref${i}} 与~\cite{ref${(i % 30) + 1}}。

${tikzFigure(i)}
`;
  }
  return { class: "large", editTarget: "chapters/ch03.tex", files };
};

export { TIERS };
