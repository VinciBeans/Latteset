<!-- PreviewPane（modules.md §9.4）：pdf.js 封装。
   连续分页展示：**分页 DOM 虚拟化**——只挂载视口窗口内的页（前后各 PAGE_WINDOW 页），
   用顶部/底部占位撑住总高度（滚动条稳定），视口感知按需渲染（近处渲染、远处释放）。
   滚动保持：重载前记录滚动，加载后恢复；同文件内容重载保留 pageH1（scale=1 页高）→ 恢复精确。
   canvas 复用：`structuralEpoch` 仅在**缩放/换文档**时 +1 强制重建 canvas DOM（全新 2D context，
   物理排除被取消渲染残留状态）；**同文件内容重载不再重建**，复用 DOM（doRenderPage 每次
   canvas.width= 重置即获全新 context，且 renderPage 串行链已 cancel+await —— 排除黑屏/翻转回归）。
   SyncTeX：高亮 overlay 绘制（跟随对应页）；点击反向定位。
   缩放：工具条 − / % / + / 适应宽度 + Ctrl+滚轮；高亮与反向定位跟随当前缩放。 -->
<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import * as pdfjsLib from "pdfjs-dist";
import { usePreviewStore } from "../stores/preview";
import { useSyncTex } from "../composables/useSyncTex";
import { useDraftLayer } from "../composables/useDraftLayer";
import { usePreviewRenderer } from "../composables/usePreviewRenderer";
import { usePreviewNavigation } from "../composables/usePreviewNavigation";
import { usePreviewGeometry, PAGE_WINDOW } from "../composables/usePreviewGeometry";
import { usePreviewLoader } from "../composables/usePreviewLoader";

const preview = usePreviewStore();
const { inverse } = useSyncTex();

// SyncTeX 提示（roadmap ⑤）自动消失：长时间挂着会变成"常驻噪音"，5s 足够读到
let syncNoteTimer: ReturnType<typeof setTimeout> | undefined;
watch(
  () => preview.syncNote,
  (note) => {
    clearTimeout(syncNoteTimer);
    if (note) syncNoteTimer = setTimeout(() => preview.setSyncNote(null), 5000);
  }
);

pdfjsLib.GlobalWorkerOptions.workerSrc = "/pdfjs/pdf.worker.min.js";

const container = ref<HTMLElement | null>(null);

const scale = ref(1.5);
const SCALE_MIN = 0.5;
const SCALE_MAX = 4;


let doc: pdfjsLib.PDFDocumentProxy | null = null;
let loadingTask: pdfjsLib.PDFDocumentLoadingTask | null = null;
/** 总页数与当前页（响应式：页码指示器展示用）。 */
const numPages = ref(0);
const currentPageIdx = ref(1);
let scrollTop = 0;
/** 组件是否已卸载：在途 load/渲染/点击不再写全局或操作 doc。 */
let unmounted = false;

// ---------- 分页 DOM 引用（模板 ref 回调，仅挂载窗口内的页有值） ----------
const pageEls: (HTMLElement | null)[] = [];
const pageCanvases: (HTMLCanvasElement | null)[] = [];
const pageHighlights: (HTMLElement | null)[] = [];
/**
 * canvas 代次（结构性重建）：**仅缩放 / 换文档（文件路径变化）时 +1**，强制 v-for 重建
 * canvas DOM（全新 2D context，物理排除被取消渲染残留 transform 状态的“黑底/文字反转”）。
 * 同文件内容重载不 +1 → 复用现有 DOM（doRenderPage 每次 canvas.width= 即重置 context）。
 */
const structuralEpoch = ref(0);
/** 上次加载的**文档身份**：判断“同文件内容重载”（复用 DOM/页高） vs “换文档”（重建）。 */
let lastDocPath = "";
/** 插桩统计：本次 reload 实际完成绘制的页数（与渲染引擎共享，doRenderPage 递增）。 */
const renderStats = { pagesRendered: 0 };

