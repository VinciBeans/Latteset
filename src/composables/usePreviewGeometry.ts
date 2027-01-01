import { computed, ref, type Ref } from "vue";

/** 分页虚拟化窗口：当前挂载的页码范围（前后各 PAGE_WINDOW 页）。 */
export const PAGE_WINDOW = 6;
const PAGE_GAP = 18;   // 页间距（.page-wrap margin-bottom，px）
const PAD_TOP = 18;    // .pages 顶部留白（px，移入顶部占位）
const PAD_BOTTOM = 40; // .pages 底部留白（px，移入底部占位）

export interface PreviewGeometryDeps {
  numPages: Ref<number>;
  scale: Ref<number>;
  container: Ref<HTMLElement | null>;
  pageH1: number[];
  prefixH1: number[];
  mountStart: Ref<number>;
  mountEnd: Ref<number>;
}

/** 内容坐标 y 所在页：返回上边界 ≤ y 的最大页（闭区间二分，O(log N)）。 */
function pageAtYImpl(y: number, N: number, pageTopOf: (n: number) => number): number {
  let lo = 1;
  let hi = N;
  let ans = 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (pageTopOf(mid) <= y) {
      ans = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  return ans;
}

/**
 * 分页虚拟化几何：页高缓存（scale=1）+ 前缀和 → 占位高度、挂载窗口、滚动保持。
 * 逐字自 PreviewPane.vue 外移（模块拆分），语义不变。
 */
export function usePreviewGeometry(deps: PreviewGeometryDeps) {
  const { numPages, scale, container, pageH1, prefixH1, mountStart, mountEnd } = deps;

  /**
   * 布局版本号：每次 pageH1 变化（setHeight 记录/更新页高）时 +1。pageH1/prefixH1 是普通数组，
   * 并非响应式；所有依赖页高的 computed（上/下占位、.page-wrap 高度）引用本 ref 以获得响应式，
   * 使 warmHeights/逐页渲染填入页高时，布局与滚动条能即时重算（否则缩小后释放页高度流失、
   * scrollHeight 变短、滚动条拖不到底）。
   */
  const layoutRev = ref(0);

  /** 取前缀和（缺省 0）。 */
  function pf(i: number): number {
    return prefixH1[i] || 0;
  }
  /** 重建前缀和（O(N)，页高变化时调用；N 数百时开销可忽略）。 */
  function recomputePrefix() {
    const N = numPages.value;
    if (prefixH1.length < N + 1) prefixH1.length = N + 1;
    prefixH1[0] = 0;
    for (let i = 1; i <= N; i++) prefixH1[i] = prefixH1[i - 1] + (pageH1[i] || 0);
  }
  /** 记录第 n 页 scale=1 高度并更新前缀和（幂等：同值跳过）。 */
  function setHeight(n: number, h1: number) {
    if (pageH1[n] === h1) return;
    pageH1[n] = h1;
    recomputePrefix();
    layoutRev.value++; // 页高变化 → 占位 .page-wrap 高度随响应式重算
  }
  /** 第 n 页顶部相对内容区顶部（含顶部留白）的偏移（当前 scale）。 */
  function pageTop(n: number): number {
    return PAD_TOP + pf(n - 1) * scale.value + (n - 1) * PAGE_GAP;
  }
  /** 顶部占位高度：PAD_TOP + 挂载窗口之前所有页（高度 + 间距）。 */
  const topSpacerH = computed(() => {
    void layoutRev.value; // pageH1/prefixH1 变化时重算（布局由页高驱动）
    const last = mountStart.value - 1;
    if (last <= 0) return PAD_TOP;
    return PAD_TOP + pf(last) * scale.value + last * PAGE_GAP;
  });
  /** 底部占位高度：挂载窗口之后所有页（高度 + 间距）+ PAD_BOTTOM。 */
  const bottomSpacerH = computed(() => {
    void layoutRev.value;
    const N = numPages.value;
    const end = mountEnd.value;
    if (end >= N) return PAD_BOTTOM;
    const cnt = N - end;
    return (pf(N) - pf(end)) * scale.value + cnt * PAGE_GAP + PAD_BOTTOM;
  });
  /** .page-wrap 保留高度：= pageH1[n] × scale。即使 canvas 已释放（releasePage 置 0×0）或
   *  re-mount 后尚未重绘，也保留真实页面高度，避免在窗口内的页高度流失 → scrollHeight 变短、
   *  滚动条拖不到底、renderNearViewport 因 0 高矩形误判 near 而把近页 release（PDF 消失）。 */
  function pageWrapHeight(n: number): number {
    void layoutRev.value; // 响应式：页高变化时随之重算
    return Math.round((pageH1[n] || 0) * scale.value);
  }
  /** 需挂载的页码列表（模板 v-for）。 */
  const mountedPages = computed(() => {
    const arr: number[] = [];
    for (let i = mountStart.value; i <= mountEnd.value; i++) arr.push(i);
    return arr;
  });

  /** 由当前滚动位置计算挂载窗口。`scroll` 可指定（加载恢复时用 keepScroll）。 */
  function updateWindow(scroll?: number) {
    const N = numPages.value;
    const c = container.value;
    if (!N || !c) {
      mountStart.value = 1;
      mountEnd.value = N;
      return;
    }
    const st = scroll ?? c.scrollTop;
    const ch = c.clientHeight || 1;
    const first = pageAtYImpl(st, N, pageTop);
    const last = Math.min(N, pageAtYImpl(st + ch, N, pageTop));
    mountStart.value = Math.max(1, first - PAGE_WINDOW);
    mountEnd.value = Math.min(N, last + PAGE_WINDOW);
  }

  return {
    setHeight,
    pageWrapHeight,
    topSpacerH,
    bottomSpacerH,
    mountedPages,
    updateWindow,
  };
}