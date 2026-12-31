// 追加式（增量）XDV 页索引引擎（阶段 3「增量输出解析」原型，roadmap §5.3 阶段 3 /
// G2 报告 §10-B.8 留下的"追加式解析器"）。
//
// 上游要求（docs/archive/texpresso-live-rendering-roadmap.md §阶段 3）：
//   ① 维护 offset（已扫描到的字节位置）；② 只做指令长度计算，不解释内容；
//   ③ 遇到结构标记（BOP/EOP）记录字节偏移进页索引；④ **缓冲区变短（回滚）时丢弃末页、offset 退回上一页边界**。
//   性能护栏：成本 ∝ **新增字节数**，而不是 ∝ 总输出大小。验收：每轮解析耗时常数级。
//
// （模块拆分：自 xdv-inc.mjs 逐字外移；对拍/成本/尾随 CLI 仍留在 xdv-inc.mjs。）
import { createHash } from 'node:crypto';
import { payloadLength, parseXdv } from './xdv-parse.mjs';

const BOP = 139;
const EOP = 140;
const POST = 248;
const POST_POST = 249;

/**
 * 追加式 XDV 页索引。
 *
 * 与 `parseXdv(buf)` 的关系：对**同一份缓冲区**，两者在"完整页"上必须逐字段一致
 * （page / bopOffset / eopOffset / bytes / hash）——`--selftest` 就是拿这条做对拍。
 * 差别只在**成本模型**：本类只扫描 `[scanned, buf.length)` 的新增区间，全量版每轮从头扫。
 *
 * 状态机（`state`）：
 *   `pre`     —— 还没扫过 pre（可能跨多轮才凑够字节）
 *   `between` —— 页间（等待 BOP）
 *   `inPage`  —— 页体内（`curBop` 记录当前页的 BOP 偏移）
 *   `done`    —— 遇到 post / post_post
 */
export function createIncXdvIndex() {
  const st = {
    scanned: 0, // 已扫描到的字节位置。必须停在「下一条指令的起点」，否则下轮无法续扫。
    state: 'pre', // 状态机：pre / between / inPage / done
    preamble: null,
    pages: [], // 完整页（含 hash），顺序与全量解析一致。
    curBop: -1, // 当前页 BOP 偏移（-1 = 不在页内）。
    errors: [],
    badOp: null, // 命中过的「未知 opcode」（该页作废，与全量解析一致）。
    preEnd: 0, // pre 结束后的位置（回滚时用）。
    scannedBytes: 0, // 统计：累计扫描字节（证明「成本 ∝ 新增字节」用）。
    updates: 0,
    totalMs: 0,
  };
  return {
    /**
     * 喂入「到目前为止写出的全部字节」（追加或截断后的完整缓冲区）。
     * @returns {{newPages: number, scannedNow: number, ms: number}}
     */
    update(buf) { return indexUpdate(st, buf); },
    /** 当前索引快照（与 `parseXdv(buf).pages` 逐字段可比）。 */
    snapshot() { return indexSnapshot(st); },
    stats() { return indexStats(st); },
  };
}

/** 主循环：从 `st.scanned` 续扫到缓冲末尾，按状态机分发到三个扫描器；返回本轮增量统计。 */
function indexUpdate(st, buf) {
  const t0 = performance.now();
  const before = st.pages.length;
  if (buf.length < st.scanned) rollbackIndex(st, buf.length);

  let p = st.scanned;
  while (p < buf.length) {
    let r;
    if (st.state === 'pre') r = scanPre(st, buf, p);
    else if (st.state === 'between') r = scanBetween(st, buf, p);
    else r = scanInPage(st, buf, p);
    p = r.p;
    if (r.stop) break;
  }

  const scannedNow = p - st.scanned;
  st.scannedBytes += scannedNow;
  st.scanned = p;
  st.updates += 1;
  const ms = performance.now() - t0;
  st.totalMs += ms;
  return { newPages: st.pages.length - before, scannedNow, ms };
}

/** `pre` 态：读前导。返回 `{ p, stop }`（`stop` = 停止本轮扫描）。 */
function scanPre(st, buf, p) {
  const len = payloadLength(buf, p);
  // 边界必须自己校验：payloadLength 对**定长指令**不检查缓冲区长（全量解析靠「扫过头就自然结束」兜底，
  // 增量解析不能——越界推进会让下一轮从页中间续扫，永久丢页，见报告 §「增量解析器的第一个坑」）。
  if (len === null || len < 0 || p + 1 + len > buf.length) return { p, stop: true };
  if (buf[p] === 247 && len >= 0) {
    st.preamble = {
      version: buf[p + 1],
      num: buf.readUInt32BE(p + 2),
      den: buf.readUInt32BE(p + 6),
      mag: buf.readUInt32BE(p + 10),
      comment: buf.subarray(p + 15, p + 15 + buf[p + 14]).toString('latin1'),
    };
    p += 1 + len;
    st.preEnd = p;
    st.state = 'between';
  } else {
    // 不是 pre：直接进入页间（容忍缺前导，与全量解析一致）
    st.preEnd = 0;
    st.state = 'between';
  }
  return { p, stop: false };
}

