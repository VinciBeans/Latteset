// PreviewPane 交互层（模块拆分：自 PreviewPane.vue 逐字外移）。
//
// 职责：响应用户/外部 stimuli——挂载窗口变化、SyncTeX 正向高亮、画布点击（反向定位）、
// 滚动、容器尺寸变化。这些是 PreviewPane 对外部刺激的接线层。
//
// 结构：薄壳 usePreviewInteractions 注册两个 watcher 并持有 resizeObs；四个动作拆为模块级
// *Impl（具名函数 ≤100 行约束）。onCanvasClick / onScroll 以同名返回组件（模板绑定零改动）。
//
// 所有权：resizeObs 归本 composable（setupResizeObserver / disposeResizeObs 由组件生命周期调用）。
// 其余共享状态（页元素数组 / ref / 渲染·导航·几何动作 / store）以 deps 注入，写入对组件直接可见。
import { nextTick, watch } from "vue";
import type { ComputedRef, Ref } from "vue";
import * as pdfjsLib from "pdfjs-dist";
import { usePreviewStore, type Highlight } from "../stores/preview";

export interface PreviewInteractionsDeps {
  getDoc: () => pdfjsLib.PDFDocumentProxy | null;
  getUnmounted: () => boolean;
  setScrollTop: (v: number) => void;
  // 页元素数组（模板 ref 回调写入；交互层读取定位）
  pageEls: (HTMLElement | null)[];
  pageCanvases: (HTMLCanvasElement | null)[];
  pageHighlights: (HTMLElement | null)[];
  pageH1: number[];
  // 共享响应式状态
  numPages: Ref<number>;
  mountStart: Ref<number>;
  mountEnd: Ref<number>;
  renderedScale: Map<number, number>;
  scale: Ref<number>;
  container: Ref<HTMLElement | null>;
  PAGE_WINDOW: number;
  // 渲染引擎动作
  renderPage: (pageNum: number) => Promise<void> | undefined;
  knowHeight: (n: number) => Promise<void>;
  toPdfPoint: (page: pdfjsLib.PDFPageProxy, x: number, yTop: number) => Promise<[number, number]>;
  renderNearViewport: () => void;
  // SyncTeX 反向
  inverse: (page: number, x: number, y: number) => Promise<void>;
  // 几何 / 导航
  updateWindow: (scroll?: number) => void;
  updateCurrentPage: () => void;
  mountedPages: ComputedRef<number[]>;
  // store
  preview: ReturnType<typeof usePreviewStore>;
}

/** SyncTeX 正向高亮：放到对应页的 wrap 内；目标页不在挂载窗口则临时扩展窗口。 */
async function onHighlightChangeImpl(ctx: PreviewInteractionsDeps, h: Highlight | null) {
  for (const box of ctx.pageHighlights) if (box) box.style.display = "none";
  const doc = ctx.getDoc();
  if (!h || !doc) return;
  if (h.page < 1 || h.page > ctx.numPages.value) return;
  if (h.page < ctx.mountStart.value || h.page > ctx.mountEnd.value) {
    const mid = Math.max(1, Math.min(h.page, ctx.numPages.value));
    ctx.mountStart.value = Math.max(1, mid - ctx.PAGE_WINDOW);
    ctx.mountEnd.value = Math.min(ctx.numPages.value, mid + ctx.PAGE_WINDOW);
    await nextTick();
  }
  const box = ctx.pageHighlights[h.page];
  const canvas = ctx.pageCanvases[h.page];
  if (!box || !canvas) return;
  // 保证该页已渲染（若远离视口则临时渲染；renderPage 现返回 promise，await 等渲染完成 + 页高落定）
  if (ctx.renderedScale.get(h.page) !== ctx.scale.value) {
    await ctx.renderPage(h.page);
    await nextTick(); // 等布局稳定（canvas 尺寸/页高已记录）
  }
  const page = await doc.getPage(h.page);
  // synctex 的 y 从页面顶部起算，pdf.js 的坐标从底部起算——翻转（2026-08 实测）
  const pdfPt = await ctx.toPdfPoint(page, h.x, h.y);
  const viewport = page.getViewport({ scale: ctx.scale.value });
  const pt = viewport.convertToViewportPoint(pdfPt[0], pdfPt[1]);
  box.style.display = "block";
  box.style.left = `${pt[0] - 25}px`;
  box.style.top = `${pt[1] - 10}px`;
  box.style.width = "50px";
  box.style.height = "20px";
  // 滚动阅读区，使高亮点居中（一次到位：确保目标页及之前页高已知 + 瞬间定位，
  // 避免 smooth 动画中途布局变化导致跳不到位）
  const pageEl = ctx.pageEls[h.page];
  const c = ctx.container.value;
  if (pageEl && c) {
    for (let p = ctx.mountStart.value; p <= h.page; p++) if (!ctx.pageH1[p]) await ctx.knowHeight(p);
    const pageRect = pageEl.getBoundingClientRect();
    const cRect = c.getBoundingClientRect();
    const targetY = pageRect.top + pt[1]; // 高亮中心（页面坐标系，viewTop 起算）
    const targetX = pageRect.left + pt[0];
    c.scrollTo({
      top: c.scrollTop + (targetY - cRect.top) - cRect.height / 2,
      left: c.scrollLeft + (targetX - cRect.left) - cRect.width / 2,
      behavior: "auto",
    });
  }
}

