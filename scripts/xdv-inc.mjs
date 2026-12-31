#!/usr/bin/env node
// 阶段 3「增量输出解析」的原型与验证工具（索引引擎在 ./xdv-inc-index.mjs——模块拆分：逐字外移）。
//
// 用法：
//   node scripts/xdv-inc.mjs <file.xdv> --selftest          # 对拍：增量结果 vs 全量 parseXdv（追加/细粒度/回滚三种序列）
//   node scripts/xdv-inc.mjs <file.xdv> --cost[=chunkBytes] # 成本：按 flush 粒度模拟，增量累计 vs 每轮全量累计
//   node scripts/xdv-inc.mjs <file.xdv> --watch=200         # 编译期真实尾随：每轮增量 vs 每轮全量
//
// 结论见 docs/archive/research/stage3-incremental-output-parsing.md。

import { readFileSync, statSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { parseXdv } from './xdv-parse.mjs';
import { createIncXdvIndex, compare } from './xdv-inc-index.mjs';


const isMain = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) await cli();

async function cli() {
  const argv = process.argv.slice(2);
  const file = argv.find((a) => !a.startsWith('--'));
  if (!file) {
    console.error('用法：node scripts/xdv-inc.mjs <file.xdv> --selftest | --cost[=chunkBytes] | --watch=ms');
    process.exit(2);
  }
  const flag = (name, dflt = null) => {
    const hit = argv.find((a) => a.startsWith(`--${name}=`));
    return hit ? hit.slice(name.length + 3) : dflt;
  };
  const buf = readFileSync(file);
  console.log(`文件：${file}（${(buf.length / 1048576).toFixed(2)} MB）`);

  // 四个模式各自外提（逐字搬移），cli 只做 setup + 分发；每个模式内部自行 process.exit。
  if (argv.includes('--selftest')) return runSelftest(buf);
  if (argv.includes('--cost') || flag('cost')) return runCost(buf, flag);
  const watchMs = flag('watch');
  if (watchMs) return runWatch(file, flag, watchMs);
  if (argv.includes('--prefix') || flag('prefix')) return runPrefix(buf, flag);

  console.error('需要 --selftest / --cost / --prefix / --watch=ms 之一');
  process.exit(2);
}

/** 对拍：增量 vs 全量 parseXdv（一次性 / 分片 / 细粒度 / 回滚四种序列）。 */
function runSelftest(buf) {
  const cases = [];
  // ① 一次性喂全量
  cases.push(['一次性喂全量', [buf.length]]);
  // ② 按 0.5MB 分片追加（G2 实测的 flush 粒度）
  const chunk = 512 * 1024;
  cases.push([`按 ${chunk / 1024}KB 分片追加`, Array.from({ length: Math.ceil(buf.length / chunk) }, (_, i) => Math.min((i + 1) * chunk, buf.length))]);
  // ③ 细粒度 4KB 分片（最坏情况：每轮只前进一条指令）
  const fine = 4096;
  cases.push([`按 ${fine / 1024}KB 细粒度追加`, Array.from({ length: Math.ceil(buf.length / fine) }, (_, i) => Math.min((i + 1) * fine, buf.length))]);
  // ④ 回滚：长到 60% → 截断回 30% → 再长到 60%（模拟"编译中途重写缓冲区"）
  const p60 = Math.floor(buf.length * 0.6), p30 = Math.floor(buf.length * 0.3);
  cases.push(['回滚（60% → 30% → 60%）', [p30, p60, ...Array.from({ length: Math.ceil((buf.length - p60) / chunk) }, (_, i) => Math.min(p60 + (i + 1) * chunk, buf.length))]]);

  let allOk = true;
  for (const [name, steps] of cases) {
    const inc = createIncXdvIndex();
    let last = { ok: true };
    for (const len of steps) {
      inc.update(buf.subarray(0, len));
      last = compare(buf.subarray(0, len), inc);
      if (!last.ok) break;
    }
    // 末态必须与"完整文件的全量解析"一致
    const fin = compare(buf, inc);
    const ok = last.ok && fin.ok;
    allOk &&= ok;
    const st = inc.stats();
    console.log(
      `  ${ok ? '✅' : '❌'} ${name}：${steps.length} 轮 → ${fin.ok ? `${fin.pages} 页一致` : fin.why}；累计扫描 ${(st.scannedBytes / 1048576).toFixed(2)} MB / 耗时 ${st.totalMs.toFixed(1)}ms`
    );
    if (!ok) console.log(`     中间步骤失败：${last.ok ? fin.why : last.why}`);
  }
  process.exit(allOk ? 0 : 1);
}