/** `between` 态：等 BOP / 遇 post / 跳页间填充 / 报错。 */
function scanBetween(st, buf, p) {
  const op = buf[p];
  if (op === BOP) {
    if (p + 45 > buf.length) return { p, stop: true }; // BOP 不完整
    st.curBop = p;
    p += 45;
    st.state = 'inPage';
    return { p, stop: false };
  }
  if (op === POST || op === POST_POST) {
    st.state = 'done';
    return { p, stop: true };
  }
  if (op === 0xdf || op === 0) {
    p += 1; // 页间填充
    return { p, stop: false };
  }
  st.errors.push(`期望 BOP 但遇到 0x${op.toString(16)} @${p}`);
  st.state = 'done';
  return { p, stop: true };
}

/** `inPage` 态：EOP 收尾 / 按 payloadLength 推进 / 未知 opcode 废页。 */
function scanInPage(st, buf, p) {
  const op = buf[p];
  if (op === EOP) {
    p += 1;
    finishPage(st, buf, p - 1);
    return { p, stop: false };
  }
  const len = payloadLength(buf, p);
  if (len === null) return { p, stop: true }; // 页体尾部不完整：停在指令起点，等下一轮
  if (len < 0) {
    st.errors.push(`页 ${st.pages.length + 1} 处出现未知 opcode 0x${op.toString(16)} @${p}（丢弃该页）`);
    st.badOp = op;
    // 与全量解析一致：该页作废，停止扫描
    st.curBop = -1;
    st.state = 'done';
    return { p, stop: true };
  }
  const end = p + 1 + len;
  if (end > buf.length) return { p, stop: true }; // 指令本体越界 → 停在指令起点，等下一轮（见 scanPre 的说明）
  return { p: end, stop: false };
}

/** 缓冲变短（回滚）→ 丢弃被截断的页，位置退回到「仍在缓冲区内的最后一个页边界」。 */
function rollbackIndex(st, len) {
  while (st.pages.length && st.pages[st.pages.length - 1].eopOffset >= len) st.pages.pop();
  st.curBop = -1;
  st.badOp = null;
  if (st.pages.length) {
    st.scanned = st.pages[st.pages.length - 1].eopOffset + 1;
    st.state = 'between';
  } else {
    // 连第一页都不完整：回到前导之后（前导仍在则保留）
    st.scanned = st.preamble ? st.preEnd : 0;
    st.state = st.preamble ? 'between' : 'pre';
  }
}

/** 页收尾（遇 EOP）：切出页体、算 hash、入索引，复位回页间态。 */
function finishPage(st, buf, eopAt) {
  const body = buf.subarray(st.curBop, eopAt + 1);
  st.pages.push({
    page: st.pages.length + 1,
    bopOffset: st.curBop,
    eopOffset: eopAt,
    bytes: body.length,
    hash: createHash('sha1').update(body).digest('hex').slice(0, 16),
  });
  st.curBop = -1;
  st.state = 'between';
}

/** 当前索引快照（与 `parseXdv(buf).pages` 逐字段可比）。 */
function indexSnapshot(st) {
  return { pages: st.pages.map((p) => ({ ...p })), preamble: st.preamble, errors: [...st.errors], state: st.state, scanned: st.scanned, complete: st.state === 'done', badOp: st.badOp };
}

function indexStats(st) {
  return { updates: st.updates, scannedBytes: st.scannedBytes, totalMs: st.totalMs, msPerUpdate: st.updates ? st.totalMs / st.updates : 0 };
}

/** 对拍：给定缓冲区，比较增量快照与全量解析的完整页序列。 */
export function compare(buf, inc) {
  const full = parseXdv(buf);
  const snap = inc.snapshot();
  const keys = ['page', 'bopOffset', 'eopOffset', 'bytes', 'hash'];
  if (snap.pages.length !== full.pages.length) {
    return { ok: false, why: `页数不同：增量 ${snap.pages.length} vs 全量 ${full.pages.length}` };
  }
  for (let i = 0; i < full.pages.length; i++) {
    for (const k of keys) {
      if (snap.pages[i][k] !== full.pages[i][k]) {
        return { ok: false, why: `第 ${i + 1} 页 ${k} 不同：增量 ${snap.pages[i][k]} vs 全量 ${full.pages[i][k]}` };
      }
    }
  }
  return { ok: true, pages: full.pages.length };
}

