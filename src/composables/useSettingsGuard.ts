// useSettingsGuard（设置面板「切页 + 未保存输入」守卫，A-15/C-14/A-14）：管理当前分页，
// 并在切页/关面板存在未提交的防抖/超时/根文件输入时给出二次确认；同时承载这些输入的
// clamp 提交、根文件覆盖应用与恢复默认的确认。
// （模块拆分：自 SettingsPanel.vue 逐字外移——设置读写走同一 pinia store；关面板动作由
// 调用方以 onClose 回调注入；activeTab 每次挂载回「外观」，与原组件内状态一致。
//  内部分两个函数以满足单函数 ≤100 行：useSettingsInputs 管输入态/提交/重置，
//  useSettingsGuard 管分页与未保存守卫。）
import { computed, onMounted, ref } from "vue";
import type { ComputedRef, Ref } from "vue";
import { useSettingsStore } from "../stores/settings";
import type { Settings } from "../bindings";

/**
 * 设置分页（标签栏）。五类按"用户要解决的问题"分，而不是按字段所属模块：
 * - 外观：与文档无关的个人偏好；
 * - 编译：什么时候编、编多久（模式/防抖/超时）；
 * - 引擎（Tectonic）：**没有引擎可挑**（ADR-0015），驱动形态也固定为内嵌；这一页只放
 *   Tectonic 的资源（bundle、cache），字段即 `bundle` / `cache_dir`；
 * - 项目：只影响当前项目的覆盖项（根文件）；
 * - 关于：产品信息 + 第三方许可声明/字体源码入口（G-L3；打开动作交给后端命令）。
 */
const TABS = [
  { id: "appearance", label: "外观" },
  { id: "compile", label: "编译" },
  { id: "engine", label: "引擎（Tectonic）" },
  { id: "project", label: "项目" },
  { id: "about", label: "关于" },
] as const;
export type TabId = (typeof TABS)[number]["id"];

