// PreviewToolbar：PreviewPane 工具条子组件（模块拆分自 PreviewPane.vue，行为等价）。

<script setup lang="ts">
// PreviewToolbar（模块拆分：自 PreviewPane.vue 逐字外移）：预览工具条——缩放 / 适应宽度 /
// 页码跳转 / SyncTeX 提示 / 编译中预览。纯展示 + 事件转发，业务动作经 emits 交回 PreviewPane；
// syncNote / livePreview 直接取自 preview store。缩放上下限由父组件注入（与导航层共用同一常量）。
import { usePreviewStore } from "../stores/preview";

defineProps<{
  scale: number;
  scaleMin: number;
  scaleMax: number;
  numPages: number;
  currentPageIdx: number;
}>();

const emit = defineEmits<{
  zoom: [delta: number];
  fit: [];
  pageJump: [event: Event];
}>();

const preview = usePreviewStore();
</script>

<template>
  <div class="preview-toolbar">
    <button
      class="zoom-btn"
      title="缩小（Ctrl+滚轮）"
      :disabled="scale <= scaleMin"
      @click="emit('zoom', -0.25)"
    >−</button>
    <span class="zoom-pct" title="当前缩放比">{{ Math.round(scale * 100) }}%</span>
    <button
      class="zoom-btn"
      title="放大（Ctrl+滚轮）"
      :disabled="scale >= scaleMax"
      @click="emit('zoom', 0.25)"
    >+</button>
    <span class="toolbar-sep" />
    <button class="zoom-btn fit" title="适应宽度" @click="emit('fit')">⤢ 适应宽度</button>
    <span class="page-indicator" v-if="numPages > 0">
      <input
        class="page-input"
        type="number"
        :min="1"
        :max="numPages"
        :value="currentPageIdx"
        :title="`跳转到页（1-${numPages}），回车或失焦跳转`"
        @keydown.enter="emit('pageJump', $event)"
        @change="emit('pageJump', $event)"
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
</template>

<style scoped>
.preview-toolbar {
  display: flex; align-items: center; gap: 6px;
  flex: 0 0 auto;
  height: 32px; padding: 0 10px;
  background: var(--card);
  border-bottom: 1.5px solid var(--line);
}
.zoom-btn {
  display: inline-flex; align-items: center; justify-content: center;
  min-width: 26px; height: 22px;
  padding: 0 8px;
  background: var(--card);
  border: 1.5px solid var(--line);
  border-radius: 6px;
  color: var(--ink);
  font-size: 13px; font-weight: 600;
  cursor: pointer;
  transition: background 0.12s, border-color 0.12s, color 0.12s;
}
.zoom-btn:hover:not(:disabled) { border-color: var(--blueberry); color: var(--blueberry); background: rgba(var(--blueberry-rgb), 0.06); }
.zoom-btn:disabled { opacity: 0.4; cursor: default; }
.zoom-btn.fit { font-size: 11.5px; font-weight: 550; }
.zoom-pct {
  min-width: 44px;
  text-align: center;
  font-family: var(--mono);
  font-size: 11.5px;
  color: var(--ink-dim);
}
.toolbar-sep { width: 1.5px; height: 14px; background: var(--line-soft); margin: 0 2px; }
/* SyncTeX 提示：靠右、单行省略，避免顶掉分页指示器 */
.sync-note {
  margin-left: 10px;
  flex: 1 1 auto;
  min-width: 0;
  padding: 2px 9px;
  border-radius: 5px;
  background: var(--tint-mango-weak);
  color: var(--warn-ink);
  font-size: 11.5px;
  overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
}
/* 编译中预览（roadmap ㉞）：进度语义用信息色（与状态栏"排版中"同族），与 sync-note 的警示色区分开 */
.live-preview {
  margin-left: 10px;
  padding: 2px 9px;
  border-radius: 5px;
  background: var(--tint-blueberry-weak);
  color: var(--blueberry);
  font-size: 11.5px;
  white-space: nowrap;
}
.page-indicator {
  margin-left: auto;
  display: inline-flex; align-items: center; gap: 4px;
  font-family: var(--mono);
  font-size: 11.5px;
  color: var(--ink-faint);
}
.page-input {
  width: 40px; height: 22px;
  padding: 0 4px;
  border: 1.5px solid var(--line);
  border-radius: 6px;
  background: var(--card);
  color: var(--ink);
  font-family: var(--mono);
  font-size: 11.5px;
  text-align: center;
  outline: none;
  transition: border-color 0.12s;
}
.page-input:focus { border-color: var(--blueberry); }
.page-input::-webkit-inner-spin-button,
.page-input::-webkit-outer-spin-button { -webkit-appearance: none; margin: 0; }
.page-total { color: var(--ink-faint); }
</style>
