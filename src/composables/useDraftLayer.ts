// useDraftLayer（PreviewPane 草案层本地行为，模块拆分：自 PreviewPane.vue 逐字外移）。
//
// 草案层（v1）：把刚改动的那一行近似画回预览。用户改动 → 30ms 去抖 → 在"编译成功后建立的
// PDF 文本行索引"里找到**改动前那一行**的位置 → 在该页 overlay 上白底重绘这一行（带草稿下划线）。
// 下一次 `pdf-updated` 清草案、换真画面。**找不到锚点就静默不画**：这条路径绝不阻塞输入、
// 绝不报错、绝不改真实画面。
//
// 文本行索引与 diff/几何助手在 `services/draftPatch`（含单测）；本 composable 负责状态与编排。
// PDF 文档（doc）与文档身份（lastDocPath）由组件 load 流程持有，经 getter 注入。
//
// 结构：模块级 `*Impl(ctx)` 承载逐字外移的逻辑（每个具名函数 ≤100 行），`useDraftLayer`
// 为薄壳（装配状态 + 接线 watcher + 返回 API）。口径见 docs/archive/research/realtime-preview-cost.md §6。

import type { ComputedRef, Ref } from "vue";
import { onBeforeUnmount, ref, watch } from "vue";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { useEditorStore } from "../stores/editor";
import { usePreviewStore } from "../stores/preview";
import {
  draftGeometry,
  findAnchor,
  firstChangedLine,
  latexToDraftText,
  linesOfPage,
  type PdfLine,
} from "../services/draftPatch";

interface DraftLayerDeps {
  numPages: Ref<number>;
  scale: Ref<number>;
  mountedPages: ComputedRef<number[]>;
  getDoc: () => PDFDocumentProxy | null;
  getLastDocPath: () => string;
}

/** 一条草案：在哪一页、PDF 用户空间坐标、覆盖宽、字号、近似文本。 */
interface DraftLine {
  page: number;
  x: number;
  y: number;
  w: number;
  size: number;
  text: string;
}

interface DraftCtx extends DraftLayerDeps {
  editor: ReturnType<typeof useEditorStore>;
  /** 上次成功编译时活动缓冲的快照（逐行 diff 的基线）。 */
  compiledText: string;
  /** 各页文本行索引（PDF 用户空间坐标）。 */
  lineIndex: PdfLine[];
  /** 索引对应的 PDF 路径。 */
  indexDocPath: string;
  indexBuilding: boolean;
  draft: DraftLine | null;
  /** 草案变化 → 触发重画（overlay 是命令式 canvas）。 */
  draftEpoch: Ref<number>;
  pageDraftCanvases: (HTMLCanvasElement | null)[];
  draftTimer: ReturnType<typeof setTimeout> | undefined;
  /** 最近一次"缓冲变更 → 草案可见"的毫秒数（插桩：验收与诊断用）。 */
  lastDraftLatencyMs: number;
}

function setDraftCanvasElImpl(ctx: DraftCtx, n: number, el: HTMLCanvasElement | null) {
  ctx.pageDraftCanvases[n] = el;
}

/** 把 diff 基线设为当前活动缓冲（编译结束 / 文档加载时调用）。 */
function syncBaselineImpl(ctx: DraftCtx) {
  ctx.compiledText = ctx.editor.buffers.get(ctx.editor.activePath ?? "") ?? "";
}

/** 建立文本行索引（后台做；换文档或内容重载后重建）。失败静默 ⇒ 草案层自动停用。 */
async function buildLineIndexImpl(ctx: DraftCtx, force = false) {
  const doc = ctx.getDoc();
  if (!doc || ctx.indexBuilding) return;
  if (!force && ctx.indexDocPath === ctx.getLastDocPath()) return;
  ctx.indexBuilding = true;
  const target = ctx.getLastDocPath();
  const total = ctx.numPages.value;
  try {
    ctx.lineIndex.length = 0;
    const t0 = performance.now();
    for (let i = 1; i <= total; i++) {
      const page = await doc.getPage(i);
      const tc = await page.getTextContent();
      const items = tc.items as unknown as Parameters<typeof linesOfPage>[1];
      ctx.lineIndex.push(...linesOfPage(i, items));
    }
    ctx.indexDocPath = target;
    console.debug(
      `[draft] 文本行索引就绪：${ctx.lineIndex.length} 行 / ${total} 页，${Math.round(performance.now() - t0)}ms`
    );
  } catch (e) {
    console.debug("[draft] 文本行索引构建失败（草案层停用）：", e);
  } finally {
    ctx.indexBuilding = false;
  }
}

