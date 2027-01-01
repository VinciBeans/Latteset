#!/usr/bin/env node
// 静态代码规模核查（只读、不重构）：
//   · 单个函数 ≤ 100 行
//   · 单个模块（源文件）≤ 300 行
// 存在违规 ⇒ 退出码 1；全部达标 ⇒ 退出码 0。本脚本只度量、不改任何源码。
//
// ── 度量口径 ─────────────────────────────────────────────────────────────
// · 模块 = 一个源文件（.rs/.ts/.vue/.mjs/.js/.cjs）的物理行数（去掉结尾空行）。
// · 函数 = 具名函数/方法声明的行数（声明行 → 函数体闭合花括号行）：
//     - Rust：`fn`（含 pub/async/unsafe/extern/const 等修饰、含 impl/trait 内方法）
//     - JS/TS/Vue：`function`/`async function`、`const x = (...) =>`、对象/类方法 shorthand
//   匿名闭包、内联回调（如 `computed(() => {...})` 里的箭头、`|x| {...}`）不计——它们不是
//   「单个函数」声明，且通常很短。trait 无体声明（`fn foo();`）与表达式体箭头按签名行计。
// · 花括号计数做了 **字符串 / 行注释 / 块注释 / 字符字面量 / Rust 原始字符串** 感知。
//   这是硬需求：朴素计数会被字面量里的花括号带偏——例如 math.rs 的 `math_at` 体内有
//   `'}'` 字符字面量，朴素计数会把它从真实的 110 行误判成一路数到文件尾的 378 行。
//
// ── 排除范围（可在 EXCLUDE_* 常量处调整）─────────────────────────────────
//   构建产物：node_modules / target / dist / build / .git / .vscode / coverage
//   测试：__tests__/、tests/、tests.rs、*_tests.rs、*.spec.ts、*.test.ts、integration_tests.rs、
//         testutil.rs；Rust 文件内联的 #[cfg(test)] 模块 / #[test] 函数
//   生成代码：bindings.ts（tauri-specta 自动生）、*.d.ts、文件头含「自动生成，勿手改」/
//             「AUTO-GENERATED … DO NOT EDIT」标记的生成语料
//   示例：crates/*/examples/（bench/probe 工具，非产品代码）
//   本度量脚本自身（未跟踪的本地工具，非产品代码）不计入
//
// 用法：node scripts/check-code-limits.mjs
import { readFileSync } from "node:fs";
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(fileURLToPath(new URL(".", import.meta.url)), "..");
const FN_LIMIT = 100;
const MOD_LIMIT = 300;
const SELF_SCRIPT = "scripts/check-code-limits.mjs";

const CODE_EXTS = new Set([".rs", ".ts", ".vue", ".mjs", ".js", ".cjs"]);
const SKIP_DIRS = new Set(["node_modules", "target", "dist", "build", ".git", ".vscode", "coverage", "__snapshots__"]);
// 测试/生成/示例判定（路径片段或文件名）
const isTestPath = (rel) =>
  rel.split("/").some((s) => s === "__tests__" || s === "tests") ||
  /_tests\.rs$/.test(rel) ||
  /(^|\/)tests\.rs$/.test(rel) ||
  /\.(spec|test)\.ts$/.test(rel) ||
  /(^|\/)integration_tests\.rs$/.test(rel) ||
  /(^|\/)testutil\.rs$/.test(rel);
const isGenerated = (rel) => /(^|\/)bindings\.ts$/.test(rel) || /\.d\.ts$/.test(rel);
const GENERATED_MARKERS = [/自动生成[，,]\s*勿手改/, /AUTO-GENERATED[^\n]*DO NOT EDIT/i];
const isGeneratedContent = (content) => {
  const head = content.slice(0, 2000);
  return GENERATED_MARKERS.some((re) => re.test(head));
};
const isExample = (rel) => /(^|\/)examples\//.test(rel);

// ── 源文件收集 ────────────────────────────────────────────────────────────
function collectFiles(dir, acc) {
  for (const ent of readdirSync(dir, { withFileTypes: true })) {
    if (ent.isDirectory()) {
      if (SKIP_DIRS.has(ent.name)) continue;
      collectFiles(join(dir, ent.name), acc);
    } else if (CODE_EXTS.has(extname(ent.name))) {
      const abs = join(dir, ent.name);
      const rel = abs.slice(ROOT.length + 1);
      if (rel === SELF_SCRIPT || isTestPath(rel) || isGenerated(rel) || isExample(rel)) continue;
      acc.push({ abs, rel });
    }
  }
  return acc;
}
function extname(p) { const i = p.lastIndexOf("."); return i < 0 ? "" : p.slice(i); }

