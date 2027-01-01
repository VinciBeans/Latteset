// useFileTreeOps（FileTree 删除 / 改名 / 变动收口，roadmap ㊼㊽；模块拆分：自 FileTree.vue 逐字外移）：
// 删除＝二次确认 + 递归删除 + 编辑器收口；改名＝行内输入 + 同目录改名 + 路径重映射；
// 两者共用 `afterTreeMutation`（根文件被删/改名后的设置收口 + 补编译）。
// `menu`/`createError`/`relativeToRoot` 由组件注入（与创建流、filterTree 共用）。

import { computed, ref } from "vue";
import type { Ref } from "vue";
import { useProjectStore } from "../stores/project";
import { useEditorStore } from "../stores/editor";
import { useSettingsStore } from "../stores/settings";
import { ipc } from "../services/ipc";
import { isUnder, samePath } from "../services/paths";
import { errorText } from "../services/errors";
import type { FileTreeMenuState } from "./useFileTreeCreate";

/** 删/改名流程状态（composable 持有的 refs 与 stores；Impl 函数经它访问，避免巨型具名函数）。 */
interface OpsFlowState {
  project: ReturnType<typeof useProjectStore>;
  editor: ReturnType<typeof useEditorStore>;
  settings: ReturnType<typeof useSettingsStore>;
  menu: Ref<FileTreeMenuState | null>;
  /** 创建流的错误位（改名失败与"根文件被改名"提示写这里——与创建输入框共用）。 */
  createError: Ref<string>;
  /** 项目内绝对路径 → 相对路径（组件提供：filterTree 与删/改名收口共用）。 */
  relativeToRoot: (abs: string) => string;
  pendingDelete: Ref<{ path: string; isDir: boolean; name: string; count: number } | null>;
  deleteBusy: Ref<boolean>;
  deleteError: Ref<string>;
  renamingPath: Ref<string>;
  renameError: Ref<string>;
}

/** 目录里有多少个文件（从**已有的树**里数，不额外读盘）：确认弹窗要把后果讲清楚。 */
function countFilesUnderImpl(s: OpsFlowState, path: string): number {
  return s.project.tree.filter((e) => !e.is_dir && isUnder(e.path, path)).length;
}

function askDeleteImpl(s: OpsFlowState, payload: { path: string; isDir: boolean; name: string }) {
  if (!s.project.project) return;
  s.deleteError.value = "";
  s.pendingDelete.value = {
    ...payload,
    count: payload.isDir ? countFilesUnderImpl(s, payload.path) : 0,
  };
}

async function confirmDeleteImpl(s: OpsFlowState) {
  const d = s.pendingDelete.value;
  const root = s.project.project?.root;
  if (!d || !root) return;
  s.deleteBusy.value = true;
  s.deleteError.value = "";
  try {
    await ipc.deletePath(d.path);
    // 编辑器收口：先关标签（目录要连子文件一起关）——文件已经没了，留着标签点进去只会报错
    s.editor.closeTabsUnder(d.path);
    s.pendingDelete.value = null;
    await s.project.refreshTree();
    await afterTreeMutationImpl(s, d.path, null);
  } catch (e) {
    // 留窗给重试：把后端那句人话摆在弹窗里（路径被占用、权限不足等）
    s.deleteError.value = errorText(e);
  } finally {
    s.deleteBusy.value = false;
  }
}

function startRenameImpl(s: OpsFlowState, path: string) {
  s.menu.value = null;
  s.createError.value = "";
  s.renameError.value = "";
  s.renamingPath.value = path;
}

async function submitRenameImpl(s: OpsFlowState, payload: { path: string; name: string }) {
  const root = s.project.project?.root;
  if (!root) return;
  s.renamingPath.value = "";
  const parent = payload.path.slice(0, Math.max(0, payload.path.lastIndexOf("/")));
  const target = `${parent}/${payload.name}`;
  try {
    const newPath = await ipc.renamePath(payload.path, target);
    // 打开着的标签/缓冲/脏标记整体搬到新路径（漏掉的话：改名后编辑被当成外部修改、保存写回旧路径）
    s.editor.remapPaths(payload.path, newPath);
    await s.project.refreshTree();
    await afterTreeMutationImpl(s, payload.path, newPath);
  } catch (e) {
    s.createError.value = errorText(e);
    s.renameError.value = errorText(e);
  }
}