/** 成本：按 flush 粒度模拟，增量累计 vs 每轮全量累计。 */
function runCost(buf, flag) {
  const chunk = Number(flag('cost', String(512 * 1024))) || 512 * 1024;
  const steps = Array.from({ length: Math.ceil(buf.length / chunk) }, (_, i) => Math.min((i + 1) * chunk, buf.length));
  const inc = createIncXdvIndex();
  let incMs = 0;
  for (const len of steps) incMs += inc.update(buf.subarray(0, len)).ms;
  // 对照：每轮全量解析（现状 watch 的做法）
  let fullMs = 0;
  for (const len of steps) fullMs += parseXdv(buf.subarray(0, len)).parseMs;
  const st = inc.stats();
  const r = parseXdv(buf);
  console.log(`\n模拟 ${steps.length} 轮 flush（每轮 +${(chunk / 1024).toFixed(0)}KB，与 G2 实测的 ~0.5MB/110ms 同粒度）：`);
  console.log(`  增量索引：累计扫描 ${(st.scannedBytes / 1048576).toFixed(2)} MB / 累计 ${incMs.toFixed(2)}ms（每轮 ${(incMs / steps.length).toFixed(3)}ms）`);
  console.log(`  每轮全量：累计重扫 ${(steps.reduce((a, l) => a + l, 0) / 1048576).toFixed(2)} MB / 累计 ${fullMs.toFixed(2)}ms（每轮 ${(fullMs / steps.length).toFixed(3)}ms）`);
  console.log(`  → 增量扫描字节数 / 全量 = ${(st.scannedBytes / steps.reduce((a, l) => a + l, 0)).toFixed(3)}；耗时比 = ${(incMs / fullMs).toFixed(3)}`);
  console.log(`  单次全量（4.38MB 级）= ${r.parseMs.toFixed(2)}ms；页数 ${r.pages.length}`);
  process.exit(0);
}

/** 编译期真实尾随：每轮增量 vs 每轮全量（文件被写者持续追加）。 */
async function runWatch(file, flag, watchMs) {
  const interval = Number(watchMs) || 200;
  const budget = Number(flag('budget', '120000'));
  const t0 = Date.now();
  const inc = createIncXdvIndex();
  const rows = [];
  let lastSize = 0;
  let stable = 0;
  let lastIncPages = 0;
  while (Date.now() - t0 < budget) {
    let size = 0;
    try { size = statSync(file).size; } catch { /* 还没创建 */ }
    if (size > 0) {
      let b = null;
      try { b = readFileSync(file); } catch { /* 写者占用 */ }
      if (b) {
        const tInc = performance.now();
        const r1 = inc.update(b);
        const incMs = performance.now() - tInc;
        const tFull = performance.now();
        const full = parseXdv(b);
        const fullMs = performance.now() - tFull;
        rows.push({ atMs: Date.now() - t0, mb: b.length / 1048576, incMs, fullMs, newPages: r1.newPages, incPages: inc.snapshot().pages.length, fullPages: full.pages.length });
        lastIncPages = inc.snapshot().pages.length;
      }
    }
    await new Promise((r) => setTimeout(r, interval));
    if (size === lastSize) { stable += 1; if (stable >= 3 && lastIncPages > 0) break; } else { stable = 0; }
    lastSize = size;
  }
  console.log(`\n编译期尾随（每 ${interval}ms，共 ${rows.length} 轮）：`);
  console.log(`  @ms     文件MB   增量ms   全量ms   本轮新页  增量页数/全量页数`);
  for (const r of rows) {
    console.log(`  ${String(r.atMs).padStart(6)}  ${r.mb.toFixed(2).padStart(8)}  ${r.incMs.toFixed(3).padStart(7)}  ${r.fullMs.toFixed(3).padStart(7)}  ${String(r.newPages).padStart(8)}  ${r.incPages}/${r.fullPages}`);
  }
  const st = inc.stats();
  console.log(`  累计：增量扫描 ${(st.scannedBytes / 1048576).toFixed(2)} MB / ${st.totalMs.toFixed(1)}ms；全量累计 ${rows.reduce((a, r) => a + r.fullMs, 0).toFixed(1)}ms`);
  process.exit(0);
}

/** 前缀一致性（G2「半成品可读」的加强验证）：任何截断点解出的每一页都必须与完整文件逐字节相同。 */
function runPrefix(buf, flag) {
  const grid = Number(flag('prefix')) || 4096;
  const full = parseXdv(buf);
  const fullHash = new Map(full.pages.map((p) => [p.page, p.hash]));
  let checked = 0;
  let pagesSeen = 0;
  let bad = 0;
  let firstBad = null;
  let maxPages = 0;
  for (let len = 1; len <= buf.length; len += grid) {
    const r = parseXdv(buf.subarray(0, len));
    checked += 1;
    maxPages = Math.max(maxPages, r.pages.length);
    for (const pg of r.pages) {
      pagesSeen += 1;
      if (fullHash.get(pg.page) !== pg.hash) {
        bad += 1;
        if (!firstBad) firstBad = { len, page: pg.page, got: pg.hash, expect: fullHash.get(pg.page) };
      }
    }
  }
  console.log(`\n前缀一致性（每 ${grid} 字节一个截断点，共 ${checked} 点 / 累计比对 ${pagesSeen} 页）：`);
  console.log(`  与完整文件同名页 hash **不一致**的页：${bad}${firstBad ? `（首个：len=${firstBad.len} 第 ${firstBad.page} 页）` : ''}`);
  console.log(`  截断前缀最多解出 ${maxPages} 页（完整文件 ${full.pages.length} 页）`);
  console.log(`  判据：任何截断点解出的每一页都必须与完整文件逐字节相同（G2 §3.2 的加强版：G2 只测了 6 个点）`);
  process.exit(bad === 0 ? 0 : 1);
}
