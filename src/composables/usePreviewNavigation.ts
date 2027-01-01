// PreviewPane 导航层（模块拆分：自 PreviewPane.vue 逐字外移）。
//
// 职责：当前页跟踪（updateCurrentPage）、跳页（goToPage）、缩放（setScale / fitWidth /
// onWheel）、页码输入（onPageInput）。导航是渲染引擎的上层：调用渲染动作（renderPage /
// knowHeight / cancelAllRenders / renderNearViewport）与几何（updateWindow），但**不持有
// 自持久状态**——所有可变状态（scale / structuralEpoch / 挂载窗口 / currentPageIdx /
// renderedScale）以共享 ref / Map 注入，写入对组件直接可见。
//
// 结构：薄壳 usePreviewNavigation 只做转发；六个动作拆为模块级 *Impl(ctx, …)（具名函数
// ≤100 行约束；ctx 即 deps，导航无自有状态）。
import { nextTick } from "vue";
import type { Ref } from "vue";
import type * as pdfjsLib from "pdfjs-dist";

export interface PreviewNavigationDeps {
  getDoc: () => pdfjsLib.PDFDocumentProxy | null;
  scale: Ref<number>;
  numPages: Ref<number>;
  container: Ref<HTMLElement | null>;
  pageEls: (HTMLElement | null)[];
  pageH1: number[];
  mountStart: Ref<number>;
  mountEnd: Ref<number>;
  currentPageIdx: Ref<number>;
  structuralEpoch: Ref<number>;
  renderedScale: Map<number, number>;
  SCALE_MIN: number;
  SCALE_MAX: number;
  PAGE_WINDOW: number;
  knowHeight: (n: number) => Promise<void>;
  renderPage: (n: number) => Promise<void> | undefined;
  cancelAllRenders: () => Promise<void>;
  renderNearViewport: () => void;
  updateWindow: (scroll?: number) => void;
}

/** 更新当前页（视口中心所在页），用于 fitWidth/高亮等。 */
function updateCurrentPageImpl(ctx: PreviewNavigationDeps) {
  const doc = ctx.getDoc();
  if (!doc || !ctx.numPages.value || !ctx.container.value) return;
  const rect = ctx.container.value.getBoundingClientRect();
  const mid = rect.top + rect.height / 2;
  let best = 1;
  let bestDist = Infinity;
  for (let n = ctx.mountStart.value; n <= ctx.mountEnd.value; n++) {
    const el = ctx.pageEls[n];
    if (!el) continue;
    const r = el.getBoundingClientRect();
    const d = Math.abs((r.top + r.bottom) / 2 - mid);
    if (d < bestDist) {
      bestDist = d;
      best = n;
    }
  }
  ctx.currentPageIdx.value = best;
}

/** 跳转到指定页（页码输入 / SyncTeX 正向的公共导航）：展开窗口 + 预热页高 + 渲染 + 居中滚动。
 *  关键：等待目标页（及窗口内）页高落定后再**瞬间定位**，一次到位（避免 smooth 中途布局变化跳不到位）。 */
async function goToPageImpl(ctx: PreviewNavigationDeps, n: number) {
  const doc = ctx.getDoc();
  if (!doc || !ctx.numPages.value) return;
  n = Math.max(1, Math.min(n, ctx.numPages.value));
  // 1. 挂载窗口包含目标页
  if (n < ctx.mountStart.value || n > ctx.mountEnd.value) {
    ctx.mountStart.value = Math.max(1, n - ctx.PAGE_WINDOW);
    ctx.mountEnd.value = Math.min(ctx.numPages.value, n + ctx.PAGE_WINDOW);
    await nextTick();
  }
  // 2. 预热窗口内页高（虚拟化下布局/滚动定位准确）
  for (let p = ctx.mountStart.value; p <= ctx.mountEnd.value; p++) if (!ctx.pageH1[p]) await ctx.knowHeight(p);
  // 3. 渲染目标页（renderPage 现返回 promise，await 等渲染完成、页高已记录）
  if (ctx.renderedScale.get(n) !== ctx.scale.value) await ctx.renderPage(n);
  await nextTick();
  // 4. 居中滚动（瞬间定位）
  const pageEl = ctx.pageEls[n];
  const c = ctx.container.value;
  if (pageEl && c) {
    const pr = pageEl.getBoundingClientRect();
    const cr = c.getBoundingClientRect();
    c.scrollTop = c.scrollTop + (pr.top + pr.height / 2 - cr.top) - cr.height / 2;
    c.scrollLeft = c.scrollLeft + (pr.left + pr.width / 2 - cr.left) - cr.width / 2;
  }
  updateCurrentPageImpl(ctx);
}

/** 设置缩放：0.5–4，重绘视口页并尽量保持滚动位置。换缩放 → structuralEpoch++ 重建 canvas。 */
async function setScaleImpl(ctx: PreviewNavigationDeps, next: number) {
  const s = Math.min(ctx.SCALE_MAX, Math.max(ctx.SCALE_MIN, Math.round(next * 100) / 100));
  if (Math.abs(s - ctx.scale.value) < 0.005) return;
  const keep = ctx.container.value?.scrollTop ?? 0;
  ctx.scale.value = s;
  ctx.structuralEpoch.value++; // 缩放改变布局 → 重建 canvas（全新 2D context）
  ctx.renderedScale.clear();
  await ctx.cancelAllRenders();
  const doc = ctx.getDoc();
  if (doc) {
    ctx.updateWindow(keep);
    await nextTick();
    ctx.renderNearViewport();
    if (ctx.container.value) ctx.container.value.scrollTop = keep;
    updateCurrentPageImpl(ctx);
  }
}

/** 适应宽度：按容器宽度计算缩放。 */
async function fitWidthImpl(ctx: PreviewNavigationDeps) {
  const doc = ctx.getDoc();
  if (!doc || !ctx.container.value) return;
  const page = await doc.getPage(ctx.currentPageIdx.value);
  const vp1 = page.getViewport({ scale: 1 });
  const avail = Math.max(200, ctx.container.value.clientWidth - 40);
  await setScaleImpl(ctx, avail / vp1.width);
}

/** 页码输入（Enter/change）：跳转到指定 PDF 页。 */
function onPageInputImpl(ctx: PreviewNavigationDeps, e: Event) {
  const v = parseInt((e.target as HTMLInputElement).value, 10);
  if (!v || isNaN(v)) return;
  void goToPageImpl(ctx, v);
}

/** Ctrl+滚轮缩放（拦截 webview 页面缩放）。 */
function onWheelImpl(ctx: PreviewNavigationDeps, e: WheelEvent) {
  if (!e.ctrlKey) return;
  e.preventDefault();
  void setScaleImpl(ctx, ctx.scale.value + (e.deltaY < 0 ? 0.25 : -0.25));
}

/** 装配导航层：薄壳，只转发到模块级 *Impl（导航无自有状态，ctx 即 deps）。 */
export function usePreviewNavigation(deps: PreviewNavigationDeps) {
  return {
    updateCurrentPage: () => updateCurrentPageImpl(deps),
    goToPage: (n: number) => goToPageImpl(deps, n),
    setScale: (next: number) => setScaleImpl(deps, next),
    fitWidth: () => fitWidthImpl(deps),
    onPageInput: (e: Event) => onPageInputImpl(deps, e),
    onWheel: (e: WheelEvent) => onWheelImpl(deps, e),
  };
}