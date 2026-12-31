<!-- StatusBar（modules.md §9.4）：编译状态 / 引擎 / 提示 chip / 行列号 / 编译模式 / 冲突提示。
     另含「未确定根文件」入口（roadmap P0-②-1）：弹窗被关掉后仍可从这里重新打开选择器。 -->
<script setup lang="ts">
import { computed, ref } from "vue";
import { useCompileStore } from "../stores/compile";
import { useEditorStore } from "../stores/editor";
import { useProjectStore } from "../stores/project";
import { usePreviewStore } from "../stores/preview";
import ConfirmDialog from "./ConfirmDialog.vue";
import CompileModeMenu from "./CompileModeMenu.vue";
import StatusBarNotices from "./StatusBarNotices.vue";
import type { CompilePhase } from "../bindings";

defineProps<{ cursorLine: number; cursorCol: number }>();
const emit = defineEmits<{ (e: "pick-root"): void; (e: "expand-problems"): void }>();

const compile = useCompileStore();
const editor = useEditorStore();
const project = useProjectStore();
const preview = usePreviewStore();

/** 唯一引擎（ADR-0015）：不读设置、不拉清单——没有"当前是哪个引擎"这回事。 */
const ENGINE_NAME = "Tectonic";

/** 项目已打开但未确定根文件 → 显示可点击提示（否则不会触发任何编译）。 */
const needsRootFile = computed(() => !!project.project && !project.project.root_file);
/** 没打开项目时 phase 没有意义（后端相位没有 idle）⇒ 不渲染 phase chip。 */
const projectOpen = computed(() => !!project.project);

const PHASE_TEXT: Record<CompilePhase, string> = {
  queued: "排队中…",
  running: "排版中…",
  success: "就绪",
  failed: "失败",
};

/**
 * 未编译态（A-01）：`phase` 初值是 `success`，未编译时不能显示"就绪"。
 * 编译进行中（queued/running）优先显示进行态；其余按 `hasCompiled` 区分「未编译」与终态。
 */
const phaseText = computed(() => {
  if (compile.phase === "queued" || compile.phase === "running") return PHASE_TEXT[compile.phase];
  return compile.hasCompiled ? PHASE_TEXT[compile.phase] : "未编译";
});
const phaseClass = computed(() =>
  compile.hasCompiled || compile.phase === "queued" || compile.phase === "running"
    ? compile.phase
    : "idle",
);

const kindText = computed(() => {
  switch (compile.kind) {
    case "timeout": return "· 超时";
    case "content_error": return "· 内容错误";
    case "aborted": return "· 已终止";
    default: return "";
  }
});

// ---- A-11 外部修改：采用磁盘版本前二次确认（会覆盖未保存的本地修改）----
const conflictPath = ref<string | null>(null);
const conflictBusy = ref(false);
const conflictName = computed(() => conflictPath.value?.split("/").pop() ?? "");

function askAcceptExternal(path: string) {
  conflictPath.value = path;
}

async function confirmAcceptExternal() {
  const path = conflictPath.value;
  if (!path || conflictBusy.value) return;
  conflictBusy.value = true;
  try {
    await editor.acceptExternal(path);
    conflictPath.value = null;
  } catch (e) {
    console.error("采用磁盘版本失败：", e);
  } finally {
    conflictBusy.value = false;
  }
}

</script>

