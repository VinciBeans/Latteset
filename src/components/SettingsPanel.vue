<!-- SettingsPanel（modules.md §6）：设置面板。
   编译三项（mode/debounce/timeout）→ 全局设置；root_file → 项目覆盖；
   引擎页只剩 Tectonic 的**资源**（bundle、cache）——引擎本身不可选，驱动形态也固定为内嵌
   （ADR-0015：唯一引擎 = Tectonic；v3 起不再有形态设置）；
   关于页放产品信息与**第三方许可材料**入口（T21b / G-L3：路径由后端解析，前端不硬编码）。
   即改即存：store.update(patch) 后端写盘 + 广播 settings-changed，面板从 store 同步回显。 -->
<script setup lang="ts">
import { computed } from "vue";
import { useSettingsStore } from "../stores/settings";
import ConfirmDialog from "./ConfirmDialog.vue";
import AboutTab from "./AboutTab.vue";
import EngineSettingsTab from "./EngineSettingsTab.vue";
import { useSettingsGuard } from "../composables/useSettingsGuard";
import type { CompileMode, UiTheme } from "../bindings";

const emit = defineEmits<{ close: [] }>();

const store = useSettingsStore();
const settings = computed(() => store.settings);

const {
  TABS, activeTab, pendingInput, pendingAction,
  debounceInput, timeoutInput, rootFileInput, rootFileError, rangeNote, resetConfirm,
  DEBOUNCE_MIN, DEBOUNCE_MAX, TIMEOUT_MIN, TIMEOUT_MAX,
  requestTab, requestClose, discardPendingAndProceed, onTabKey,
  submitDebounce, submitTimeout, applyRootFile, resetDefaults,
} = useSettingsGuard(() => emit("close"));

const MODES: { value: CompileMode; label: string; hint: string }[] = [
  { value: "continuous", label: "连续编译", hint: "编辑停顿后自动编译（防抖时长见下）" },
  { value: "on_save", label: "保存时编译", hint: "手动点「编译」或保存时触发" },
];

/** 主题（roadmap ⑩）：全局设置，即点即存。"跟随系统"由前端监听 prefers-color-scheme 落实。 */
const THEMES: { value: UiTheme; label: string; hint: string }[] = [
  { value: "light", label: "浅色", hint: "默认配色，明亮纸面" },
  { value: "dark", label: "深色", hint: "暗色纸面，适合夜间" },
  { value: "system", label: "跟随系统", hint: "按操作系统的深浅色偏好切换" },
];

/** 模式切换：即点即存。 */
async function setMode(mode: CompileMode) {
  if (settings.value?.compile.mode === mode) return;
  await store.update({ mode });
}

/** 主题切换：即点即存；落地（DOM/Monaco）由 useTheme 的 watcher 统一做。 */
async function setTheme(theme: UiTheme) {
  if (themeOf(settings.value) === theme) return;
  await store.update({ theme });
}

/**
 * 新建向导开关（roadmap ㊺ §6.13.1-A）：**默认开**（新手第一条路要有人领），
 * 关掉后新建 `.tex` 回到"建空文件"。`compile.new_file_wizard` 在绑定里是必填 `boolean`，
 * 但旧 settings.json 可能没有这个键 ⇒ 后端已按默认开补齐，这里再兜一次底。
 */
const wizardOn = computed(() => settings.value?.compile.new_file_wizard ?? true);

async function setWizard(on: boolean) {
  if (wizardOn.value === on) return;
  await store.update({ new_file_wizard: on });
}

/** 主题的当前值（`ui` 在绑定里可选 ⇒ 缺省按浅色，与后端 `Default for UiSettings` 同口径）。 */
function themeOf(s: { ui?: { theme: UiTheme } | null } | null | undefined): UiTheme {
  return s?.ui?.theme ?? "light";
}
</script>