// ── 字符串/注释感知的「掩码」：把字符串/注释/字符字面量内容换成空格，保留换行与真实代码花括号 ──
// 返回与输入等长（换行位置一致）的掩码串。
function maskCode(src, lang) {
  const n = src.length;
  const out = new Array(n);
  let i = 0;
  let mode = "code"; // code | block | str-dq | str-sq | str-tmpl | raw
  let rawHash = 0;
  const ident = (ch) => ch !== undefined && /[A-Za-z0-9_]/.test(ch);
  while (i < n) {
    const c = src[i];
    const nx = src[i + 1];
    if (mode === "block") {
      if (c === "*" && nx === "/") { out[i] = " "; out[i + 1] = " "; i += 2; mode = "code"; continue; }
      out[i] = c === "\n" ? "\n" : " "; i += 1; continue;
    }
    if (mode === "str-dq" || mode === "str-sq" || mode === "str-tmpl") {
      const q = mode === "str-dq" ? '"' : mode === "str-sq" ? "'" : "`";
      // 转义：普通 \X 掩两字符；但「行尾 \ + 换行」是字符串续行（Rust/JS 都合法，本仓中文文案
      // 常跨行这么写），换行是源文件里真实的行 break，必须保留，否则行号错位、函数跨度算偏。
      if (c === "\\") { out[i] = " "; out[i + 1] = nx === "\n" ? "\n" : " "; i += 2; continue; }
      if (c === q) { mode = "code"; out[i] = " "; i += 1; continue; }
      // 普通字符串不应跨行；模板可跨行。遇到换行：模板保持，普通串收尾。
      if (c === "\n") { if (mode !== "str-tmpl") mode = "code"; out[i] = "\n"; i += 1; continue; }
      out[i] = " "; i += 1; continue;
    }
    if (mode === "raw") {
      if (c === '"') {
        let h = 0; while (src[i + 1 + h] === "#" && h < rawHash) h += 1;
        if (h === rawHash) { for (let k = 0; k <= rawHash; k++) out[i + k] = " "; i += 1 + rawHash; mode = "code"; continue; }
      }
      out[i] = c === "\n" ? "\n" : " "; i += 1; continue;
    }
    // mode === "code"
    if (c === "/" && nx === "/") { while (i < n && src[i] !== "\n") { out[i] = " "; i += 1; } continue; }
    if (c === "/" && nx === "*") { mode = "block"; out[i] = " "; out[i + 1] = " "; i += 2; continue; }
    if (c === '"') { mode = "str-dq"; out[i] = " "; i += 1; continue; }
    if (c === "`") { mode = "str-tmpl"; out[i] = " "; i += 1; continue; }
    if (c === "'") {
      if (lang === "rust") {
        if (nx === "\\") {
          // 转义字符字面量：'\n' '\'' '\x41' '\u{...}'
          let j = i + 2; // 跳过 ' 与 \，落在转义类型字符（x / u / 简单转义字符）
          if (src[j] === "x") { j += 3; } // \xNN：x + 2 位十六进制
          else if (src[j] === "u") { j += 1; while (j < n && src[j] !== "}") j += 1; j += 1; } // \u{…}：过 {…}
          else { j += 1; } // 简单转义（\n \t \' \\ 等）：过该字符，落在闭合引号
          if (src[j] === "'") j += 1; // 闭合引号
          for (let k = i; k < j; k++) out[k] = " ";
          i = j; continue;
        }
        if (src[i + 2] === "'") { out[i] = " "; out[i + 1] = " "; out[i + 2] = " "; i += 3; continue; } // 'X'
        out[i] = "'"; i += 1; continue; // 生命周期 'a / 'static：按普通代码字符
      }
      mode = "str-sq"; out[i] = " "; i += 1; continue; // JS/TS 单引号串
    }
    if (lang === "rust" && c === "r" && !ident(src[i - 1]) && (nx === "#" || nx === '"')) {
      let h = 0; while (src[i + 1 + h] === "#") h += 1;
      if (src[i + 1 + h] === '"') {
        mode = "raw"; rawHash = h;
        for (let k = 0; k <= 1 + h; k++) out[i + k] = " ";
        i += 1 + h + 1; continue;
      }
    }
    out[i] = c; i += 1;
  }
  return out.join("");
}