// ---------- 页高缓存（scale=1）与前缀和：虚拟化占位 + 窗口计算 + 滚动保持 ----------
/** 各页 scale=1 高度（下标 1..N，0 占位）。同文件内容重载保留 → 布局稳定。 */
const pageH1: number[] = [0];
/** 前缀和：prefixH1[i] = 前 i 页（1..i）scale=1 高度和。 */
const prefixH1: number[] = [0];
/** 虚拟化窗口：当前需挂载的页码范围。 */
const mountStart = ref(1);
const mountEnd = ref(1);

const {
  setHeight,
  pageWrapHeight,
  updateWindow,
  topSpacerH,
  bottomSpacerH,
  mountedPages,
} = usePreviewGeometry({ numPages, scale, container, pageH1, prefixH1, mountStart, mountEnd });

// 草案层（v1）：改动行的近似预览——逐字外移为 useDraftLayer（模块拆分）。
// 依赖 mountedPages / scale（分页/虚拟化节），故接线放在其后（避免 TDZ）。
const {
  setDraftCanvasEl,
  buildLineIndex,
  clearDraft,
  syncBaseline,
} = useDraftLayer({ numPages, scale, mountedPages, getDoc: () => doc, getLastDocPath: () => lastDocPath });

// 渲染引擎（v1）：pdf.js 逐页渲染 / 视口预渲染 / 页高预热——逐字外移为 usePreviewRenderer（模块拆分）。
// 同名解构回组件，所有既有调用点（导航/加载/监听/synctex）零改动。
const {
  renderPage,
  cancelAllRenders,
  renderNearViewport,
  warmHeights,
  knowHeight,
  toPdfPoint,
  renderedScale,
  renderChainByPage,
} = usePreviewRenderer({
  getDoc: () => doc,
  scale,
  numPages,
  container,
  pageEls,
  pageCanvases,
  mountStart,
  mountEnd,
  pageH1,
  setHeight,
  renderStats,
});

// 导航层（v1）：当前页跟踪 / 跳页 / 缩放 / 页码输入——逐字外移为 usePreviewNavigation（模块拆分）。
// 同名解构回组件，所有既有调用点（load/监听/模板）零改动。
const {
  updateCurrentPage,
  setScale,
  fitWidth,
  onPageInput,
  onWheel,
} = usePreviewNavigation({
  getDoc: () => doc,
  scale,
  numPages,
  container,
  pageEls,
  pageH1,
  mountStart,
  mountEnd,
  currentPageIdx,
  structuralEpoch,
  renderedScale,
  SCALE_MIN,
  SCALE_MAX,
  PAGE_WINDOW,
  knowHeight,
  renderPage,
  cancelAllRenders,
  renderNearViewport,
  updateWindow,
});

// 加载编排（v1）：fetch → pdf.js 解析 → 换/同文档判定 → 草案基线 → 复用/重绘判定 → 渲染落定
// ——逐字外移为 usePreviewLoader（模块拆分）。同名解构回组件，调用点（监听/onMounted）零改动。
const { load } = usePreviewLoader({
  getDoc: () => doc,
  setDoc: (d) => {
    doc = d;
  },
  getLoadingTask: () => loadingTask,
  setLoadingTask: (t) => {
    loadingTask = t;
  },
  getUnmounted: () => unmounted,
  getScrollTop: () => scrollTop,
  getLastDocPath: () => lastDocPath,
  setLastDocPath: (p) => {
    lastDocPath = p;
  },
  numPages,
  structuralEpoch,
  currentPageIdx,
  container,
  pageH1,
  prefixH1,
  renderedScale,
  renderChainByPage,
  renderStats,
  cancelAllRenders,
  renderNearViewport,
  warmHeights,
  clearDraft,
  syncBaseline,
  buildLineIndex,
  fitWidth,
  updateCurrentPage,
  updateWindow,
  preview,
});

// pdf-updated → 重载
watch(
  () => preview.reloadKey,
  () => {
    if (container.value) scrollTop = container.value.scrollTop;
    load();
  }
);

// 挂载窗口变化 → 更新 DOM 后按需渲染
watch(mountedPages, async () => {
  await nextTick();
  renderNearViewport();
});