/** 根文件覆盖：仅相对路径；输入为空 = 清除覆盖（自动探测，幂等发送 null patch）。 */
async function applyRootFileImpl(
  rootFileInput: Ref<string>,
  rootFileError: Ref<string>,
  lastAppliedRoot: Ref<string>,
  settings: ComputedRef<Settings | null>,
  store: ReturnType<typeof useSettingsStore>,
) {
  const raw = rootFileInput.value.trim();
  if (raw === "") {
    rootFileInput.value = "";
    lastAppliedRoot.value = "";
    rootFileError.value = "";
    // 无条件清除：即使当前无记录也幂等（保证“清除”永远移除磁盘覆盖）
    try {
      await store.update({ root_file: null });
    } catch (e) {
      console.error("清除根文件覆盖失败：", e);
    }
    return;
  }
  if (/^(\/|[A-Za-z]:)/.test(raw) || raw.includes("\\")) {
    rootFileError.value = "请填写项目内相对路径（如 main.tex、chapters/main.tex）";
    return;
  }
  rootFileError.value = "";
  const target = raw.replace(/^\.\//, "");
  if (target !== (settings.value?.root_file ?? "")) {
    try {
      await store.update({ root_file: target });
    } catch (e) {
      console.error("设置根文件覆盖失败：", e);
    }
  }
  lastAppliedRoot.value = target;
}

/** 输入态 + clamp 提交 + 根文件覆盖 + 恢复默认（设置面板表单的「写」侧）。 */
function useSettingsInputs() {
  const store = useSettingsStore();
  const settings = computed(() => store.settings);

  const DEBOUNCE_MIN = 100;
  const DEBOUNCE_MAX = 5000;
  // 与 core `TIMEOUT_SECS_RANGE` 保持一致（5..=1800）：上限取 1800s 是因为真实学位论文
  // 首编可达数分钟（roadmap ㉕），上限太低会让用户"调到顶也编不过"。
  const TIMEOUT_MIN = 5;
  const TIMEOUT_MAX = 1800;

  const debounceInput = ref("");
  const timeoutInput = ref("");
  const rootFileInput = ref("");
  const rootFileError = ref("");
  const lastAppliedRoot = ref("");
  /** 越界调整的可见说明（B-23：不静默 clamp）。 */
  const rangeNote = ref("");
  const resetConfirm = ref(false);

  // 打开时快照输入框（失焦提交后失焦时可能正在编辑）
  function snapshotInputs() {
    const s = settings.value;
    if (!s) return;
    debounceInput.value = String(s.compile.debounce_ms);
    timeoutInput.value = String(s.compile.timeout_secs);
    rootFileInput.value = s.root_file ?? "";
    lastAppliedRoot.value = s.root_file ?? "";
    rootFileError.value = "";
  }
  onMounted(snapshotInputs);

  /** 防抖提交：clamp + 仅变化才发 patch；越界时给出可见说明（B-23，不静默改值）。 */
  async function submitDebounce() {
    const s = settings.value;
    if (!s) return;
    const raw = Number(debounceInput.value);
    const n = Math.min(DEBOUNCE_MAX, Math.max(DEBOUNCE_MIN, raw));
    const v = Number.isFinite(n) ? Math.round(n) : s.compile.debounce_ms;
    rangeNote.value =
      Number.isFinite(raw) && raw !== v
        ? `防抖已调整为 ${v} 毫秒（允许范围 ${DEBOUNCE_MIN}–${DEBOUNCE_MAX}）`
        : "";
    debounceInput.value = String(v);
    if (v !== s.compile.debounce_ms) await store.update({ debounce_ms: v });
  }

  /** 超时提交：clamp + 仅变化才发 patch；越界时给出可见说明（B-23，不静默改值）。 */
  async function submitTimeout() {
    const s = settings.value;
    if (!s) return;
    const raw = Number(timeoutInput.value);
    const n = Math.min(TIMEOUT_MAX, Math.max(TIMEOUT_MIN, raw));
    const v = Number.isFinite(n) ? Math.round(n) : s.compile.timeout_secs;
    rangeNote.value =
      Number.isFinite(raw) && raw !== v
        ? `超时已调整为 ${v} 秒（允许范围 ${TIMEOUT_MIN}–${TIMEOUT_MAX}）`
        : "";
    timeoutInput.value = String(v);
    if (v !== s.compile.timeout_secs) await store.update({ timeout_secs: v });
  }

  async function resetDefaults() {
    resetConfirm.value = false;
    await store.update({
      mode: "continuous",
      debounce_ms: 500,
      timeout_secs: 120,
      // 向导也是"编译"页的项 ⇒ 一并回默认开（按钮的字面意思就是"恢复默认"）
      new_file_wizard: true,
    });
    rangeNote.value = "";
    snapshotInputs();
  }

  return {
    settings, DEBOUNCE_MIN, DEBOUNCE_MAX, TIMEOUT_MIN, TIMEOUT_MAX,
    debounceInput, timeoutInput, rootFileInput, rootFileError, rangeNote, resetConfirm,
    submitDebounce, submitTimeout, resetDefaults,
    applyRootFile: () => applyRootFileImpl(rootFileInput, rootFileError, lastAppliedRoot, settings, store),
  };
}

/** 设置面板的「当前分页 + 未保存输入守卫」；onClose 由调用方注入（原 emit("close")）。 */
export function useSettingsGuard(onClose: () => void) {
  const inputs = useSettingsInputs();
  const { settings, debounceInput, timeoutInput, rootFileInput } = inputs;

  /**
   * 当前分页。**组件内状态**（composable 内创建，每组件实例一份）：`v-if` 每次开关面板都
   * 会重建组件，它会回到第一页「外观」——想「记住上次看的那页」得把 activeTab 提到模块作用域（未做）。
   */
  const activeTab = ref<TabId>("appearance");

  /**
   * 未应用输入（A-15/C-14）：文本框在失焦/回车时才提交；用户敲了但没确认就切页/关面板会丢输入。
   * 这里只做**提示 + 二次确认**（不替用户提交，避免把没想好的值写进设置）。
   */
  const pendingInput = computed(() => {
    const s = settings.value;
    if (!s) return false;
    // `type="number"` 的 v-model 会把值转成 number ⇒ 统一转字符串比较（快照存的是字符串）。
    return (
      String(debounceInput.value) !== String(s.compile.debounce_ms) ||
      String(timeoutInput.value) !== String(s.compile.timeout_secs) ||
      String(rootFileInput.value).trim() !== (s.root_file ?? "")
    );
  });

  /** 待确认的离开动作：切页（记住目标页）或关闭面板。 */
  const pendingAction = ref<{ kind: "tab"; tab: TabId } | { kind: "close" } | null>(null);

  function requestTab(tab: TabId) {
    if (tab === activeTab.value) return;
    if (pendingInput.value) {
      pendingAction.value = { kind: "tab", tab };
      return;
    }
    activeTab.value = tab;
  }

  function requestClose() {
    if (pendingInput.value) {
      pendingAction.value = { kind: "close" };
      return;
    }
    onClose();
  }

  function discardPendingAndProceed() {
    const action = pendingAction.value;
    pendingAction.value = null;
    if (!action) return;
    if (action.kind === "tab") activeTab.value = action.tab;
    else onClose();
  }

  /** 左右方向键切页（tablist 的键盘约定）。 */
  function onTabKey(e: KeyboardEvent) {
    const i = TABS.findIndex((t) => t.id === activeTab.value);
    let next: TabId | null = null;
    if (e.key === "ArrowRight") next = TABS[(i + 1) % TABS.length].id;
    else if (e.key === "ArrowLeft") next = TABS[(i - 1 + TABS.length) % TABS.length].id;
    else if (e.key === "Home") next = TABS[0].id;
    else if (e.key === "End") next = TABS[TABS.length - 1].id;
    else return;
    e.preventDefault();
    requestTab(next);
  }

  return {
    TABS, activeTab, pendingInput, pendingAction,
    requestTab, requestClose, discardPendingAndProceed, onTabKey,
    ...inputs,
  };
}
