<script setup lang="ts">
// 状态栏提示区：设置一次性提示 + 编译期运行时提示 + 展开全文浮层（C-02）。
// （模块拆分：自 StatusBar.vue 逐字外移——两类提示 chip 与浮层作为一个区域同行；
//   提示直接读 settings/notices store；「展开问题面板」经 emit 转发给 StatusBar。）
import { computed, ref } from "vue";
import { useSettingsStore } from "../stores/settings";
import { useNoticesStore } from "../stores/notices";

const emit = defineEmits<{ (e: "expand-problems"): void }>();
const settings = useSettingsStore();
const notices = useNoticesStore();

/**
 * 设置里的一次性提示（后端 `Settings.notices`，如"引擎已统一为 Tectonic，原引擎设置不再生效"）。
 *
 * 与下面的运行时提示**分开**：这些是落盘的，点击 = `dismiss_notice` 写盘，点掉就再也不回来。
 */
const persistentNotices = computed(() => settings.settings?.notices ?? []);

/**
 * 编译期的**运行时**提示（`compile-notice` 事件 → noticesStore）：非持久、不落盘。
 * 点击**不再清空**（C-02）：长提示会被 chip 截断，点开看全文并展开「问题」面板；清空交给编译期结束或后续交互。
 */
const runtimeNotices = computed(() => notices.runtime);

async function dismissNotice(id: string) {
  try {
    await settings.update({ dismiss_notice: id });
  } catch (e) {
    console.error("关闭提示失败：", e);
  }
}
// ---- C-02 运行时提示：点击展开全文 + 展开「问题」面板，不销毁 ----
const expandedNotice = ref<number | null>(null);
function toggleRuntimeNotice(i: number) {
  expandedNotice.value = expandedNotice.value === i ? null : i;
  if (expandedNotice.value !== null) emit("expand-problems");
}
</script>

<template>
    <!-- 设置里的一次性提示（后端 Settings.notices）：点击 = dismiss_notice 写盘，点掉后不再出现。
         与错误列表分开：它不是错误（例如"引擎已统一为 Tectonic"），不该进 ErrorList。 -->
    <span
      v-for="n in persistentNotices"
      :key="n.id"
      class="notice"
      :class="n.level === 'warning' ? 'warn' : 'info'"
      :title="`${n.message}（点击关闭）`"
      @click="dismissNotice(n.id)"
    >
      {{ n.message }}
    </span>
    <!-- 编译期运行时提示（compile-notice 事件）：非持久、不落盘；点击展开全文，不销毁（C-02） -->
    <span
      v-for="(text, i) in runtimeNotices"
      :key="`${i}-${text}`"
      class="notice info runtime"
      :class="{ expanded: expandedNotice === i }"
      :aria-expanded="expandedNotice === i"
      :title="`${text}（点击展开全文）`"
      @click="toggleRuntimeNotice(i)"
    >
      {{ text }}
    </span>
    <!-- C-02：点开的运行时提示全文（chip 本身被截断，这里完整显示） -->
    <div
      v-if="expandedNotice !== null && runtimeNotices[expandedNotice]"
      class="notice-pop"
      data-testid="notice-popover"
      @click="expandedNotice = null"
    >
      {{ runtimeNotices[expandedNotice] }}
      <span class="notice-pop-hint">（点击关掉）</span>
    </div>
</template>

<style scoped>
/* 提示 chip（形状照 .open-error）：info 中性、warning 琥珀。
   设置里的一次性提示点击 = dismiss_notice 写盘；运行时提示点击 = 展开全文（C-02）、不清空（虚线框提示"不落盘"）。 */
.notice {
  cursor: pointer;
  max-width: 30%;
  overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  padding: 2px 9px;
  border-radius: 5px;
  font-weight: 600;
}
.notice.info { background: var(--card-2, rgba(0, 0, 0, 0.05)); color: var(--ink-dim); }
.notice.warn { background: var(--tint-mango); color: var(--warn-ink); }
.notice.runtime { border: 1px dashed var(--line); }
.notice:hover { filter: brightness(0.97); }
/* 运行时提示被截断：点开看全文（C-02）；chip 本身保持单行 */
.notice-pop {
  position: absolute;
  right: 120px;
  bottom: 31px;
  z-index: 80;
  max-width: 60%;
  padding: 8px 11px;
  background: var(--card);
  border: 1.5px solid var(--line);
  border-radius: var(--radius-sm);
  box-shadow: var(--shadow-hard-big);
  color: var(--ink);
  font-weight: 550;
  line-height: 1.5;
  white-space: normal;
  cursor: pointer;
}
.notice-pop-hint { color: var(--ink-faint); font-weight: 400; }
</style>
