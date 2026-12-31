// useMathPreview（EditorPane 公式预览，roadmap ㊸ 切片 3）：悬停一个公式 → 单独编译它 → 浮层里给真实排版结果。
//
// 触发是**我们自己**的 `onMouseMove` + 去抖（不走 Monaco 的 hover provider：浮层要放一张画布，
// Monaco 的 hover 内容只能放 markdown）。
// （模块拆分：自 EditorPane.vue 逐字外移，逻辑等价。）
import { ref } from "vue";
import type * as monaco from "monaco-editor";
import { useCompileStore } from "../stores/compile";
import { ipc } from "../services/ipc";

export function useMathPreview(getEditor: () => monaco.editor.IStandaloneCodeEditor | null) {
  const compileStore = useCompileStore();
  const MATH_HOVER_DELAY_MS = 160;
  const mathCard = ref({ visible: false, x: 0, y: 0, pdfPath: "", message: "", formula: "", mode: "auto" });
  let mathTimer: number | undefined;
  /** 序号：迟到的响应必须丢掉（鼠标扫过一行会连续触发多次） */
  let mathSeq = 0;

  function hideMathCard() {
    mathCard.value.visible = false;
  }

  async function requestMathPreview(text: string, utf16Offset: number, x: number, y: number) {
    const seq = ++mathSeq;
    try {
      const p = await ipc.compileMath(text, utf16Offset);
      if (seq !== mathSeq) return; // 过期结果
      // 真机验收的可观测钩子（与 window.__previewLastReload 同款约定：只读、不驱动 UI）
      (window as unknown as Record<string, unknown>).__mathPreview = p;
      if (!p.hit) {
        hideMathCard();
        return;
      }
      mathCard.value = {
        visible: true,
        x,
        y,
        pdfPath: p.pdfPath ?? "",
        message: p.message ?? "",
        formula: p.formula ?? "",
        mode: p.mode,
      };
    } catch (err) {
      if (seq !== mathSeq) return;
      (window as unknown as Record<string, unknown>).__mathPreview = { hit: true, ok: false, message: String(err) };
      hideMathCard();
    }
  }

  function onEditorMouseMove(e: monaco.editor.IEditorMouseEvent) {
    // 主编译（queued/running）期间**不发起**悬停编译：库形态的引擎是**进程内全局锁**，此刻发起
    // 只会排队等锁（图出来时鼠标早走了），还会白占一次 30 s 上限的任务（roadmap §6.11.4 决定）。
    if (compileStore.phase === "running" || compileStore.phase === "queued") {
      // 诊断计数：真机验收要能把"守卫生效"与"这次悬停位置上本来就没有公式"区分开
      // （与 window.__mathPreview 同款只读可观测约定）。
      const w = window as unknown as Record<string, number>;
      w.__mathHoverSkipped = (w.__mathHoverSkipped ?? 0) + 1;
      window.clearTimeout(mathTimer);
      hideMathCard();
      return;
    }
    const position = e.target.position;
    const model = getEditor()?.getModel();
    if (!position || !model) {
      window.clearTimeout(mathTimer);
      hideMathCard();
      return;
    }
    const offset = model.getOffsetAt(position);
    const { posx: x, posy: y } = e.event;
    window.clearTimeout(mathTimer);
    mathTimer = window.setTimeout(() => void requestMathPreview(model.getValue(), offset, x, y), MATH_HOVER_DELAY_MS);
  }

  /** 释放去抖定时器（组件卸载时调用）。 */
  function disposeMathPreview() {
    window.clearTimeout(mathTimer);
  }

  return { mathCard, hideMathCard, onEditorMouseMove, disposeMathPreview };
}