/** 清掉草案（不动真实画面）。 */
function clearDraftImpl(ctx: DraftCtx) {
  ctx.draft = null;
  for (const c of ctx.pageDraftCanvases) {
    if (!c) continue;
    const ctx2 = c.getContext("2d");
    if (ctx2) ctx2.clearRect(0, 0, c.width, c.height);
  }
  ctx.draftEpoch.value++;
}

/** 把草案画到对应页的 overlay 上（该页未挂载 ⇒ 什么都不做，等挂载再画）。 */
async function paintDraftImpl(ctx: DraftCtx) {
  const doc = ctx.getDoc();
  if (!ctx.draft || !doc) return;
  const draft = ctx.draft;
  const canvas = ctx.pageDraftCanvases[draft.page];
  if (!canvas) return;
  const page = await doc.getPage(draft.page);
  const viewport = page.getViewport({ scale: ctx.scale.value });
  const dpr = window.devicePixelRatio || 1;
  const pw = Math.floor(viewport.width * dpr);
  const ph = Math.floor(viewport.height * dpr);
  if (canvas.width !== pw || canvas.height !== ph) {
    canvas.width = pw;
    canvas.height = ph;
    canvas.style.width = `${viewport.width}px`;
    canvas.style.height = `${viewport.height}px`;
  }
  const c2d = canvas.getContext("2d");
  if (!c2d) return;
  c2d.setTransform(dpr, 0, 0, dpr, 0, 0);
  c2d.clearRect(0, 0, viewport.width, viewport.height);
  const [cx, cy] = viewport.convertToViewportPoint(draft.x, draft.y);
  const s = viewport.scale;
  const sizePx = draft.size * s;
  // 白底盖住原行（纸是白的；上下各留 ~30% 字高）
  c2d.fillStyle = "#ffffff";
  c2d.fillRect(cx - 2, cy - sizePx * 1.05, draft.w * s + 4, sizePx * 1.45);
  // 画新行（草稿允许字形不同：找不到 PDF 内嵌字体就用系统字体栈）
  c2d.fillStyle = "#1c1a24";
  c2d.font = `${sizePx}px "Microsoft YaHei", "Noto Sans CJK SC", "Songti SC", serif`;
  c2d.textBaseline = "alphabetic";
  const maxW = Math.max(viewport.width - cx - 4, 20);
  let text = draft.text.replace(/\s+/g, " ").trim();
  if (c2d.measureText(text).width > maxW) {
    while (text.length > 1 && c2d.measureText(`${text}…`).width > maxW) text = text.slice(0, -1);
    text = `${text}…`;
  }
  c2d.fillText(text, cx, cy);
  // 草稿标记：细下划线（明确"这一行是近似预览"，非最终排版）
  const lineW = Math.min(Math.max(c2d.measureText(text).width, 8), maxW);
  c2d.strokeStyle = "rgba(var(--blueberry-rgb), 0.55)";
  c2d.lineWidth = 1;
  c2d.beginPath();
  c2d.moveTo(cx, cy + sizePx * 0.2);
  c2d.lineTo(cx + lineW, cy + sizePx * 0.2);
  c2d.stroke();
}

