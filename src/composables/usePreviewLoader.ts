// PreviewPane 加载编排（模块拆分：自 PreviewPane.vue 逐字外移）。
//
// 职责：载入 PDF（fetch → pdf.js 解析 → 换/同文档判定 → 草案基线 → 复用/重绘判定 →
// 渲染落定 → 滚动恢复 → 计时埋点）。load / applyPageReuse / renderLoaded 三函数自原组件
// 逐字搬移。
//
// 所有权：
//  - **loader 自有**（仅加载编排使用）：loadSeq / lastDocPath / lastLoadWasPreview /
//    pagesReusedThisLoad / fittedOnce。
//  - **组件共享**（以 getter/setter 注入，写入对组件直接可见）：doc / loadingTask（与
//    onBeforeUnmount、onCanvasClick 共享）、unmounted（生命周期）、scrollTop（滚动缓存）、
//    numPages / structuralEpoch / currentPageIdx / container / pageH1 / prefixH1 /
//    renderedScale / renderChainByPage / renderStats、各 composable 动作、preview store。
//
// 结构：薄壳 usePreviewLoader 装配自有状态并转发；三个动作拆为模块级 *Impl（具名函数
// ≤100 行约束）。
import { nextTick } from "vue";
import type { Ref } from "vue";
import * as pdfjsLib from "pdfjs-dist";
import { convertFileSrc } from "@tauri-apps/api/core";
import { usePreviewStore } from "../stores/preview";

export interface PreviewLoaderDeps {
  // pdf.js 句柄（组件拥有；loader 经访问器读写）
  getDoc: () => pdfjsLib.PDFDocumentProxy | null;
  setDoc: (d: pdfjsLib.PDFDocumentProxy | null) => void;
  getLoadingTask: () => pdfjsLib.PDFDocumentLoadingTask | null;
  setLoadingTask: (t: pdfjsLib.PDFDocumentLoadingTask | null) => void;
  getUnmounted: () => boolean;
  getScrollTop: () => number;
  // 文档身份（组件拥有：useDraftLayer 的 getLastDocPath 也读它，且 draft 先于 loader 创建）
  getLastDocPath: () => string;
  setLastDocPath: (p: string) => void;
  // 共享响应式状态
  numPages: Ref<number>;
  structuralEpoch: Ref<number>;
  currentPageIdx: Ref<number>;
  container: Ref<HTMLElement | null>;
  // 共享数组 / 渲染引擎状态
  pageH1: number[];
  prefixH1: number[];
  renderedScale: Map<number, number>;
  renderChainByPage: Map<number, Promise<void>>;
  renderStats: { pagesRendered: number };
  // 渲染引擎动作
  cancelAllRenders: () => Promise<void>;
  renderNearViewport: () => void;
  warmHeights: () => void;
  // 草案层
  clearDraft: () => void;
  syncBaseline: () => void;
  buildLineIndex: (immediate?: boolean) => unknown;
  // 导航 / 几何
  fitWidth: () => Promise<void>;
  updateCurrentPage: () => void;
  updateWindow: (scroll?: number) => void;
  // store
  preview: ReturnType<typeof usePreviewStore>;
}

/** loader 自有状态（仅加载编排使用，随实例存活）。lastDocPath 不在此——它由组件拥有（draft 也读）。 */
interface LoaderState {
  loadSeq: number;
  lastLoadWasPreview: boolean;
  pagesReusedThisLoad: number;
  fittedOnce: boolean;
}

/** 决定哪些页需要重绘并更新复用缓存（判定依据见 load 调用点上方注释）。 */
function applyPageReuseImpl(ctx: PreviewLoaderDeps, s: LoaderState, isSameFile: boolean, isPreviewLoad: boolean, totalPages: number) {
  const changed = new Set(ctx.preview.changedPages ?? []);
  const canReuse =
    isSameFile &&
    !isPreviewLoad &&
    !s.lastLoadWasPreview &&
    ctx.preview.pagesTotal > 0 &&
    ctx.preview.pagesTotal === totalPages;
  if (canReuse) {
    for (const n of changed) ctx.renderedScale.delete(n);
    // 插桩：本次能复用的页数 = 原本已渲染、且不在变化集合里的页
    s.pagesReusedThisLoad = [...ctx.renderedScale.keys()].filter((n) => n <= totalPages).length;
  } else {
    ctx.renderedScale.clear();
  }
  s.lastLoadWasPreview = isPreviewLoad;
}