<template>
  <div class="settings-backdrop" @click.self="requestClose">
    <div class="settings-panel" role="dialog" aria-modal="true" aria-label="设置">
      <header class="panel-head">
        <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M19.14 12.94c.04-.3.06-.61.06-.94 0-.32-.02-.64-.07-.94l2.03-1.58c.18-.14.23-.41.12-.61l-1.92-3.32c-.12-.22-.37-.29-.59-.22l-2.39.96c-.5-.38-1.03-.7-1.62-.94l-.36-2.54c-.04-.24-.24-.41-.48-.41h-3.84c-.24 0-.43.17-.47.41l-.36 2.54c-.59.24-1.13.57-1.62.94l-2.39-.96c-.22-.08-.47 0-.59.22L2.74 8.87c-.12.21-.08.47.12.61l2.03 1.58c-.05.3-.09.63-.09.94s.02.64.07.94l-2.03 1.58c-.18.14-.23.41-.12.61l1.92 3.32c.12.22.37.29.59.22l2.39-.96c.5.38 1.03.7 1.62.94l.36 2.54c.05.24.24.41.48.41h3.84c.24 0 .44-.17.47-.41l.36-2.54c.59-.24 1.13-.56 1.62-.94l2.39.96c.22.08.47 0 .59-.22l1.92-3.32c.12-.22.07-.47-.12-.61l-2.01-1.58zM12 15.6c-1.98 0-3.6-1.62-3.6-3.6s1.62-3.6 3.6-3.6 3.6 1.62 3.6 3.6-1.62 3.6-3.6 3.6z"/></svg>
        <span class="head-title">设置</span>
        <button class="head-close" title="关闭" aria-label="关闭设置" @click="requestClose">×</button>
      </header>

      <!-- 标签栏：**下划线式**（而不是面板里选值用的胶囊式）——两级控件要一眼分得开：
           这里是"翻页"，面板里那些 .seg-btn 是"选一个值"。 -->
      <div class="settings-tabs" role="tablist" aria-label="设置分类" @keydown="onTabKey">
        <button
          v-for="t in TABS"
          :key="t.id"
          class="tab-btn"
          :class="{ on: activeTab === t.id }"
          role="tab"
          :aria-selected="activeTab === t.id"
          :aria-controls="`tabpanel-${t.id}`"
          :tabindex="activeTab === t.id ? 0 : -1"
          @click="requestTab(t.id)"
        >
          {{ t.label }}
        </button>
      </div>

      <div class="panel-body" v-if="settings">
        <!-- 外观（roadmap ⑩） -->
        <section class="sec" v-if="activeTab === 'appearance'" id="tabpanel-appearance" role="tabpanel">
          <h3 class="sec-title">外观</h3>
          <div class="field">
            <span class="field-label" id="set-theme-label">主题</span>
            <div class="mode-seg" id="set-theme" role="radiogroup" aria-labelledby="set-theme-label">
              <button
                v-for="t in THEMES"
                :key="t.value"
                class="seg-btn"
                :class="{ on: themeOf(settings) === t.value }"
                :title="t.hint"
                role="radio"
                :aria-checked="themeOf(settings) === t.value"
                @click="setTheme(t.value)"
              >{{ t.label }}</button>
            </div>
            <p class="field-hint">{{ THEMES.find(t => t.value === themeOf(settings))?.hint }}</p>
          </div>
        </section>

        <!-- 编译：什么时候编、编多久 -->
        <section class="sec" v-if="activeTab === 'compile'" id="tabpanel-compile" role="tabpanel">
          <h3 class="sec-title">编译</h3>

          <div class="field">
            <span class="field-label" id="set-mode-label">编译模式</span>
            <div class="mode-seg" id="set-mode" role="radiogroup" aria-labelledby="set-mode-label">
              <button
                v-for="m in MODES"
                :key="m.value"
                class="seg-btn"
                :class="{ on: settings.compile.mode === m.value }"
                :title="m.hint"
                role="radio"
                :aria-checked="settings.compile.mode === m.value"
                @click="setMode(m.value)"
              >{{ m.label }}</button>
            </div>
            <p class="field-hint">{{ MODES.find(m => m.value === settings?.compile.mode)?.hint }}</p>
          </div>

          <!-- 新建向导（roadmap ㊺ §6.13.1-A）：只影响"空项目里建第一个 .tex"那一次 -->
          <div class="field">
            <span class="field-label" id="set-wizard-label">新建文件向导</span>
            <div class="mode-seg" id="set-wizard" role="radiogroup" aria-labelledby="set-wizard-label">
              <button
                class="seg-btn"
                :class="{ on: wizardOn }"
                title="新建首个文档时询问"
                role="radio"
                :aria-checked="wizardOn"
                @click="setWizard(true)"
              >开</button>
              <button
                class="seg-btn"
                :class="{ on: !wizardOn }"
                title="新建 .tex 一律得到空文件（已有根文档的项目本来就不会弹）"
                role="radio"
                :aria-checked="!wizardOn"
                @click="setWizard(false)"
              >关</button>
            </div>
            <p class="field-hint">
              {{ wizardOn
                ? "空项目新建第一个 .tex 时询问文档语言 / 类型 / 标题，生成可直接编译的起步文档；已有根文件的项目不受影响"
                : "关闭后，新建 .tex 得到空文件" }}
            </p>
          </div>

          <div class="field-row">
            <div class="field">
              <label class="field-label" for="set-debounce">防抖（毫秒）</label>
              <input
                id="set-debounce"
                class="input number"
                type="number"
                :min="DEBOUNCE_MIN"
                :max="DEBOUNCE_MAX"
                step="100"
                v-model="debounceInput"
                @blur="submitDebounce"
                @keydown.enter="($event.target as HTMLInputElement).blur()"
              />
              <p class="field-hint">范围 {{ DEBOUNCE_MIN }}–{{ DEBOUNCE_MAX }} 毫秒（默认 500）</p>
            </div>
            <div class="field">
              <label class="field-label" for="set-timeout">超时（秒）</label>
              <input
                id="set-timeout"
                class="input number"
                type="number"
                :min="TIMEOUT_MIN"
                :max="TIMEOUT_MAX"
                step="10"
                v-model="timeoutInput"
                @blur="submitTimeout"
                @keydown.enter="($event.target as HTMLInputElement).blur()"
              />
              <p class="field-hint">范围 {{ TIMEOUT_MIN }}–{{ TIMEOUT_MAX }} 秒（默认 120）</p>
            </div>
          </div>
          <!-- B-23：越界被调整时说一句，不静默改值 -->
          <p class="field-hint err" v-if="rangeNote" data-testid="range-note">{{ rangeNote }}</p>
        </section>

        <!-- 项目：只影响当前项目的覆盖项 -->
        <section class="sec" v-if="activeTab === 'project'" id="tabpanel-project" role="tabpanel">
          <h3 class="sec-title">项目</h3>
          <div class="field">
            <label class="field-label" for="set-root">根文件（留空 = 自动探测）</label>
            <div class="root-row">
              <input
                id="set-root"
                class="input"
                type="text"
                spellcheck="false"
                placeholder="main.tex / chapters/main.tex"
                v-model="rootFileInput"
                @keydown.enter="applyRootFile"
              />
              <button class="btn small" @click="applyRootFile">应用</button>
              <button
                class="btn small ghost"
                :disabled="!settings.root_file && !rootFileInput"
                title="清除项目覆盖，回到自动探测"
                @click="rootFileInput = ''; applyRootFile()"
              >恢复自动探测</button>
            </div>
            <p class="field-hint" :class="{ err: rootFileError }">
              {{ rootFileError || (settings.root_file ? `当前覆盖：${settings.root_file}` : "未设置覆盖") }}
            </p>
          </div>
        </section>

        <EngineSettingsTab v-if="activeTab === 'engine'" />

        <AboutTab v-if="activeTab === 'about'" />
      </div>

      <footer class="panel-foot">
        <button class="btn small ghost" @click="resetConfirm = true">恢复编译项默认</button>
        <!-- A-15/B-08：未应用的输入要有可见标记（关面板/切页前会二次确认，不直接丢） -->
        <span v-if="pendingInput" class="foot-pending" data-testid="pending-inputs">· 有未应用的输入</span>
        <span class="foot-spacer" />
        <button class="btn small primary" @click="requestClose">关闭</button>
      </footer>

      <!-- A-14：恢复默认的影响范围 -->
      <ConfirmDialog
        v-if="resetConfirm"
        title="恢复编译项的默认值？"
        :lines="[
          '将重置：编译模式 = 连续编译、防抖 = 500 毫秒、超时 = 120 秒、新建文件向导 = 开。',
          '根文件覆盖与引擎资源设置（宏包集 / 缓存目录）不受影响。',
        ]"
        confirm-label="恢复默认"
        @confirm="resetDefaults"
        @cancel="resetConfirm = false"
      />
      <!-- A-15/C-14：有未应用输入时，切页 / 关闭前确认，避免静默丢弃 -->
      <ConfirmDialog
        v-if="pendingAction"
        title="有未应用的输入"
        :lines="[
          '当前页有改了但还没应用的输入（防抖 / 超时 / 根文件）。',
          pendingAction.kind === 'tab' ? '切换分页会丢弃这些输入。' : '关闭设置面板会丢弃这些输入。',
        ]"
        confirm-label="丢弃并继续"
        @confirm="discardPendingAndProceed"
        @cancel="pendingAction = null"
      />
    </div>
  </div>
</template>

<style scoped src="../SettingsPanel.css"></style>