// ── 在掩码文本上找具名函数声明并算出行数跨度 ────────────────────────────────
const RE_RUST_FN = /^\s*(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+(?:"[^"]*"\s+)?)?fn\s+([A-Za-z_][A-Za-z0-9_]*)/;
const RE_JS_FN = /^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][A-Za-z0-9_$]*)/;
const RE_JS_ARROW = /^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*(?:async\s+)?(?:\([^()]*\)|[A-Za-z_$][A-Za-z0-9_$]*)\s*=>/;
const RE_METHOD = /^\s*(?:public\s+|private\s+|protected\s+|static\s+|async\s+|get\s+|set\s+)*([A-Za-z_$][A-Za-z0-9_$]*)\s*\([^()]*\)\s*\{\s*$/;
const CTRL_KW = new Set(["if", "for", "while", "switch", "catch", "with", "do", "else", "try", "finally", "function", "return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "await", "yield"]);

// ── Rust 内联测试区域（#[cfg(test)] 修饰的 mod/impl/fn，或 #[test] 属性函数）──────
const RE_CFG_TEST = /^\s*#\[\s*cfg\s*\(\s*test\s*\)\s*\]/;
const RE_TEST_ATTR = /^\s*#\[\s*(?:[A-Za-z_][A-Za-z0-9_]*::)*test\b[^\]]*\]/;

// 返回被排除的测试区域行区间（0-based，闭区间）。
function rustTestRanges(maskedLines) {
  const ranges = [];
  const n = maskedLines.length;
  const isAttr = (s) => /^\s*#\[/.test(s);
  const nextDecl = (start) => {
    let j = start;
    while (j < n && (maskedLines[j].trim() === "" || isAttr(maskedLines[j]))) j += 1;
    return j;
  };
  const declRange = (start) => {
    let depth = 0, opened = false;
    for (let k = start; k < n; k++) {
      const ml = maskedLines[k];
      for (let c = 0; c < ml.length; c++) {
        const ch = ml[c];
        if (ch === "{") { depth += 1; opened = true; }
        else if (ch === "}") { depth -= 1; }
        else if (ch === ";" && depth === 0 && !opened) return [start, k];
      }
      if (opened && depth <= 0) return [start, k];
    }
    return [start, n - 1];
  };
  for (let i = 0; i < n; i++) {
    if (RE_CFG_TEST.test(maskedLines[i]) || RE_TEST_ATTR.test(maskedLines[i])) {
      const j = nextDecl(i + 1);
      if (j < n) ranges.push(declRange(j));
    }
  }
  return ranges;
}

function detectFunctions(maskedLines, lang, lineOffset) {
  const fns = [];
  const n = maskedLines.length;
  const testRanges = lang === "rust" ? rustTestRanges(maskedLines) : [];
  let i = 0;
  while (i < n) {
    const inTest = testRanges.find(([a, b]) => i >= a && i <= b);
    if (inTest) { i = inTest[1] + 1; continue; }
    const line = maskedLines[i];
    let name = null;
    if (lang === "rust") {
      const m = line.match(RE_RUST_FN); if (m) name = m[1];
    } else {
      let m = line.match(RE_JS_FN); if (m) name = m[1];
      if (!name) { m = line.match(RE_JS_ARROW); if (m) name = m[1]; }
      if (!name) {
        m = line.match(RE_METHOD);
        if (m && !CTRL_KW.has(m[1])) name = m[1];
      }
    }
    if (!name) { i += 1; continue; }
    // 从声明行起算函数体跨度：跟踪花括号深度；深度 0 处先遇 `;` ⇒ 无体声明/表达式体；
    // 先遇 `{` ⇒ 体开启，直到深度归零。
    let depth = 0, end = i, opened = false, stopped = false;
    for (let j = i; j < n; j++) {
      const ml = maskedLines[j];
      for (let k = 0; k < ml.length; k++) {
        const ch = ml[k];
        if (ch === "{") { depth += 1; opened = true; }
        else if (ch === "}") { depth -= 1; }
        else if (ch === ";" && depth === 0 && !opened) { end = j; stopped = true; break; } // 签名收尾
      }
      if (stopped) break;
      if (opened && depth <= 0) { end = j; break; }
      end = j;
    }
    fns.push({ name, start: lineOffset + i + 1, end: lineOffset + end + 1, lines: end - i + 1 });
    i = end + 1; // 跳过整个函数体（嵌套函数归外层）
  }
  return fns;
}

// ── 单文件分析 ────────────────────────────────────────────────────────────
function analyze(rel, content) {
  const ext = extname(rel);
  const rawLines = content.split(/\r?\n/);
  if (rawLines.length && rawLines[rawLines.length - 1] === "") rawLines.pop();
  const moduleLines = rawLines.length;
  const lang = ext === ".rs" ? "rust" : "js";
  const fns = [];

  if (ext === ".vue") {
    // 仅分析 <script> 块；模块行数仍按整文件。
    const re = /<script\b[^>]*>([\s\S]*?)<\/script>/g;
    let m;
    while ((m = re.exec(content)) !== null) {
      const contentStart = m.index + m[0].indexOf(">") + 1;
      const startLine = content.slice(0, contentStart).split("\n").length; // 1-based
      const masked = maskCode(m[1], "js").split("\n");
      fns.push(...detectFunctions(masked, "js", startLine - 1));
    }
  } else {
    const masked = maskCode(content, lang).split("\n");
    fns.push(...detectFunctions(masked, lang, 0));
  }
  return { rel, moduleLines, fns };
}

// ── 调试：打印某文件掩码后的指定行段（维护/排错用）─────────────────────────
{
  const di = process.argv.indexOf("--debug-file");
  if (di >= 0) {
    const rel = process.argv[di + 1];
    const content = readFileSync(join(ROOT, rel), "utf8");
    const ext = extname(rel);
    const lang = ext === ".rs" ? "rust" : "js";
    let src = content, offset = 0;
    if (ext === ".vue") {
      const m = /<script\b[^>]*>([\s\S]*?)<\/script>/.exec(content);
      if (m) { offset = content.slice(0, m.index + m[0].indexOf(">") + 1).split("\n").length - 1; src = m[1]; }
    }
    const masked = maskCode(src, lang).split("\n");
    const rs = process.argv.indexOf("--debug-range");
    const [a, b] = rs >= 0 ? process.argv[rs + 1].split("-").map(Number) : [1, masked.length];
    for (let j = a; j <= Math.min(b, masked.length); j++) {
      console.log(String(offset + j).padStart(5) + "| " + masked[j - 1]);
    }
    process.exit(0);
  }
}

// ── 自检：maskCode 必须保持换行数不变（否则行号错位、函数跨度算偏）──────────
if (process.argv.includes("--verify")) {
  const files = collectFiles(ROOT, []);
  let bad = 0;
  for (const { abs, rel } of files) {
    const content = readFileSync(abs, "utf8");
    const ext = extname(rel);
    const lang = ext === ".rs" ? "rust" : "js";
    let src = content;
    if (ext === ".vue") {
      const blocks = [...content.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)].map((m) => m[1]);
      src = blocks.join("\n");
    }
    const inNl = (src.match(/\n/g) || []).length;
    const outNl = (maskCode(src, lang).match(/\n/g) || []).length;
    if (inNl !== outNl) { bad += 1; console.log("  换行丢失：" + rel + " 入 " + inNl + " 出 " + outNl); }
  }
  console.log(bad === 0 ? "[verify] 全部 " + files.length + " 个文件掩码换行数一致 ✓" : "[verify] " + bad + " 个文件换行丢失 ✗");
  process.exit(bad === 0 ? 0 : 1);
}

// ── 主流程 ────────────────────────────────────────────────────────────────
const files = collectFiles(ROOT, []);
const modViolations = [];
const fnViolations = [];
let scanned = 0;
for (const { abs, rel } of files) {
  const content = readFileSync(abs, "utf8");
  if (isGeneratedContent(content)) continue;
  scanned += 1;
  const { moduleLines, fns } = analyze(rel, content);
  if (moduleLines > MOD_LIMIT) modViolations.push({ rel, lines: moduleLines });
  for (const f of fns) if (f.lines > FN_LIMIT) fnViolations.push({ ...f, rel });
}

modViolations.sort((a, b) => b.lines - a.lines);
fnViolations.sort((a, b) => b.lines - a.lines);

const pad = (s, w) => String(s).padStart(w);
console.log("=== 静态代码规模核查（函数 ≤ " + FN_LIMIT + " 行，模块 ≤ " + MOD_LIMIT + " 行）===");
console.log("扫描目录：crates/ src-tauri/ src/ scripts/（排除测试/生成/示例/构建产物）");
console.log("扫描源文件数：" + scanned);
console.log("");

console.log("【模块超限 > " + MOD_LIMIT + " 行】共 " + modViolations.length + " 个");
for (const v of modViolations) console.log("  " + pad(v.lines, 5) + "  " + v.rel);
console.log("");

console.log("【函数超限 > " + FN_LIMIT + " 行】共 " + fnViolations.length + " 个");
for (const v of fnViolations) console.log("  " + pad(v.lines, 5) + "  " + v.rel + ":" + v.start + "-" + v.end + "  " + v.name);
console.log("");

const total = modViolations.length + fnViolations.length;
if (total === 0) {
  console.log("结论：全部达标（0 违规）。");
  process.exit(0);
} else {
  console.log("结论：存在 " + total + " 处违规（模块 " + modViolations.length + " + 函数 " + fnViolations.length + "）。本次仅核查、未重构。");
  process.exit(1);
}