/** 渲染刚载入的文档：夹取页码 → 首次适应宽度 → 挂载窗口 → 渲染 → 恢复滚动 → 等渲染链落盘。 */
async function renderLoadedImpl(ctx: PreviewLoaderDeps, s: LoaderState, keepScroll: number) {
  ctx.currentPageIdx.value = Math.min(ctx.currentPageIdx.value, ctx.numPages.value);
  if (!s.fittedOnce) {
    s.fittedOnce = true;
    await ctx.fitWidth();
  }
  ctx.updateWindow(keepScroll);
  await nextTick(); // 等 v-for 按窗口挂载/卸载
  ctx.renderNearViewport();
  // 后台预热高度（不阻塞首屏）
  void ctx.warmHeights();
  if (ctx.container.value) ctx.container.value.scrollTop = keepScroll;
  ctx.updateCurrentPage();
  // 恢复后再渲染一次（字体加载可能改变布局）
  await nextTick();
  ctx.renderNearViewport();
  // 等本次挂载窗口的渲染链全部落盘（真实 canvas 绘制耗时）。
  // 原实现 render=setup 时间、pagesRendered 恒为 0，无法反映渲染瓶颈（modules.md §12）。
  await Promise.allSettled([...ctx.renderChainByPage.values()]);
}

/**
 * 加载 PDF；带滚动恢复。同文件内容重载复用 DOM/页高，换文档才重建。
 *
 * **身份与字节来源分开**（roadmap ㉞）：编译中屏幕上放的是**部分 PDF**（另一个文件），但它
 * 属于**同一篇文档** ⇒ 身份仍取权威路径（首编无权威产物时才用它兜底）。这样换帧不会走
 * "换文档"分支：不重建 canvas DOM、不重置页高、滚动位置不动。
 */
