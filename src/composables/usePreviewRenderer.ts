// PreviewPane 渲染引擎（模块拆分：自 PreviewPane.vue 逐字外移）。
//
// 职责：pdf.js 逐页渲染（串行链 / 取消 / scale 缓存）、视口附近预渲染与远处释放、
// scale=1 页高预热。函数体自原组件逐字搬移，仅两处机械调整（行为等价）：
//  - `doc`（组件 let）改为各函数顶部 `const doc = ctx.getDoc()` 捕获一次（doc 在
//    cancelAllRenders→换 doc 编排下于单次渲染期间稳定，捕获与原逐点读取等价）；
//  - 插桩计数 pagesRenderedThisLoad 改为共享的 renderStats.pagesRendered。
//
// 结构：薄壳 usePreviewRenderer 装配 RenderCtx（deps + 渲染自有状态），九个动作
// 拆为模块级 *Impl(ctx, …)（具名函数 ≤100 行约束；壳只做接线）。
import type * as pdfjsLib from "pdfjs-dist";
import type { Ref } from "vue";

const RENDER_MARGIN = 800; // 视口外预渲染/释放的边距（px）

export interface PreviewRendererDeps {
  getDoc: () => pdfjsLib.PDFDocumentProxy | null;
  scale: Ref<number>;
  numPages: Ref<number>;
  container: Ref<HTMLElement | null>;
  pageEls: (HTMLElement | null)[];
  pageCanvases: (HTMLCanvasElement | null)[];
  mountStart: Ref<number>;
  mountEnd: Ref<number>;
  pageH1: number[];
  setHeight: (n: number, h1: number) => void;
  renderStats: { pagesRendered: number };
}

/** 渲染引擎上下文：外部依赖（deps）+ 渲染自有状态。自有状态随引擎实例存活。 */
interface RenderCtx extends PreviewRendererDeps {
  /** 已渲染页：页码 → 渲染时的 scale（换缩放后需重绘）。 */
  renderedScale: Map<number, number>;
  /** 在途渲染任务：页码 → RenderTask。pdf.js 不允许同一 canvas 并发渲染——
   *  编译重载/缩放/IO+预渲染双触发时，必须先取消在途任务再启动新的，
   *  否则两个 RenderTask 交错写同一个 2D context 会把页面画黑/花屏。 */
  renderTaskByPage: Map<number, pdfjsLib.RenderTask>;
  /** 每页串行渲染链：同页渲染严格 FIFO，杜绝同 canvas 交叉。 */
  renderChainByPage: Map<number, Promise<void>>;
  /** 高度预热任务序号（防重入/过期）。 */
  heightWarmId: number;
}

/** 取消某页在途渲染并等其完全结束（pdf.js 要求：cancel 后必须等 promise settle
 *  才能开始新的 render，否则两个任务仍会交错写同一个 2D context —— 页面画黑）。 */
async function cancelRenderImpl(ctx: RenderCtx, pageNum: number) {
  const t = ctx.renderTaskByPage.get(pageNum);
  if (!t) return;
  ctx.renderTaskByPage.delete(pageNum);
  try {
    t.cancel();
  } catch {
    /* 已完成/已取消 */
  }
  try {
    await t.promise;
  } catch {
    /* 被取消：正常路径 */
  }
}

/** 取消全部在途渲染并等待结束（文档重载时调用，避免旧 doc 的渲染继续写画布）。 */
async function cancelAllRendersImpl(ctx: RenderCtx) {
  for (const pageNum of [...ctx.renderTaskByPage.keys()]) {
    await cancelRenderImpl(ctx, pageNum);
  }
}

/** synctex 坐标（顶部起算）→ pdf.js PDF 坐标（底部起算）。 */
async function toPdfPointImpl(page: pdfjsLib.PDFPageProxy, x: number, yTop: number): Promise<[number, number]> {
  const vp1 = page.getViewport({ scale: 1 });
  return [x, vp1.height - yTop];
}

/** 渲染指定页：入队到该页串行链（严格 FIFO），避免同 canvas 并发渲染。
 *  返回该页渲染链，供 caller await（如 SyncTeX 跳转需在渲染完成、页高落定后再定位）。 */
function renderPageImpl(ctx: RenderCtx, pageNum: number): Promise<void> | undefined {
  const doc = ctx.getDoc();
  if (!doc || !ctx.pageCanvases[pageNum]) return;
  if (ctx.renderedScale.get(pageNum) === ctx.scale.value) return; // 已是最新
  const prev = ctx.renderChainByPage.get(pageNum) ?? Promise.resolve();
  const next = prev
    .then(() => doRenderPageImpl(ctx, pageNum))
    .catch(() => {
      /* 上一环失败不影响后续 */
    });
  ctx.renderChainByPage.set(pageNum, next);
  return next;
}

