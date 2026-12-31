// useNewFileWizard（NewFileWizard 向导本地行为，modules.md §9.3/§9.4）：
// 语言/类型选项表 + 起步文档实时预览（防抖 IPC）+ 标题输入焦点收敛。
// （模块拆分：自 NewFileWizard.vue 逐字外移，逻辑等价；计时器/预览状态不出 composable。）
import { onMounted, ref, watch } from "vue";
import type { Ref } from "vue";
import { ipc } from "../services/ipc";
import type { DocKind, DocLanguage } from "../bindings";

/** 面向新手只放两种语言 / 四种类型：`ctex*` 与标准类一一对应，多一个选项就多一次犹豫。 */
export const LANGS: { value: DocLanguage; label: string; hint: string }[] = [
  { value: "chinese", label: "中文", hint: "用 ctex 文档类，中文开箱可用" },
  { value: "english", label: "英文", hint: "用标准文档类" },
];

export const KINDS: { value: DocKind; label: string; hint: string }[] = [
  { value: "article", label: "短文 / 论文", hint: "单篇文档，最常用" },
  { value: "report", label: "报告", hint: "带章（chapter）的长报告" },
  { value: "book", label: "书", hint: "书籍：章 + 双面排版" },
  { value: "beamer", label: "幻灯片", hint: "演示文稿" },
];

export function useNewFileWizard(lang: Ref<DocLanguage>, kind: Ref<DocKind>, title: Ref<string>) {
  /**
   * 打开后把焦点收进面板：一来 `Esc` 能直接取消（键盘事件从输入框冒泡到面板），
   * 二来文件树里那个行内输入框会**失焦**——它的 `blur` 处理器据此知道"向导接管了"，
   * 不会把正在新建的这一行收掉。
   */
  const titleInput = ref<HTMLInputElement | null>(null);
  onMounted(() => titleInput.value?.focus());

  /**
   * 骨架**预览**：内容由后端 `new_file_skeleton` 现算（core 那张表的唯一副本），
   * 本组件不另写一份"哪种语言对应哪个类"——预览与落盘产物因此不可能不一致。
   */
  const preview = ref("");
  const previewFailed = ref(false);

  async function refreshPreview() {
    try {
      preview.value = await ipc.newFileSkeleton(lang.value, kind.value, title.value.trim() || null);
      previewFailed.value = false;
    } catch {
      previewFailed.value = true; // 只是预览拿不到：不挡创建（创建失败才是真错误）
    }
  }

  let timer: ReturnType<typeof setTimeout> | undefined;
  /** 标题每敲一个字都发一次 IPC 没必要（内容就那么几行）；选项变化则立刻刷。 */
  function schedulePreview(delay = 0) {
    clearTimeout(timer);
    timer = setTimeout(refreshPreview, delay);
  }
  watch([lang, kind], () => schedulePreview());
  watch(title, () => schedulePreview(150));
  refreshPreview();

  return { preview, previewFailed, titleInput };
}