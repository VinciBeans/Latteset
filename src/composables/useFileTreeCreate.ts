// useFileTreeCreate（FileTree 新建文件 / 新建文件夹流程，roadmap ㊺；模块拆分：自 FileTree.vue 逐字外移）：
// 就地输入名称 → 落盘 → 刷新树 → 展开父目录 /（文件）在编辑器打开 + 空项目重跑根探测；
// 空项目里的第一个 `.tex` 走新建向导（§6.13.1-A）。右键菜单态由组件注入（创建流只负责关掉它）。

import { computed, nextTick, ref } from "vue";
import type { Ref } from "vue";
import { useProjectStore } from "../stores/project";
import { useEditorStore } from "../stores/editor";
import { useSettingsStore } from "../stores/settings";
import { ipc } from "../services/ipc";
import { toSlashes } from "../services/paths";
import { errorText } from "../services/errors";
import type { DocKind, DocLanguage } from "../bindings";

/** 右键菜单态（组件持有；创建流只关闭它）。 */
export interface FileTreeMenuState {
  x: number;
  y: number;
  dirPath: string;
  label: string;
  /** 被右键的节点本身（改名用；"落点目录"是另一回事）。 */
  nodePath: string;
}

/** 创建流状态（composable 持有的 refs 与 stores；Impl 函数经它访问，避免巨型具名函数）。 */
interface CreateFlowState {
  project: ReturnType<typeof useProjectStore>;
  editor: ReturnType<typeof useEditorStore>;
  settings: ReturnType<typeof useSettingsStore>;
  menu: Ref<FileTreeMenuState | null>;
  createKind: Ref<"file" | "dir" | null>;
  createDirPath: Ref<string>;
  newName: Ref<string>;
  createError: Ref<string>;
  createInput: Ref<HTMLInputElement | null>;
  expandPath: Ref<string>;
  wizard: Ref<{ target: string; name: string; title: string } | null>;
  wizardBusy: Ref<boolean>;
  wizardError: Ref<string>;
}

/** 打开创建行：`kind` 决定建文件还是文件夹，`dirPath` 决定落点（空 = 项目根）。 */
async function startCreateImpl(s: CreateFlowState, kind: "file" | "dir", dirPath = "") {
  if (!s.project.project) return;
  s.menu.value = null;
  s.createKind.value = kind;
  s.createDirPath.value = dirPath;
  s.newName.value = "";
  s.createError.value = "";
  await nextTick();
  s.createInput.value?.focus();
}
function cancelCreateImpl(s: CreateFlowState) {
  // 向导开着时不要收掉这一行：焦点被向导抢走会让输入框 blur，而此刻用户还没做完决定
  if (s.wizard.value) return;
  s.createKind.value = null;
  s.newName.value = "";
  s.createError.value = "";
}
/**
 * 要不要弹向导：**空项目里的第一个 `.tex`** 才弹（roadmap ㊺ §6.13.1-A）。
 *
 * - 设置里关掉开关 ⇒ 不弹（回到"建空文件"，判据 2）；
 * - 已有根文档 ⇒ 不弹（判据 3，日常使用不该被打断）；
 * - **已有候选**（项目里本来就有 `\documentclass`，只是没定下来是哪一个）⇒ 也不弹：
 *   那不是"新手的空项目"，给模板用户弹"文档语言/类型"只会挡路（他们会走根文件选择器那条路）。
 */
