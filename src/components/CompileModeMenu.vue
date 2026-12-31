<script setup lang="ts">
// 编译模式入口菜单（A-12：带可见说明的菜单，title 只作补充）。
// （模块拆分：自 StatusBar.vue 逐字外移——模板/逻辑/样式作为一个 widget 同行；
//   零 props/emits：直接读写 settings store。）
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { useSettingsStore } from "../stores/settings";
import type { CompileMode } from "../bindings";

const settings = useSettingsStore();

const isContinuous = computed(() => settings.settings?.compile.mode === "continuous");
// ---- A-12 编译模式：可见说明的菜单（title 只作补充）----
const MODE_OPTIONS: { value: CompileMode; label: string; hint: string }[] = [
  { value: "continuous", label: "连续编译", hint: "编辑停顿后自动编译（防抖时长在设置里）" },
  { value: "on_save", label: "保存时编译", hint: "点「编译」或保存文件时编译" },
];
const currentMode = computed<CompileMode>(() => settings.settings?.compile.mode ?? "continuous");
const modeLabel = computed(
  () => MODE_OPTIONS.find((m) => m.value === currentMode.value)?.label ?? "连续编译",
);
const modeMenuOpen = ref(false);
const modeWrap = ref<HTMLElement | null>(null);
const modeButton = ref<HTMLButtonElement | null>(null);
const modeMenu = ref<HTMLElement | null>(null);

/** 打开菜单并把焦点交给第一项（A-12：键盘可达）。 */
async function openModeMenu() {
  modeMenuOpen.value = true;
  await nextTick();
  modeMenu.value?.querySelector<HTMLButtonElement>(".mode-item")?.focus();
}

function closeModeMenu(refocus = false) {
  modeMenuOpen.value = false;
  if (refocus) modeButton.value?.focus();
}

/** 菜单内键盘导航：上下/Home/End 移动焦点，Esc 关闭并把焦点还给按钮。 */
function onModeMenuKeydown(e: KeyboardEvent) {
  const items = Array.from(
    modeMenu.value?.querySelectorAll<HTMLButtonElement>(".mode-item") ?? [],
  );
  if (items.length === 0) return;
  const idx = items.indexOf(document.activeElement as HTMLButtonElement);
  if (e.key === "Escape") {
    e.preventDefault();
    closeModeMenu(true);
  } else if (e.key === "ArrowDown") {
    e.preventDefault();
    items[(Math.max(idx, 0) + 1) % items.length].focus();
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    items[(idx - 1 + items.length) % items.length].focus();
  } else if (e.key === "Home") {
    e.preventDefault();
    items[0].focus();
  } else if (e.key === "End") {
    e.preventDefault();
    items[items.length - 1].focus();
  }
}

/** 点击菜单外部即关闭（不吞掉点击本身，交给原目标处理）。 */
function onDocPointerDown(e: Event) {
  if (!modeMenuOpen.value) return;
  const target = e.target as Node | null;
  if (modeWrap.value && target && modeWrap.value.contains(target)) return;
  closeModeMenu();
}

onMounted(() => document.addEventListener("pointerdown", onDocPointerDown));
onBeforeUnmount(() => document.removeEventListener("pointerdown", onDocPointerDown));

async function chooseMode(mode: CompileMode) {
  closeModeMenu(true);
  if (currentMode.value === mode) return;
  await settings.update({ mode });
}
</script>

<template>
    <!-- A-12：编译模式入口 = 带可见说明的菜单（title 只作补充） -->
    <div ref="modeWrap" class="mode-wrap">
      <button
        ref="modeButton"
        class="mode"
        :class="{ on: isContinuous }"
        aria-haspopup="menu"
        :aria-expanded="modeMenuOpen"
        :title="`当前：${modeLabel}（点击查看其它编译模式）`"
        @click="modeMenuOpen ? closeModeMenu() : openModeMenu()"
      >
        {{ modeLabel }}
      </button>
      <div
        v-if="modeMenuOpen"
        ref="modeMenu"
        class="mode-menu"
        role="menu"
        aria-label="编译模式"
        @keydown="onModeMenuKeydown"
      >
        <button
          v-for="m in MODE_OPTIONS"
          :key="m.value"
          class="mode-item"
          role="menuitemradio"
          :aria-checked="currentMode === m.value"
          :class="{ on: currentMode === m.value }"
          @click="chooseMode(m.value)"
        >
          <span class="mode-item-label">{{ m.label }}</span>
          <span class="mode-item-hint">{{ m.hint }}</span>
        </button>
      </div>
    </div>
</template>

<style scoped>
.mode {
  display: inline-flex; align-items: center;
  padding: 2px 11px;
  background: transparent;
  border: 1.5px solid var(--line);
  border-radius: 6px;
  color: var(--ink-dim);
  font-size: 11px; font-weight: 550;
  cursor: pointer;
  transition: all 0.15s;
}
.mode:hover { border-color: var(--blueberry); color: var(--ink); }
.mode.on { border-color: var(--blueberry); color: var(--blueberry); background: var(--tint-blueberry-weak); }
/* 编译模式菜单（A-12）：两个选项各自的说明可见，title 只作补充 */
.mode-wrap { position: relative; flex: 0 0 auto; }
.mode-menu {
  position: absolute;
  right: 0;
  bottom: 31px;
  z-index: 90;
  width: 268px;
  padding: 5px;
  background: var(--card);
  border: 1.5px solid var(--line);
  border-radius: var(--radius-sm);
  box-shadow: var(--shadow-hard-big);
}
.mode-item {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 2px;
  width: 100%;
  padding: 6px 9px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--ink-dim);
  text-align: left;
  cursor: pointer;
  font-family: inherit;
}
.mode-item:hover { background: var(--card-2); }
.mode-item.on { background: var(--tint-blueberry-weak); color: var(--blueberry); }
.mode-item-label { font-size: 12px; font-weight: 650; }
.mode-item-hint { font-size: 11px; color: var(--ink-faint); }
.mode-item.on .mode-item-hint { color: var(--ink-dim); }
</style>