/** 缓冲变更 → 计算并绘制草案（去抖 30ms；任何一步失败都静默）。 */
function scheduleDraftImpl(ctx: DraftCtx) {
  clearTimeout(ctx.draftTimer);
  const t0 = performance.now();
  ctx.draftTimer = setTimeout(() => {
    const doc = ctx.getDoc();
    const path = ctx.editor.activePath;
    // 诊断插桩（静默失败必须可观测；口径见 docs/archive/research/realtime-preview-cost.md）
    const dbg = {
      fired: true,
      path: path ?? null,
      hasDoc: !!doc,
      idx: ctx.lineIndex.length,
      compiledLen: ctx.compiledText.length,
      curLen: 0,
      changed: null as number | null,
      anchor: null as number | null,
      reason: "" as string,
    };
    (window as unknown as Record<string, unknown>).__lattesetDraftDbg = dbg;
    if (!path || !doc || ctx.lineIndex.length === 0) {
      dbg.reason = `bail:path=${!!path},doc=${!!doc},idx=${ctx.lineIndex.length}`;
      return;
    }
    const cur = ctx.editor.buffers.get(path) ?? "";
    dbg.curLen = cur.length;
    const changed = firstChangedLine(ctx.compiledText, cur);
    if (!changed) {
      dbg.reason = "bail:no-diff";
      if (ctx.draft) clearDraftImpl(ctx);
      return;
    }
    dbg.changed = changed.lineNo;
    const anchor = findAnchor(ctx.lineIndex, changed.oldLine);
    if (!anchor) {
      dbg.reason = `bail:no-anchor(oldLine=${changed.oldLine.slice(0, 24)})`;
      if (ctx.draft) clearDraftImpl(ctx);
      return;
    }
    dbg.anchor = anchor.page;
    // **近似成排版结果的样子**再画：直接画源码会把公式显示成 `$E = mc^2$` 这种代码状态
    // （真机反馈的毛病）。全无可近似内容（纯标记行/纯注释）⇒ 不画，而不是把源码糊上去。
    const draftText = latexToDraftText(changed.newLine);
    if (!draftText) {
      dbg.reason = "bail:no-drawable-text";
      if (ctx.draft) clearDraftImpl(ctx);
      return;
    }
    const avgCharW = anchor.text.length > 0 ? anchor.w / anchor.text.length : anchor.size * 0.5;
    const g = draftGeometry(anchor, draftText, avgCharW);
    ctx.draft = {
      page: anchor.page,
      x: anchor.x,
      y: anchor.y,
      w: g.coverW,
      size: g.size,
      text: draftText,
    };
    ctx.draftEpoch.value++;
    void paintDraftImpl(ctx);
    ctx.lastDraftLatencyMs = performance.now() - t0;
    (window as unknown as Record<string, unknown>).__lattesetDraftMs = Math.round(ctx.lastDraftLatencyMs);
    dbg.reason = "ok";
    console.debug(`[draft] 改动→草案可见 ${Math.round(ctx.lastDraftLatencyMs)}ms（第 ${anchor.page} 页）`);
  }, 30);
}

/**
 * 草案层（PreviewPane 专用）。`doc`/`lastDocPath` 由组件 load 流程持有，经 `getDoc`/`getLastDocPath`
 * 注入；`numPages`/`scale`/`mountedPages` 为组件响应式源。返回的 API 供组件模板 ref 回调与 load 接线。
 */
export function useDraftLayer(deps: DraftLayerDeps) {
  const editor = useEditorStore();
  const preview = usePreviewStore();
  const ctx: DraftCtx = {
    ...deps,
    editor,
    compiledText: "",
    lineIndex: [],
    indexDocPath: "",
    indexBuilding: false,
    draft: null,
    draftEpoch: ref(0),
    pageDraftCanvases: [],
    draftTimer: undefined,
    lastDraftLatencyMs: 0,
  };

  // ---------- 草案层接线（依赖 mountedPages / scale，由调用方注入，避免 TDZ） ----------
  /** 缓冲变更（活动文件）→ 计划草案。 */
  watch(
    () => editor.buffers.get(editor.activePath ?? ""),
    (v) => {
      if (v !== undefined) scheduleDraftImpl(ctx);
    }
  );
  /** 编译结束（重载或跳过重载）⇒ 草案让位给真画面，并刷新 diff 基线。 */
  watch([() => preview.reloadKey, () => preview.skippedReloads], () => {
    clearDraftImpl(ctx);
    syncBaselineImpl(ctx);
  });
  /** 页挂载窗口 / 缩放变化 ⇒ 草案按新坐标重画（未挂载时 paintDraft 自己跳过）。 */
  watch([deps.mountedPages, () => deps.scale.value, ctx.draftEpoch], () => {
    if (ctx.draft) void paintDraftImpl(ctx);
  });
  onBeforeUnmount(() => clearTimeout(ctx.draftTimer));

  return {
    setDraftCanvasEl: (n: number, el: HTMLCanvasElement | null) => setDraftCanvasElImpl(ctx, n, el),
    buildLineIndex: (force = false) => buildLineIndexImpl(ctx, force),
    clearDraft: () => clearDraftImpl(ctx),
    syncBaseline: () => syncBaselineImpl(ctx),
  };
}