async function loadImpl(ctx: PreviewLoaderDeps, s: LoaderState) {
  const mySeq = ++s.loadSeq;
  const identity = ctx.preview.docIdentity;
  const path = ctx.preview.sourcePath;
  if (!path || !identity) {
    // 没有任何可显示的来源（例如首编在预览态里失败/被中止后退出预览态）：把视图清干净，
    // 否则 `.pages` 会留着上一次的残页、与空态提示同时出现。
    ctx.numPages.value = 0;
    ctx.setLastDocPath("");
    ctx.renderedScale.clear();
    return;
  }
  /** 本次的字节来自**编译中的部分 PDF**（中间趟的产物，与权威 PDF 不可比）。 */
  const isPreviewLoad = ctx.preview.livePreview !== null;
  const keepScroll = ctx.getScrollTop();
  ctx.renderStats.pagesRendered = 0;
  s.pagesReusedThisLoad = 0;
  try {
    const t0 = performance.now();
    const resp = await fetch(convertFileSrc(path));
    const data = await resp.arrayBuffer();
    const tFetch = performance.now();
    const byteLen = data.byteLength;
    ctx.getLoadingTask()?.destroy().catch(() => {});
    // 中文 PDF 的 CMap 字体映射（缺失报 cMapUrl 错误，文字渲染失败）；
    // 必须绝对 URL：worker 内相对路径会基于 worker 脚本 URL（asset 协议）解析导致 404
    ctx.setLoadingTask(
      pdfjsLib.getDocument({
        data,
        cMapUrl: new URL("/pdfjs/cmaps/", document.baseURI).href,
        cMapPacked: true,
      })
    );
    const loaded = await ctx.getLoadingTask()!.promise;
    ctx.setDoc(loaded);
    const tParse = performance.now();
    if (ctx.getUnmounted() || mySeq !== s.loadSeq) return; // 组件已卸载或已被更新的加载取代
    // 切换文档：取消并等待所有在途渲染结束（旧 doc 的 RenderTask 不允许继续写画布）
    await ctx.cancelAllRenders();
    const isSameFile = identity === ctx.getLastDocPath();
    if (!isSameFile) {
      // 换文档：重建 canvas DOM（全新 2D context）并清空页高缓存
      ctx.structuralEpoch.value++;
      ctx.setLastDocPath(identity);
      ctx.pageH1.length = 0;
      ctx.pageH1[0] = 0;
      ctx.prefixH1.length = 0;
      ctx.prefixH1[0] = 0;
    }
    const totalPages = loaded.numPages;
    ctx.numPages.value = totalPages;
    // 草案层：本次 PDF 就是"当前真值" ⇒ 清草案、把缓冲快照设为 diff 基线、后台重建文本行索引
    ctx.clearDraft();
    ctx.syncBaseline();
    void ctx.buildLineIndex(true);
    // 页高数组补足到新总页数（同文件重载保留已有页高 → 布局/滚动稳定）
    if (ctx.pageH1.length < totalPages + 1) ctx.pageH1.length = totalPages + 1;
    // 哪些页需要重绘？
    //   - 换文档 / 页信息不可判定（pages == 0）/ 页数与上次不一致 → **全部重绘**（现状，保守）；
    //   - 同文件 + 页数一致 + 有变化页集合 → **只让变化页失效**，其余页沿用旧 canvas 位图。
    //     安全依据：页哈希相同 ⇒ 页字节等价 ⇒ 页尺寸与内容都不变（页数也一致时不可能错位）。
    //   - **编译中预览**（roadmap ㉞）→ 一律全量重绘：那份字节来自中间趟，`changed_pages` 是相对
    //     上一份**权威** PDF 算的，两者不能混用（混用会把"中间趟的旧页"留在屏幕上）。上一轮若是
    //     预览，本轮（权威产物落地）同样全量重绘，理由相同。
    applyPageReuseImpl(ctx, s, isSameFile, isPreviewLoad, totalPages);
    await renderLoadedImpl(ctx, s, keepScroll);
    if (ctx.getUnmounted()) return; // 卸载后不再写全局/标题
    const tDone = performance.now();
    const timing = {
      reload: mySeq,
      file: path.split(/[\\/]/).pop() || path,
      /** 本次取的是编译中的部分 PDF（roadmap ㉞）——端到端读数的判据之一。 */
      live: isPreviewLoad,
      pages: ctx.numPages.value,
      bytes: byteLen,
      fetch: Math.round(tFetch - t0),
      parse: Math.round(tParse - tFetch),
      render: Math.round(tDone - tParse),
      total: Math.round(tDone - t0),
      pagesRendered: ctx.renderStats.pagesRendered,
      pagesReused: s.pagesReusedThisLoad,
    };
    (window as any).__previewLastReload = timing; // 端到端测试读取
    // A-03：文档标题埋点**只留给开发构建**。生产（Tauri v2）不把 document.title 同步到窗口标题，
    // 用户看不到它；留着只会在最显眼的表面写内部计时。观测通道以 `__previewLastReload` 为准。
    if (import.meta.env.DEV) {
      document.title = `Latteset | reload ${timing.total}ms (fetch ${timing.fetch} parse ${timing.parse} render ${timing.render}) pages ${timing.pages} rendered ${timing.pagesRendered} reused ${timing.pagesReused}${isPreviewLoad ? " LIVE" : ""}`;
    }
    console.log(
      `[preview] reload#${mySeq} ${timing.file}${isPreviewLoad ? "（编译中预览）" : ""} pages=${timing.pages} bytes=${timing.bytes} ` +
        `fetch=${timing.fetch}ms parse=${timing.parse}ms render=${timing.render}ms ` +
        `total=${timing.total}ms pagesRendered=${timing.pagesRendered} pagesReused=${timing.pagesReused}`
    );
  } catch (e) {
    if (ctx.getUnmounted() || mySeq !== s.loadSeq) return; // 已卸载或被取代的加载忽略
    console.error("PDF 加载失败：", e);
  }
}

/** 装配加载编排：持有加载自有状态，返回接线好的 load（薄壳，只做装配与转发）。 */
export function usePreviewLoader(deps: PreviewLoaderDeps) {
  const s: LoaderState = {
    loadSeq: 0,
    lastLoadWasPreview: false,
    pagesReusedThisLoad: 0,
    fittedOnce: false,
  };
  return {
    load: () => loadImpl(deps, s),
  };
}