// 高亮 overlay（SyncTeX 正向）：放到对应页的 wrap 内。若目标页不在挂载窗口则临时扩展窗口。
watch(
  () => preview.highlight,
  async (h) => {
    for (const box of pageHighlights) if (box) box.style.display = "none";
    if (!h || !doc) return;
    if (h.page < 1 || h.page > numPages.value) return;
    if (h.page < mountStart.value || h.page > mountEnd.value) {
      const mid = Math.max(1, Math.min(h.page, numPages.value));
      mountStart.value = Math.max(1, mid - PAGE_WINDOW);
      mountEnd.value = Math.min(numPages.value, mid + PAGE_WINDOW);
      await nextTick();
    }
    const box = pageHighlights[h.page];
    const canvas = pageCanvases[h.page];
    if (!box || !canvas) return;
    // 保证该页已渲染（若远离视口则临时渲染；renderPage 现返回 promise，await 等渲染完成 + 页高落定）
    if (renderedScale.get(h.page) !== scale.value) {
      await renderPage(h.page);
      await nextTick(); // 等布局稳定（canvas 尺寸/页高已记录）
    }
    const page = await doc.getPage(h.page);
    // synctex 的 y 从页面顶部起算，pdf.js 的坐标从底部起算——翻转（2026-08 实测）
    const pdfPt = await toPdfPoint(page, h.x, h.y);
    const viewport = page.getViewport({ scale: scale.value });
    const pt = viewport.convertToViewportPoint(pdfPt[0], pdfPt[1]);
    box.style.display = "block";
    box.style.left = `${pt[0] - 25}px`;
    box.style.top = `${pt[1] - 10}px`;
    box.style.width = "50px";
    box.style.height = "20px";
    // 滚动阅读区，使高亮点居中（一次到位：确保目标页及之前页高已知 + 瞬间定位，
    // 避免 smooth 动画中途布局变化导致跳不到位）
    const pageEl = pageEls[h.page];
    const c = container.value;
    if (pageEl && c) {
      for (let p = mountStart.value; p <= h.page; p++) if (!pageH1[p]) await knowHeight(p);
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
);

// 点击 → SyncTeX 反向（modules.md §5.3）
async function onCanvasClick(pageNum: number, e: MouseEvent) {
  if (!doc) return;
  const canvas = pageCanvases[pageNum];
  if (!canvas) return;
  // 卸载期间点击：getPage/inverse 可能拒绝或操作已销毁的 doc → 吞掉并退出（不产生未处理 rejection）。
  try {
    const rect = canvas.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const page = await doc.getPage(pageNum);
    const viewport = page.getViewport({ scale: scale.value });
    const clickPt = viewport.convertToPdfPoint(x, y);
    // pdf.js 坐标底部起算 → synctex 顶部起算（翻转）
    const vp1 = page.getViewport({ scale: 1 });
    await inverse(pageNum, clickPt[0], vp1.height - clickPt[1]);
  } catch (err) {
    if (!unmounted) console.error("SyncTeX 反向定位失败：", err);
  }
}

function onScroll(e: Event) {
  scrollTop = (e.target as HTMLElement).scrollTop;
  updateWindow();
  renderNearViewport();
  updateCurrentPage();
}

function setPageEl(n: number, el: HTMLElement | null) {
  pageEls[n] = el;
}
function setCanvasEl(n: number, el: HTMLCanvasElement | null) {
  pageCanvases[n] = el;
}
function setHighlightEl(n: number, el: HTMLElement | null) {
  pageHighlights[n] = el;
}

/** 容器尺寸变化（面板/窗口缩放）：重算窗口并按需渲染。 */
let resizeObs: ResizeObserver | null = null;
function setupResizeObserver() {
  resizeObs?.disconnect();
  if (!container.value) return;
  resizeObs = new ResizeObserver(() => {
    updateWindow();
    renderNearViewport();
    updateCurrentPage();
  });
  resizeObs.observe(container.value);
}

onMounted(() => {
  setupResizeObserver();
  // `displayPath`：权威产物**或**编译中的部分 PDF（首编时屏幕上先有的是后者）
  if (preview.displayPath) load();
});

onBeforeUnmount(() => {
  unmounted = true;
  clearTimeout(syncNoteTimer);
  resizeObs?.disconnect();
  resizeObs = null;
  // 取消在途渲染任务（避免卸载后仍向已卸载的 canvas 写像素），并显式销毁加载任务
  cancelAllRenders().catch(() => {});
  loadingTask?.destroy().catch(() => {});
  loadingTask = null;
  doc = null;
});
</script>

<template>
  <div class="preview-root">
    <div class="preview-toolbar">
      <button
        class="zoom-btn"
        title="缩小（Ctrl+滚轮）"
        :disabled="scale <= SCALE_MIN"
        @click="setScale(scale - 0.25)"
      >−</button>
      <span class="zoom-pct" title="当前缩放比">{{ Math.round(scale * 100) }}%</span>
      <button
        class="zoom-btn"
        title="放大（Ctrl+滚轮）"
        :disabled="scale >= SCALE_MAX"
        @click="setScale(scale + 0.25)"
      >+</button>
      <span class="toolbar-sep" />
      <button class="zoom-btn fit" title="适应宽度" @click="fitWidth">⤢ 适应宽度</button>
      <span class="page-indicator" v-if="numPages > 0">
        <input
          class="page-input"
          type="number"
          :min="1"
          :max="numPages"
          :value="currentPageIdx"
          :title="`跳转到页（1-${numPages}），回车或失焦跳转`"
          @keydown.enter="onPageInput($event)"
          @change="onPageInput($event)"
        />
        <span class="page-total">/ {{ numPages }}</span>
      </span>
      <!-- SyncTeX 提示（roadmap ⑤）：落到生成文件/同步不可用时的可见反馈，几秒后自动消失 -->
      <span class="sync-note" v-if="preview.syncNote" :title="preview.syncNote">{{ preview.syncNote }}</span>
      <!-- 编译中预览（roadmap ㉞）：屏幕上这份是**部分 PDF**，不是最终产物。只在真的收到帧时出现
           （短编译不会走到这里），因此它同时就是这条能力的"能力位" -->
      <span
        class="live-preview"
        v-if="preview.livePreview"
        title="编译中：这是临时预览（目录/引用可能还没更新），编译结束后会被最终 PDF 取代"
      >编译中预览 · {{ preview.livePreview.pages }} 页</span>
    </div>
    <div ref="container" class="preview-pane" @scroll.passive="onScroll" @wheel="onWheel">
      <div v-if="!preview.displayPath" class="empty">
        <span class="empty-icon">📕</span>
        <span class="empty-title">还没有 PDF</span>
        <span class="empty-hint">打开项目并编译后，PDF 会显示在这里</span>
      </div>
      <div class="pages" v-if="numPages > 0">
        <!-- 顶部占位：撑住窗口之前页面的高度（滚动条稳定） -->
        <div class="spacer" :style="{ height: topSpacerH + 'px' }" />
        <div
          v-for="n in mountedPages"
          :key="`${n}-${structuralEpoch}`"
          class="page-wrap"
          :data-page="n"
          :style="{ height: pageWrapHeight(n) + 'px' }"
          :ref="(el) => setPageEl(n, el as HTMLElement)"
        >
          <canvas :ref="(el) => setCanvasEl(n, el as HTMLCanvasElement)" @click="onCanvasClick(n, $event)" />
          <!-- 草案层（v1）：改动行的近似预览，压在真画面之上；pointer-events: none，不挡点击定位 -->
          <canvas class="draft-layer" :ref="(el) => setDraftCanvasEl(n, el as HTMLCanvasElement)" />
          <div class="highlight" :ref="(el) => setHighlightEl(n, el as HTMLElement)" />
        </div>
        <!-- 底部占位：撑住窗口之后页面的高度 -->
        <div class="spacer" :style="{ height: bottomSpacerH + 'px' }" />
      </div>
    </div>
  </div>
</template>

<style scoped src="../PreviewPane.css"></style>