<template>
  <div class="status-bar">
    <span v-if="projectOpen" class="phase" :class="phaseClass">
      <span class="phase-dot" />
      {{ phaseText }}{{ kindText }}
    </span>
    <!-- D3（2026-09-14）：当前引擎常驻可见。唯一引擎（ADR-0015）后名字是常量，但"用的是哪个引擎"仍要讲清楚 -->
    <span class="engine" :title="`当前引擎：${ENGINE_NAME}${compile.draft ? '（当前 PDF 为草稿编译）' : ''}`">
      {{ ENGINE_NAME }}
    </span>
    <!-- 流式进度（A-04）：编译中预览已显示「N 页」时这里不再重复 -->
    <span v-if="compile.phase === 'running' && compile.pages > 0 && !preview.livePreview" class="pages">
      已排版 {{ compile.pages }} 页
    </span>
    <span
      v-if="compile.draft"
      class="draft"
      title="草稿编译：引用可能落后，停手后自动补全"
    >
      引用待更新
    </span>
    <span
      v-if="needsRootFile"
      class="needs-root"
      title="尚未指定根文件，点击选择要编译的 .tex 文件"
      @click="$emit('pick-root')"
    >
      尚未指定根文件 · 点击选择
    </span>
    <span
      v-for="p in editor.externalConflict"
      :key="p"
      class="conflict"
      title="文件已被外部修改，点击查看并选择是否采用磁盘版本"
      @click="askAcceptExternal(p)"
    >
      外部修改：{{ p.split("/").pop() }}
    </span>
    <!-- 打开文件失败（roadmap ㉓：非 UTF-8 源文件等）——此前只有 console.error，点了没反应 -->
    <span
      v-if="editor.openError"
      class="open-error"
      :title="editor.openError"
      @click="editor.openError = null"
    >
      {{ editor.openError }}
    </span>
    <StatusBarNotices @expand-problems="emit('expand-problems')" />
    <span class="spacer" />
    <span class="cursor">
      <span class="cursor-file">{{ editor.activeTab?.name ?? "" }}</span>
      <span class="cursor-pos">Ln {{ cursorLine }}, Col {{ cursorCol }}</span>
    </span>
    <CompileModeMenu />
    <!-- A-11：采用磁盘版本 = 放弃本地修改，必须二次确认 -->
    <ConfirmDialog
      v-if="conflictPath"
      title="采用磁盘上的版本？"
      :lines="[
        `磁盘上的 ${conflictName} 比编辑器里的新。`,
        '采用磁盘版本会覆盖你未保存的修改，且无法撤销。',
      ]"
      confirm-label="采用磁盘版本"
      :busy="conflictBusy"
      @confirm="confirmAcceptExternal"
      @cancel="conflictPath = null"
    />
  </div>
</template>

<style scoped>
.status-bar {
  position: relative;
  display: flex; align-items: center; gap: 12px;
  height: 27px; padding: 0 14px;
  background: var(--card);
  border-top: 1.5px solid var(--line);
  color: var(--ink-dim);
  font-size: 11.5px;
  flex: 0 0 auto;
}
.phase {
  display: inline-flex; align-items: center; gap: 7px;
  padding: 0 11px; height: 19px;
  border-radius: 10px;
  background: var(--tint-blueberry);
  color: var(--blueberry);
  font-weight: 600;
}
.phase-dot { width: 6px; height: 6px; border-radius: 50%; background: currentColor; }
.phase.success { background: rgba(var(--mint-rgb), 0.12); color: var(--ok-ink); }
/* 未编译（A-01）：中性灰，不能给"已通过"的绿色暗示 */
.phase.idle { background: var(--card-2); color: var(--ink-faint); }
.phase.failed { background: var(--tint-coral-weak); color: var(--danger-ink); }
.phase.queued { background: var(--tint-mango-weak); color: var(--warn-ink-alt); }
.phase.running .phase-dot { animation: bounce 0.9s ease-in-out infinite; }
@keyframes bounce { 50% { transform: translateY(-2px); } }
/* 流式进度（阶段 2）：编译中已排版页数（非权威中间态，只在排版中显示） */
.pages {
  background: var(--tint-blueberry-weak);
  color: var(--ink-dim);
  padding: 2px 9px;
  border-radius: 5px;
  font-variant-numeric: tabular-nums;
}
.conflict {
  cursor: pointer;
  background: var(--tint-coral);
  color: var(--danger-ink);
  padding: 2px 9px;
  border-radius: 5px;
}
/* 草稿编译提示（roadmap ㉘）：编辑期单趟出图，目录/引用页码可能落后一趟 */
.engine {
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--tint-blueberry);
  color: var(--blueberry);
  font-size: 11.5px;
  font-weight: 600;
}
.draft {  background: var(--tint-mango);
  color: var(--warn-ink);
  padding: 2px 9px;
  border-radius: 5px;
  font-weight: 600;
}
/* 未确定根文件：可点击入口（点击打开根文件选择器） */
.needs-root {
  cursor: pointer;
  background: var(--tint-mango);
  color: var(--warn-ink);
  padding: 2px 9px;
  border-radius: 5px;
  font-weight: 600;
}
.needs-root:hover { background: rgba(var(--mango-rgb), 0.3); }
/* 打开文件失败：一条可读的错误（点一下关掉） */
.open-error {
  cursor: pointer;
  max-width: 60%;
  overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  background: var(--tint-coral);
  color: var(--danger-ink);
  padding: 2px 9px;
  border-radius: 5px;
  font-weight: 600;
}
.spacer { flex: 1; }
.cursor { display: inline-flex; align-items: center; gap: 9px; }
.cursor-file { color: var(--ink); font-family: var(--mono); max-width: 320px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cursor-pos { font-family: var(--mono); color: var(--ink-faint); }

@media (prefers-reduced-motion: reduce) {
  .phase.running .phase-dot { animation: none; }
}
</style>
