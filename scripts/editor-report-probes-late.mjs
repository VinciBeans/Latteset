// editor-report 的后期探针脚本（P3-P7；模块拆分：自 editor-report.mjs 逐字外移）。
//
// 探针是 String.raw 脚本文本，由主流程经 session.eval/step 逐个注入执行；
// 早期探针（BOOTSTRAP + P0-P2）在 editor-report-probes-early.mjs。

/**
 * P3 每击键 A/B（顺序受控交替 5 轮，丢弃首轮）。
 * A = 真实编辑器实例（含我们的 onDidChangeModelContent → getValue + markDirty），
 * B = 同内容、同语言的裸 Monaco。
 * 两个模型都是**临时模型**（内容 = 活动文件），测完还原 —— 不污染用户文档。
 */
const P3_PER_KEY = String.raw`
(async () => {
  const { mod, utf8 } = window.__perf;
  const monaco = await mod("deps/monaco-editor.js", "/monaco-editor/esm/vs/editor/editor.api.js", "/monaco-editor/esm/vs/editor/editor.main.js");
  // 先把活动文件切到 fixture 的 editTarget（288KB 的章）：打开全部标签后停在的是排序最后的
  // main.tex（几百字节），在它上面测每击键/折叠只会得到无意义的数字（2026-09 实测踩过）。
  const { useEditorStore } = await mod("/src/stores/editor.ts");
  const es = useEditorStore();
  if ("__EDIT_TARGET__") {
    try { await es.openFile("__EDIT_TARGET__", 1); } catch (e) { /* 切不过去就按当前文件测 */ }
    await new Promise((r) => requestAnimationFrame(() => r()));
    await new Promise((r) => setTimeout(r, 50));
  }
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;left:-9999px;top:0;width:900px;height:600px";
  document.body.appendChild(host);

  const editors = monaco.editor.getEditors ? monaco.editor.getEditors() : [];
  const real = editors.find((e) => e.getModel() && /\.tex$/.test(e.getModel().uri.path)) || editors[0] || null;
  if (!real) throw new Error("找不到真实编辑器实例（monaco.editor.getEditors() 为空）");

  const original = real.getModel();
  const text = original.getValue();
  const lang = original.getLanguageId ? original.getLanguageId() : "latex";
  const tmpA = monaco.editor.createModel(text, lang);
  // 裸编辑器的 model 要单独存引用：editor.dispose() 不会 dispose 它，漏掉会污染后面的 model 计数
  const tmpB = monaco.editor.createModel(text, lang);
  const bare = monaco.editor.create(host, { model: tmpB, language: lang, minimap: { enabled: false } });

  const N = ${"__KEYS__"};
  const measure = (ed) => {
    const t0 = performance.now();
    for (let i = 0; i < N; i++) ed.trigger("keyboard", "type", { text: "x" });
    return (performance.now() - t0) / N;
  };

  const longtasks = [];
  const po = new PerformanceObserver((list) => { for (const e of list.getEntries()) longtasks.push(Math.round(e.duration * 100) / 100); });
  try { po.observe({ entryTypes: ["longtask"] }); } catch (e) { /* 不支持则跳过 */ }

  const roundsA = [], roundsB = [];
  real.setModel(tmpA);
  try {
    for (let r = 0; r < 5; r++) {           // 交替 5 轮：A,B,A,B…（首轮整体丢弃；实测轮间漂移明显）
      roundsA.push(measure(real));
      roundsB.push(measure(bare));
    }
  } finally {
    real.setModel(original);
    po.disconnect();
    bare.dispose();
    tmpA.dispose();
    tmpB.dispose();
    host.remove();
  }
  const med = (a) => a.slice().sort((x, y) => x - y)[Math.floor(a.length / 2)];
  const warm = (a) => a.slice(1); // 丢弃第 1 轮（JIT 预热）
  const A = med(warm(roundsA)), B = med(warm(roundsB));
  return {
    keys: N,
    roundsA: roundsA.map((v) => Math.round(v * 1000) / 1000),
    roundsB: roundsB.map((v) => Math.round(v * 1000) / 1000),
    aMs: Math.round(A * 1000) / 1000,
    bMs: Math.round(B * 1000) / 1000,
    netMs: Math.round((A - B) * 1000) / 1000,
    modelBytes: utf8(text),
    longtasks,
    longtaskMaxMs: longtasks.length ? Math.max(...longtasks) : 0,
  };
})()`;

/** P4 折叠提供者（我们自己的全量扫描）。 */
const P4_FOLDING = String.raw`
(async () => {
  const { mod, utf8 } = window.__perf;
  const monaco = await mod("deps/monaco-editor.js", "/monaco-editor/esm/vs/editor/editor.api.js", "/monaco-editor/esm/vs/editor/editor.main.js");
  const { latexFoldingProvider } = await mod("/src/latexSuggest.ts");
  const editors = monaco.editor.getEditors ? monaco.editor.getEditors() : [];
  const real = editors.find((e) => e.getModel() && /\.tex$/.test(e.getModel().uri.path)) || editors[0];
  if (!real) throw new Error("找不到真实编辑器实例");
  // 依赖 P3 已把活动文件切到 editTarget（288KB 章）：模型太小会让这个数字失去意义。
  const model = real.getModel();
  const runs = [];
  for (let i = 0; i < 5; i++) {
    const t = performance.now();
    await latexFoldingProvider.provideFoldingRanges(model);
    runs.push(Math.round((performance.now() - t) * 100) / 100);
  }
  return { runsMs: runs, medianMs: runs.slice().sort((a, b) => a - b)[2], modelBytes: utf8(model.getValue()) };
})()`;