/** 实际渲染（串行链内执行）：取消并等待旧任务结束后再画。 */
async function doRenderPageImpl(ctx: RenderCtx, pageNum: number) {
  const doc = ctx.getDoc();
  if (!doc || !ctx.pageCanvases[pageNum]) return;
  if (ctx.renderedScale.get(pageNum) === ctx.scale.value) return; // 已是最新
  await cancelRenderImpl(ctx, pageNum);
  const page = await doc.getPage(pageNum);
  const canvas = ctx.pageCanvases[pageNum]!;
  const viewport = page.getViewport({ scale: ctx.scale.value });
  const dpr = window.devicePixelRatio || 1;
  ctx.setHeight(pageNum, viewport.height / ctx.scale.value); // 记录 scale=1 页高（布局/占位用）
  canvas.width = Math.floor(viewport.width * dpr);
  canvas.height = Math.floor(viewport.height * dpr);
  canvas.style.width = `${viewport.width}px`;
  canvas.style.height = `${viewport.height}px`;
  // 关键：canvas 物理像素 = viewport × dpr，必须传 dpr 变换，否则内容按 1x 绘制，
  // 只占 canvas 左上角 1/dpr（高 DPI 下内容偏左上、缩水）。
  const transform = dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : undefined;
  const task = page.render({ canvas, viewport, transform });
  ctx.renderTaskByPage.set(pageNum, task);
  try {
    await task.promise;
    // 完成时若未被更新任务替换，记录已完成
    if (ctx.renderTaskByPage.get(pageNum) === task) {
      ctx.renderTaskByPage.delete(pageNum);
      ctx.renderedScale.set(pageNum, ctx.scale.value);
      ctx.renderStats.pagesRendered++; // 插桩
    }
  } catch {
    // 被取消或被取代：不留置 renderedScale（等待下次渲染）
    if (ctx.renderTaskByPage.get(pageNum) === task) ctx.renderTaskByPage.delete(pageNum);
  }
}

/** 释放远处页面：清空 canvas 尺寸，等待滚回时重绘。 */
function releasePageImpl(ctx: RenderCtx, pageNum: number) {
  if (!ctx.pageCanvases[pageNum]) return;
  void cancelRenderImpl(ctx, pageNum);
  const canvas = ctx.pageCanvases[pageNum]!;
  canvas.width = 0;
  canvas.height = 0;
  ctx.renderedScale.delete(pageNum);
}

/** 渲染挂载窗口内视口附近的所有页（含边距），远离视口的释放。 */
function renderNearViewportImpl(ctx: RenderCtx) {
  const doc = ctx.getDoc();
  if (!doc || !ctx.numPages.value || !ctx.container.value) return;
  const rect = ctx.container.value.getBoundingClientRect();
  for (let n = ctx.mountStart.value; n <= ctx.mountEnd.value; n++) {
    const el = ctx.pageEls[n];
    if (!el) continue;
    const r = el.getBoundingClientRect();
    const near = r.bottom >= rect.top - RENDER_MARGIN && r.top <= rect.bottom + RENDER_MARGIN;
    if (near) {
      void renderPageImpl(ctx, n);
    } else {
      releasePageImpl(ctx, n); // 含未渲染页（释放为幂等 no-op），确保重载后远处不残留旧内容
    }
  }
}

/** 预热各页 scale=1 高度（后台/分片，不阻塞首屏），使占位 & 窗口 & 滚动恢复尽早精确。 */
async function warmHeightsImpl(ctx: RenderCtx) {
  const doc = ctx.getDoc();
  if (!doc) return;
  const N = ctx.numPages.value;
  const myId = ++ctx.heightWarmId;
  // 先当前窗口，再全量
  const windowPages: number[] = [];
  for (let n = ctx.mountStart.value; n <= ctx.mountEnd.value; n++) if (!ctx.pageH1[n]) windowPages.push(n);
  for (const n of windowPages) {
    if (myId !== ctx.heightWarmId) return;
    await knowHeightImpl(ctx, n);
  }
  for (let n = 1; n <= N; n++) {
    if (myId !== ctx.heightWarmId) return;
    if (!ctx.pageH1[n]) await knowHeightImpl(ctx, n);
  }
}
async function knowHeightImpl(ctx: RenderCtx, n: number) {
  const doc = ctx.getDoc();
  if (!doc || ctx.pageH1[n]) return;
  try {
    const page = await doc.getPage(n);
    const vp = page.getViewport({ scale: 1 });
    ctx.setHeight(n, vp.height);
  } catch {
    /* 单页获取失败不影响其他 */
  }
}

/** 装配渲染引擎：创建自有状态上下文，返回接线好的动作（薄壳，只做装配与转发）。 */
export function usePreviewRenderer(deps: PreviewRendererDeps) {
  const ctx: RenderCtx = {
    ...deps,
    renderedScale: new Map<number, number>(),
    renderTaskByPage: new Map<number, pdfjsLib.RenderTask>(),
    renderChainByPage: new Map<number, Promise<void>>(),
    heightWarmId: 0,
  };
  return {
    renderPage: (pageNum: number) => renderPageImpl(ctx, pageNum),
    cancelAllRenders: () => cancelAllRendersImpl(ctx),
    renderNearViewport: () => renderNearViewportImpl(ctx),
    warmHeights: () => warmHeightsImpl(ctx),
    knowHeight: (n: number) => knowHeightImpl(ctx, n),
    toPdfPoint: toPdfPointImpl,
    renderedScale: ctx.renderedScale,
    renderChainByPage: ctx.renderChainByPage,
  };
}