function needsWizardImpl(s: CreateFlowState, rel: string): boolean {
  if (!s.settings.settings?.compile.new_file_wizard) return false;
  if (!/\.tex$/i.test(rel)) return false;
  const p = s.project.project;
  return !!p && !p.root_file && p.root_candidates.length === 0;
}
/** 文件名（去目录、去 `.tex`）—— 预填成标题。 */
function stemOfImpl(rel: string): string {
  const base = rel.slice(rel.lastIndexOf("/") + 1);
  return base.replace(/\.tex$/i, "");
}
async function submitCreateImpl(s: CreateFlowState) {
  if (s.wizard.value || s.wizardBusy.value) return;
  const kind = s.createKind.value;
  if (!kind) return;
  const name = s.newName.value.trim();
  if (!name) {
    cancelCreateImpl(s);
    return;
  }
  const root = s.project.project?.root;
  if (!root) return;
  const rel = toSlashes(name);
  if (rel.startsWith("/") || rel.includes("..")) {
    s.createError.value = "只能建在项目内（不要以 / 开头、不要出现 ..）";
    return;
  }
  // 右键菜单那条路已经锁定了目标目录 ⇒ 名称里再带 `/` 是误操作（工具栏那条路允许，
  // 因为"chapters/ch1.tex 落到已有子目录"是写明了的用法）
  if (s.createDirPath.value && rel.includes("/")) {
    s.createError.value = "在某个目录里新建时只需填名称（要建子目录请先建那个目录）";
    return;
  }
  const base = s.createDirPath.value || root.replace(/[\\/]+$/, "");
  const target = `${base.replace(/[\\/]+$/, "")}/${rel}`;
  try {
    if (kind === "dir") {
      await createDirectoryImpl(s, target);
      return;
    }
    if (needsWizardImpl(s, rel)) {
      s.createError.value = "";
      s.wizardError.value = "";
      s.wizard.value = { target, name: rel, title: stemOfImpl(rel) };
      return;
    }
    await createFileImpl(s, target, "");
  } catch (e) {
    // 不静默失败：把后端那句人话留在输入框位置上
    s.createError.value = errorText(e);
    // 目录没建成 ⇒ 不要假装"建完了还展开了它"（展开请求只跟着成功路径走）
    s.expandPath.value = "";
  }
}
/** 向导确认：内容由后端现算（core 那张表的唯一副本），再走同一条落盘路径。 */
async function onWizardConfirmImpl(s: CreateFlowState, payload: { lang: DocLanguage; kind: DocKind; title: string }) {
  const w = s.wizard.value;
  if (!w) return;
  s.wizardBusy.value = true;
  s.wizardError.value = "";
  try {
    const content = await ipc.newFileSkeleton(payload.lang, payload.kind, payload.title.trim() || null);
    await createFileImpl(s, w.target, content);
  } catch (e) {
    // 留着向导与用户的选择，只把失败原因摆进面板（重试不用重新选一遍）
    s.wizardError.value = errorText(e);
  } finally {
    s.wizardBusy.value = false;
  }
}
/** 新建目录（roadmap ㊺，已落地）：落盘 → 刷新树 → 展开**它的父目录**（否则新目录藏在收起的目录里）。 */
async function createDirectoryImpl(s: CreateFlowState, target: string) {
  if (!s.project.project) return;
  const root = s.project.project.root.replace(/[\\/]+$/, "");
  await ipc.createDir(target);
  resetCreateStateImpl(s);
  await s.project.refreshTree();
  const parent = target.slice(0, Math.max(0, target.lastIndexOf("/")));
  if (parent && parent !== root) {
    s.expandPath.value = "";
    await nextTick();
    s.expandPath.value = parent;
  }
}
/** 落盘 + 刷新树 + 打开 + 空项目重探测（向导与"建空文件"两条路共用）。 */
async function createFileImpl(s: CreateFlowState, target: string, content: string) {
  if (!s.project.project) return;
  await ipc.saveAll([{ path: target, content }]);
  resetCreateStateImpl(s);
  await s.project.refreshTree();
  await s.editor.openFile(target);
  // 建在某个目录里 ⇒ 展开那个目录（否则新文件藏在收起的目录里）
  const parent = target.slice(0, Math.max(0, target.lastIndexOf("/")));
  if (parent && parent !== s.project.project.root.replace(/[\\/]+$/, "")) {
    s.expandPath.value = "";
    await nextTick();
    s.expandPath.value = parent;
  }
  // 空目录：还没有根文件 ⇒ 重跑根探测（探到即补一次首编），让"建完就能编"
  if (s.project.project && !s.project.project.root_file) {
    await s.project.rescanRoot();
  }
}
/** 收掉创建行/向导（成功之后；失败时保留输入与提示）。 */
function resetCreateStateImpl(s: CreateFlowState) {
  s.createKind.value = null;
  s.createDirPath.value = "";
  s.newName.value = "";
  s.createError.value = "";
  s.wizard.value = null;
}
/** 向导里的"先建个文件夹"（㊺）：关掉向导、回到树里的文件夹命名流程，落点仍是项目根。 */
async function onWizardFolderImpl(s: CreateFlowState) {
  s.wizard.value = null;
  await startCreateImpl(s, "dir");
}

export function useFileTreeCreate(menu: Ref<FileTreeMenuState | null>) {
  const project = useProjectStore();
  const editor = useEditorStore();
  const settings = useSettingsStore();

  // ---- ㊺ 新建文件 / 新建文件夹：软件内建，避免"打开空目录必须跳出去建" ----
  // 两个入口（工具栏与节点右键菜单）共用同一条流程：**就地输入名称** → 落盘 → 刷新树 →
  // （文件）在编辑器打开 + 空项目重跑根探测。落点默认项目根，右键菜单可指定落在**某个目录**里。
  //
  // 名称规则：工具栏那条路允许 `chapters/ch1.tex` 这样的相对路径（落到**已存在**的子目录，
  // 不代建目录——与 `write` 契约一致）；右键菜单那条路已经锁定了目标目录，名称里再带 `/` 就报错。
  const createKind = ref<"file" | "dir" | null>(null);
  /** 目标目录（**项目内绝对路径**，空串 = 项目根）。 */
  const createDirPath = ref("");
  const newName = ref("");
  const createError = ref("");
  const createInput = ref<HTMLInputElement | null>(null);
  /** 建在某个目录里之后要把它展开（否则新内容藏在收起的目录里，看起来像没建成）。 */
  const expandPath = ref("");

  /**
   * 待创建的目标；非空 = **新建向导**开着（roadmap ㊺ §6.13.1-A）。
   * 向导只负责问（语言/类型/标题），落盘仍走下面那条共用的路。
   */
  const wizard = ref<{ target: string; name: string; title: string } | null>(null);
  const wizardBusy = ref(false);
  const wizardError = ref("");



  const createPlaceholder = computed(() =>
    createKind.value === "dir" ? "文件夹名，如 chapters" : "文件名，如 main.tex"
  );

  const s: CreateFlowState = {
    project, editor, settings, menu,
    createKind, createDirPath, newName, createError, createInput, expandPath,
    wizard, wizardBusy, wizardError,
  };

  return {
    createKind, createError, createInput, expandPath, newName,
    wizard, wizardBusy, wizardError, createPlaceholder,
    startCreate: (kind: "file" | "dir", dirPath = "") => startCreateImpl(s, kind, dirPath),
    cancelCreate: () => cancelCreateImpl(s),
    submitCreate: () => submitCreateImpl(s),
    onWizardConfirm: (payload: { lang: DocLanguage; kind: DocKind; title: string }) =>
      onWizardConfirmImpl(s, payload),
    onWizardFolder: () => onWizardFolderImpl(s),
  };
}