/** P5 大纲往返（真实 IPC + Rust 解析；① 全量首扫 ② 无变化增量）。 */
const P5_OUTLINE = String.raw`
(async () => {
  const { mod, utf8 } = window.__perf;
  const { useEditorStore } = await mod("/src/stores/editor.ts");
  const { ipc } = await mod("/src/services/ipc.ts");
  const es = useEditorStore();
  const openPaths = [];
  const all = [];
  for (const [path, content] of es.buffers) { openPaths.push(path); all.push({ path, content }); }
  let totalBytes = 0;
  for (const b of all) totalBytes += utf8(b.content);
  // 「编辑了一个文件」的稳态样本要取那个大章（不是 main.tex）
  const targetName = "__EDIT_TARGET__".split("/").pop() || "";
  const picked = all.find((b) => b.path.endsWith("/" + targetName) || b.path.endsWith("\\" + targetName)) || all[all.length - 1];
  const one = picked ? [picked] : [];

  const timeIt = async (fn) => { const t = performance.now(); await fn(); return Math.round((performance.now() - t) * 100) / 100; };
  const med = (a) => a.slice().sort((x, y) => x - y)[Math.floor(a.length / 2)];

  // 三条路径必须分开报（否则会把冷路径当成稳态）：
  //   full     = 全部缓冲 → 项目打开 / 根文件切换那一次
  //   incrOne  = 1 个变化缓冲 → **⑦a 的稳态场景**（编辑一个文件后编译成功）
  //   incrZero = 0 个变化缓冲 → 编译成功但没编辑
  const full = [], incrOne = [], incrZero = [];
  for (let i = 0; i < 3; i++) full.push(await timeIt(() => ipc.getOutline(all, null, openPaths)));
  for (let i = 0; i < 3; i++) incrOne.push(await timeIt(() => ipc.getOutline(one, null, openPaths)));
  for (let i = 0; i < 3; i++) incrZero.push(await timeIt(() => ipc.getOutline([], null, openPaths)));
  return {
    openPaths: openPaths.length,
    bufferMB: Math.round((totalBytes / 1048576) * 100) / 100,
    editedFileBytes: picked ? utf8(picked.content) : 0,
    fullMs: full, fullMedianMs: med(full),
    incrOneMs: incrOne, incrOneMedianMs: med(incrOne),
    incrZeroMs: incrZero, incrZeroMedianMs: med(incrZero),
  };
})()`;

/** P6 纯模型创建：20 个 1 MB model（门槛的原意：模型创建成本，不含读盘）。 */
const P6_MODELS = String.raw`
(async () => {
  const { mod } = window.__perf;
  const monaco = await mod("deps/monaco-editor.js", "/monaco-editor/esm/vs/editor/editor.api.js", "/monaco-editor/esm/vs/editor/editor.main.js");
  const oneMB = "x".repeat(1048576);
  const models = [];
  const t0 = performance.now();
  for (let i = 0; i < 20; i++) models.push(monaco.editor.createModel(oneMB, "latex"));
  const totalMs = Math.round((performance.now() - t0) * 100) / 100;
  for (const m of models) m.dispose();
  return { count: 20, sizeMBEach: 1, totalMs, perModelMs: Math.round((totalMs / 20) * 1000) / 1000 };
})()`;

/** P7 关闭全部标签 → 内存回收（多文件长会话的真实风险：关掉标签后 model/缓冲是否释放）。 */
const P7_CLOSE_ALL = String.raw`
(async () => {
  const { mod, memTotal, memStable, mb } = window.__perf;
  const monaco = await mod("deps/monaco-editor.js", "/monaco-editor/esm/vs/editor/editor.api.js", "/monaco-editor/esm/vs/editor/editor.main.js");
  const { useEditorStore } = await mod("/src/stores/editor.ts");
  const es = useEditorStore();
  const modelsBefore = monaco.editor.getModels().length;
  const before = await memStable(300);
  const tabs = es.tabs.length;
  const buffersBefore = es.buffers.size;
  for (const t of [...es.tabs]) {
    try { es.closeTab(t.path); } catch (e) { /* 忽略单个失败 */ }
  }
  await new Promise((r) => setTimeout(r, 250)); // 等 EditorPane 的 tabs watcher flush（dispose model）
  const after = await memStable(600);
  return {
    closedTabs: tabs,
    tabsLeft: es.tabs.length,
    buffersBefore,
    buffersAfter: es.buffers.size,
    modelsBefore,
    modelsAfter: monaco.editor.getModels().length,
    memBeforeMB: mb(before),
    memAfterMB: mb(after),
    memDeltaMB: mb(after - before),
    memTotalMB: mb(memTotal()),
  };
})()`;

export { P3_PER_KEY, P4_FOLDING, P5_OUTLINE, P6_MODELS, P7_CLOSE_ALL };
