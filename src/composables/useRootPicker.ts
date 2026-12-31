// useRootPicker（根文件选择器编排，roadmap P0-②-1）：打开项目后未探测到唯一根文件时，
// 用弹窗让用户选；取代此前的 console.warn（用户看到的是「打开项目没反应」）。
// 候选列表来自后端 ProjectInfo.root_candidates。
// （模块拆分：自 App.vue 逐字外移——选择器的状态与处理器自包含，仅读写 project/settings/editor/outline store。）
import { computed, ref } from "vue";
import { useProjectStore } from "../stores/project";
import { useSettingsStore } from "../stores/settings";
import { useEditorStore } from "../stores/editor";
import { useOutlineStore } from "../stores/outline";
import { errorText } from "../services/errors";
import type { ProjectInfo } from "../bindings";

export function useRootPicker() {
  const project = useProjectStore();
  const settings = useSettingsStore();
  const editor = useEditorStore();
  const outline = useOutlineStore();

const rootPickerOpen = ref(false);
const rootPickerBusy = ref(false);
const rootPickerError = ref("");

/** 零候选时的兜底列表：项目内全部 .tex（与大纲兜底同源：文件树已过滤 tmp/ 与隐藏项）。 */
const rootPickerFallback = computed(() =>
  project.tree.filter((e) => !e.is_dir && /\.tex$/i.test(e.name)).map((e) => e.path)
);

function openRootPicker() {
  if (!project.project) return;
  rootPickerError.value = "";
  rootPickerBusy.value = false;
  rootPickerOpen.value = true;
}

/**
 * 打开项目后按需弹根文件选择器（roadmap P0-②-1 + ㊺ §6.13.1-B）。
 *
 * **项目里一个 `.tex` 都没有时不弹**：那种弹窗没有可选项（只有一句"项目内没有 .tex 文件"），
 * 而"空目录"恰恰是新用户的第一条路 —— 一进去先被一个模态挡住，正是本项要消掉的打扰。
 * 此时改由状态栏那条「未确定根文件 · 点击选择」常驻提示（点了仍能打开本选择器），
 * 用户也可以直接用文件树的 `＋` 新建第一份文档。
 */
function maybeOpenRootPicker(info: ProjectInfo) {
  if (info.root_file) return;
  if (!rootPickerFallback.value.length) return;
  openRootPicker();
}

/** 选择候选 → 写项目覆盖 → 同步内存项目状态 → 打开该文件 → 刷新大纲。
 *  顺序关键：后端 update_settings 现在会同步 `ProjectState.root_file`（此前不同步，
 *  表现为「选完仍报未确定根文件」），故选择后必须重新 get_project 再打开文件。 */
async function onRootPicked(relPath: string) {
  rootPickerBusy.value = true;
  rootPickerError.value = "";
  try {
    await settings.update({ root_file: relPath });
    const info = await project.syncProject();
    if (!info.root_file) {
      // 后端解析出的绝对路径为空 → 覆盖未生效（路径非法等），保留弹窗让用户改选
      rootPickerError.value = `无法使用该路径作为根文件：${relPath}`;
      return;
    }
    await editor.openFile(info.root_file);
    await outline.refresh();
    rootPickerOpen.value = false;
  } catch (e) {
    rootPickerError.value = `设置根文件失败：${errorText(e)}`;
    console.error("设置根文件失败：", e);
  } finally {
    rootPickerBusy.value = false;
  }
}

  return {
    rootPickerOpen, rootPickerBusy, rootPickerError, rootPickerFallback,
    openRootPicker, maybeOpenRootPicker, onRootPicked,
  };
}
