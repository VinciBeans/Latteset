#!/usr/bin/env node
// XDV/DVI 页索引与页级差分（G2「字节偏移重同步」的可执行判据）。
//
// 用途：
//   node scripts/xdv-report.mjs <file.xdv>                     # 页索引摘要（页数/字节区间/页哈希/解析耗时）
//   node scripts/xdv-report.mjs <file.xdv> --json              # 机器可读
//   node scripts/xdv-report.mjs <file.xdv> --opcodes           # 追加 opcode 直方图与前若干 specials
//   node scripts/xdv-report.mjs <file.xdv> --truncate-at=N     # 按"前 N 字节"解析（模拟编译中被读到的半成品）
//   node scripts/xdv-report.mjs <a.xdv> --diff <b.xdv>         # 页级差分：哪些页的字节内容变了
//   node scripts/xdv-report.mjs <file.xdv> --watch=200         # 轮询增长中的文件，打印"第 N 页何时可用"
//
// 解析机制与 opcode 表见 ./xdv-parse.mjs（模块拆分：解析器逐字外移，本文件只留 CLI）。
import { readFileSync, statSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { parseXdv, payloadLength } from './xdv-parse.mjs';

/** 轮询增长中的文件：返回"每一页何时首次完整可见"。 */
async function watch(file, intervalMs, budgetMs) {
  const t0 = Date.now();
  const seen = new Map();
  const timeline = [];
  while (Date.now() - t0 < budgetMs) {
    let size = 0;
    try { size = statSync(file).size; } catch { /* 尚未创建 */ }
    if (size > 0) {
      let buf = null;
      try { buf = readFileSync(file); } catch { /* 被写者占用：本轮跳过 */ }
      if (buf) {
        const r = parseXdv(buf);
        for (const pg of r.pages) {
          if (!seen.has(pg.page)) {
            seen.set(pg.page, true);
            timeline.push({ page: pg.page, atMs: Date.now() - t0, fileBytes: buf.length });
          }
        }
      }
    }
    await new Promise((r) => setTimeout(r, intervalMs));
    // 编译结束（文件大小稳定 400ms 且已有页）→ 收尾
    if (timeline.length && Date.now() - t0 > 600) {
      const st = statSync(file);
      if (st.size === lastSize) { stableCount += 1; if (stableCount >= 3) break; } else { stableCount = 0; }
      lastSize = st.size;
    }
  }
  return timeline;
}
let lastSize = -1, stableCount = 0;

// ---------------------------------------------------------------- CLI（仅直接运行时；被 import 时只导出 parseXdv）
const isMain = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) await cli();
async function cli() {
const argv = process.argv.slice(2);
// 参数解析：`--name=value` 与 `--name value` 两种形态都接受。
// 为什么必须两种都认（2026-09 修）：文件头一度写的是 `--diff <b.xdv>`（空格），而解析只认 `--diff=`，
// 于是空格形式**静默不生效**——exit 0、没有任何差分输出，按文件头写的用例会永远绿。
// 同一条教训的另一半：**未知/多余参数一律报错退出**，不静默忽略。
const consumed = new Set();
const flag = (name, dflt = null) => {
  const eq = argv.findIndex((a) => a.startsWith(`--${name}=`));
  if (eq >= 0) { consumed.add(eq); return argv[eq].slice(name.length + 3); }
  const sp = argv.indexOf(`--${name}`);
  if (sp >= 0) {
    const next = argv[sp + 1];
    if (next === undefined || next.startsWith('--')) {
      console.error(`用法错误：--${name} 需要一个值（写成 --${name}=<值> 或 --${name} <值>）`);
      process.exit(2);
    }
    consumed.add(sp); consumed.add(sp + 1);
    return next;
  }
  return dflt;
};
const truncateAt = flag('truncate-at');
const diffWith = flag('diff');
const watchMs = flag('watch');
const budget = flag('budget', '60000');
const json = argv.includes('--json');

// 位置参数只能是**一个**输入文件；其余未识别的一律报错（不静默）
const positional = argv.filter((a, i) => !a.startsWith('--') && !consumed.has(i));
if (positional.length > 1) {
  console.error(`用法错误：只能给一个输入文件，收到 ${positional.length} 个：${positional.join(', ')}`);
  process.exit(2);
}
const file = positional[0];
if (!file) {
  console.error('用法：node scripts/xdv-report.mjs <file.xdv> [--json] [--pages] [--opcodes] [--truncate-at=N|--truncate-at N] [--diff=other.xdv|--diff other.xdv] [--watch=ms] [--budget=ms]');
  process.exit(2);
}

if (watchMs) {
  const tl = await watch(file, Number(watchMs) || 200, Number(budget));
  console.log(`页可用时间线（每 ${watchMs}ms 轮询）：`);
  for (const t of tl) console.log(`  第 ${String(t.page).padStart(3)} 页完整可见 @ ${String(t.atMs).padStart(5)}ms（文件 ${(t.fileBytes / 1048576).toFixed(2)} MB）`);
  console.log(`共 ${tl.length} 页；总预算 ${budget}ms`);
  process.exit(0);
}

let buf = readFileSync(file);
if (truncateAt) buf = buf.subarray(0, Number(truncateAt));
const r = parseXdv(buf, { opcodes: argv.includes('--opcodes') });

if (diffWith) {
  const other = parseXdv(readFileSync(diffWith));
  const n = Math.max(r.pages.length, other.pages.length);
  const changed = [];
  for (let i = 0; i < n; i++) {
    const a = r.pages[i], b = other.pages[i];
    if (!a || !b || a.hash !== b.hash) changed.push(i + 1);
  }
  const out = { file, other: diffWith, pagesA: r.pages.length, pagesB: other.pages.length, changedPages: changed, changedCount: changed.length };
  if (json) console.log(JSON.stringify(out, null, 2));
  else {
    console.log(`页级差分：A=${r.pages.length} 页 / B=${other.pages.length} 页`);
    console.log(`内容变化的页：${changed.length} 页` + (changed.length ? ` → ${changed.slice(0, 40).join(',')}${changed.length > 40 ? ' …' : ''}` : '（逐页字节完全一致）'));
  }
  process.exit(0);
}

const summary = {
  file,
  bytes: r.bytes,
  pages: r.pages.length,
  parseMs: +r.parseMs.toFixed(2),
  throughputMBps: +(r.bytes / 1048576 / (r.parseMs / 1000)).toFixed(1),
  preamble: r.preamble,
  errors: r.errors,
  pageBytes: { min: Math.min(...r.pages.map((p) => p.bytes)), max: Math.max(...r.pages.map((p) => p.bytes)), avg: Math.round(r.pages.reduce((s, p) => s + p.bytes, 0) / Math.max(1, r.pages.length)) },
};
if (json) {
  console.log(JSON.stringify({ ...summary, pagesDetail: r.pages.map(({ page, bopOffset, eopOffset, bytes, hash }) => ({ page, bopOffset, eopOffset, bytes, hash })) }, null, 2));
} else {
  console.log(`文件：${summary.file}（${(summary.bytes / 1048576).toFixed(2)} MB）`);
  console.log(`pre: version=${r.preamble?.version} num=${r.preamble?.num} den=${r.preamble?.den} mag=${r.preamble?.mag}`);
  console.log(`页数：**${summary.pages}**（页字节 min/avg/max = ${summary.pageBytes.min}/${summary.pageBytes.avg}/${summary.pageBytes.max}）`);
  console.log(`解析：${summary.parseMs}ms（${summary.throughputMBps} MB/s）${truncateAt ? `，按前 ${truncateAt} 字节` : ''}`);
  if (summary.errors.length) console.log(`异常：${summary.errors.join('; ')}`);
  if (argv.includes('--pages')) for (const p of r.pages.slice(0, 20)) console.log(`  第 ${p.page} 页 @${p.bopOffset}..${p.eopOffset}（${p.bytes}B，hash=${p.hash}）`);
  if (argv.includes('--opcodes')) {
    console.log('opcode 直方图：', JSON.stringify(r.opcodeHistogram));
    if (r.fonts?.length) for (const f of r.fonts) console.log(`  字体 #${f.id} size=${f.size} flags=0x${f.flags.toString(16)} ${f.name}`);
    if (r.specials?.length) for (const s of r.specials.slice(0, 6)) console.log(`  special: ${JSON.stringify(s)}`);
  }
}
}