/** 点击 → SyncTeX 反向（modules.md §5.3）。卸载期间点击：吞掉 rejection，不产生未处理错误。 */
async function onCanvasClickImpl(ctx: PreviewInteractionsDeps, pageNum: number, e: MouseEvent) {
  const doc = ctx.getDoc();
  if (!doc) return;
  const canvas = ctx.pageCanvases[pageNum];
  if (!canvas) return;
  // 卸载期间点击：getPage/inverse 可能拒绝或操作已销毁的 doc → 吞掉并退出（不产生未处理 rejection）。
  try {
    const rect = canvas.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const page = await doc.getPage(pageNum);
    const viewport = page.getViewport({ scale: ctx.scale.value });
    const clickPt = viewport.convertToPdfPoint(x, y);
    // pdf.js 坐标底部起算 → synctex 顶部起算（翻转）
    const vp1 = page.getViewport({ scale: 1 });
    await ctx.inverse(pageNum, clickPt[0], vp1.height - clickPt[1]);
  } catch (err) {
    if (!ctx.getUnmounted()) console.error("SyncTeX 反向定位失败：", err);
  }
}

function onScrollImpl(ctx: PreviewInteractionsDeps, e: Event) {
  ctx.setScrollTop((e.target as HTMLElement).scrollTop);
  ctx.updateWindow();
  ctx.renderNearViewport();
  ctx.updateCurrentPage();
}

/** 容器尺寸变化（面板/窗口缩放）：重算窗口并按需渲染。返回新建的 observer（无容器则 null）。 */
function setupResizeObserverImpl(ctx: PreviewInteractionsDeps): ResizeObserver | null {
  if (!ctx.container.value) return null;
  const obs = new ResizeObserver(() => {
    ctx.updateWindow();
    ctx.renderNearViewport();
    ctx.updateCurrentPage();
  });
  obs.observe(ctx.container.value);
  return obs;
}

/** 装配交互层：注册 watcher、持有 resizeObs，返回接线好的动作（薄壳，只做注册与转发）。 */
export function usePreviewInteractions(deps: PreviewInteractionsDeps) {
  let resizeObs: ResizeObserver | null = null;

  // 挂载窗口变化 → 更新 DOM 后按需渲染
  watch(deps.mountedPages, async () => {
    await nextTick();
    deps.renderNearViewport();
  });

  // 高亮 overlay（SyncTeX 正向）：放到对应页的 wrap 内。若目标页不在挂载窗口则临时扩展窗口。
  watch(
    () => deps.preview.highlight,
    async (h) => {
      await onHighlightChangeImpl(deps, h);
    }
  );

  function setupResizeObserver() {
    resizeObs?.disconnect();
    resizeObs = setupResizeObserverImpl(deps);
  }
  function disposeResizeObs() {
    resizeObs?.disconnect();
    resizeObs = null;
  }

  return {
    onCanvasClick: (pageNum: number, e: MouseEvent) => onCanvasClickImpl(deps, pageNum, e),
    onScroll: (e: Event) => onScrollImpl(deps, e),
    setupResizeObserver,
    disposeResizeObs,
  };
}