/**
 * 删 / 改名之后的项目状态收口（两条路共用）。
 *
 * 只有一件事要做，但**漏了就静默坏掉**：被动过的如果正是**根文件**，内存里的 `root_file`
 * 会指向一个不存在（或改名前）的路径 ⇒ 之后每次编译都失败，而且用户看不出为什么。
 * - 有手动覆盖（`s.settings.root_file` 非空）⇒ 走 `update_settings`：删 ⇒ 清覆盖（回到自动探测）；
 *   改名 ⇒ 覆盖改成新名字。后端在这一支里本来就会重算并同步内存 root_file。
 * - 没有覆盖（自动探测出来的根）⇒ 重开项目重探一次。
 *
 * 最后**补一次编译**：watch 在改名/删除那一刻已经触发过一次编译，而那次用的还是旧根（必然失败）
 * ⇒ 不补的话状态栏会一直停在「失败」，直到用户再敲一个字。
 *
 * ⚠ 比对用的是 `oldPath`（被动过之前的路径）：`root_file` 此刻还指向它。用新路径比会永远不成立
 * —— 真机验过，症状就是"改了根文件名之后编译一直失败"。
 */
async function afterTreeMutationImpl(s: OpsFlowState, oldPath: string, newPath: string | null) {
  const p = s.project.project;
  if (!p || !p.root_file) return;
  if (!samePath(p.root_file, oldPath)) return;
  if (s.settings.settings?.root_file) {
    // 改覆盖：删 ⇒ 清（回到自动探测）、改名 ⇒ 换成新名字。`relativeToRoot` 失败会给空串，
    // 那一刻**什么都不发**比发一个绝对路径更安全（后者会被后端拒，用户看不懂为什么）。
    if (newPath) {
      const rel = s.relativeToRoot(newPath);
      if (!rel) {
        s.createError.value = "文件已改名。它不再是编译用的根文件——请在「设置 → 项目」中重新指定";
      } else {
        await s.settings.update({ root_file: rel });
      }
    } else {
      await s.settings.update({ root_file: null });
    }
    await s.project.syncProject();
  } else {
    await s.project.openProject(p.root);
  }
  try {
    await ipc.compileNow();
  } catch (e) {
    // 删掉的若是唯一的根候选，此刻已经没有根文档了 —— 那是正常状态（状态栏会提示），不是错误
    console.debug("根文件变动后的补编译没跑起来：", e);
  }
}

export function useFileTreeOps(
  menu: Ref<FileTreeMenuState | null>,
  createError: Ref<string>,
  relativeToRoot: (abs: string) => string,
) {
  const project = useProjectStore();
  const editor = useEditorStore();
  const settings = useSettingsStore();

  /** 待确认的删除目标（非空 = 弹窗开着）。 */
  const pendingDelete = ref<{ path: string; isDir: boolean; name: string; count: number } | null>(null);
  const deleteBusy = ref(false);
  const deleteError = ref("");

  /** 确认弹窗的行文案：**先说要删什么，再说后果**（目录要报里面有多少个文件）。 */
  const deleteLines = computed(() => {
    const d = pendingDelete.value;
    if (!d) return [];
    const lines = [`${d.isDir ? "文件夹" : "文件"}：${d.name}`];
    if (d.isDir) {
      lines.push(
        d.count > 0
          ? `它里面还有 ${d.count} 个文件，会一起删除（不可撤销）。`
          : "该文件夹是空的（删除不可撤销）。"
      );
    } else {
      lines.push("删除后不可撤销（Latteset 没有回收站）。");
    }
    return lines;
  });

  // ---- ㊽ 改名：右键 → 行内输入 → 同目录改名 + 路径重映射 ----

  const renamingPath = ref("");
  const renameError = ref("");
  const s: OpsFlowState = {
    project, editor, settings, menu, createError, relativeToRoot,
    pendingDelete, deleteBusy, deleteError, renamingPath, renameError,
  };

  return {
    pendingDelete, deleteBusy, deleteError, renamingPath, renameError, deleteLines,
    askDelete: (payload: { path: string; isDir: boolean; name: string }) => askDeleteImpl(s, payload),
    confirmDelete: () => confirmDeleteImpl(s),
    startRename: (path: string) => startRenameImpl(s, path),
    submitRename: (payload: { path: string; name: string }) => submitRenameImpl(s, payload),
  };
}
