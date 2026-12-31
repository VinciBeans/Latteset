// editor-report 的早期探针脚本（BOOTSTRAP + P0-P2；模块拆分：自 editor-report.mjs 逐字外移）。
//
// 探针是 String.raw 脚本文本，由主流程经 session.eval/step 逐个注入执行；
// 后期探针（P3-P7）仍在 editor-report.mjs（下一步外移）。

/** 引导：模块加载器 + 内存读数（注入一次，后续探针都用它）。 */
const BOOTSTRAP = String.raw`
window.__perf = (() => {
  const cache = new Map();
  const urls = () => performance.getEntriesByType("resource").map((e) => e.name);
  async function mod(...needles) {
    for (const needle of needles) {
      if (cache.has(needle)) return cache.get(needle);
      const hit = urls().filter((n) => n.includes(needle));
      if (!hit.length) continue;
      // 优先无 query 的 URL：带 ?t= 的 HMR 版本会被当成另一个模块，重复执行会重建 store
      const url = hit.find((n) => !n.includes("?")) || hit[0];
      const m = await import(url);
      cache.set(needle, m);
      return m;
    }
    throw new Error("模块未加载：" + needles.join(" | "));
  }
  const mem = () => (performance.memory ? performance.memory.usedJSHeapSize : 0);
  const memTotal = () => (performance.memory ? performance.memory.totalJSHeapSize : 0);
  // 堆读数会被 GC 抖动（实测出现过"打开 41 个标签后堆反而少了 11MB"）——静置后取 3 次中位
  const memStable = async (waitMs = 600) => {
    await new Promise((r) => setTimeout(r, waitMs));
    const s = [mem(), mem(), mem()].sort((a, b) => a - b);
    return s[1];
  };
  const mb = (b) => Math.round((b / 1048576) * 100) / 100;
  // JS 字符串的 .length 是 UTF-16 码元数：中文文本下会比 UTF-8 字节数小约 3 倍 —— 规模口径一律用它
  const utf8 = (s) => new Blob([s]).size;
  return { mod, mem, memTotal, memStable, mb, utf8, urls };
})();
"ready"`;

/** P0 让窗口切到本档夹具（不依赖 VITE_LATTESET_PROJECT，一个会话里可连跑多档）。 */
const P0_SWITCH = String.raw`
(async () => {
  const { mod } = window.__perf;
  const { useProjectStore } = await mod("/src/stores/project.ts");
  const ps = useProjectStore();
  const want = "__TIER_DIR__";
  const norm = (p) => (p || "").replace(/\\/g, "/").toLowerCase();
  const texCount = () => (ps.tree || []).filter((e) => !e.is_dir && /\.tex$/i.test(e.name)).length;
  if (norm(ps.root) === norm(want) && texCount() >= __TIER_TEX_COUNT__) {
    return { switched: false, root: ps.root, texFiles: texCount() };
  }
  await ps.openProject(want);
  const deadline = Date.now() + 30000;
  while (Date.now() < deadline && !(norm(ps.root) === norm(want) && texCount() >= __TIER_TEX_COUNT__)) {
    await new Promise((r) => setTimeout(r, 100));
  }
  await new Promise((r) => setTimeout(r, 400)); // 等 watch/大纲稳定
  return { switched: true, root: ps.root, texFiles: texCount() };
})()`;

/** P1 环境与项目：文件数、树规模、已打开标签、常驻内存。 */
const P1_ENV = String.raw`
(async () => {
  const { mod, mem, mb } = window.__perf;
  const { useProjectStore } = await mod("/src/stores/project.ts");
  const { useEditorStore } = await mod("/src/stores/editor.ts");
  const ps = useProjectStore();
  const es = useEditorStore();
  const walk = (nodes) => (nodes || []).reduce((a, n) => a + 1 + walk(n.children), 0);
  const tree = ps.tree || [];
  const tex = tree.filter((e) => !e.is_dir && /\.tex$/i.test(e.name));
  return {
    root: ps.root,
    rootFile: ps.project?.root_file ?? null,
    treeNodes: walk(tree),
    texFiles: tex.length,
    openTabs: es.tabs.length,
    memMB: mb(mem()),
  };
})()`;

/** P2 打开全部 .tex 标签（真实路径：IPC 读盘 + store + Monaco model）。 */
const P2_OPEN_ALL = String.raw`
(async () => {
  const { mod, memTotal, memStable, mb, utf8 } = window.__perf;
  const monaco = await mod("deps/monaco-editor.js", "/monaco-editor/esm/vs/editor/editor.api.js", "/monaco-editor/esm/vs/editor/editor.main.js");
  const { useProjectStore } = await mod("/src/stores/project.ts");
  const { useEditorStore } = await mod("/src/stores/editor.ts");
  const ps = useProjectStore();
  const es = useEditorStore();
  // 可重复运行：先关掉所有已打开标签，保证测到的是"从零打开全部文件"（否则第二次跑只剩切换成本）
  for (const t of [...es.tabs]) {
    try { es.closeTab(t.path); } catch (e) { /* 忽略单个失败 */ }
  }
  await new Promise((r) => requestAnimationFrame(() => r()));
  const files = (ps.tree || [])
    .filter((e) => !e.is_dir && /\.tex$/i.test(e.name))
    .map((e) => e.path)
    .sort();
  const modelsBefore = monaco.editor.getModels().length;
  const before = await memStable(300);
  const perFile = [];
  const t0 = performance.now();
  for (const f of files) {
    const t = performance.now();
    try { await es.openFile(f, 1); } catch (e) { /* 单个失败不打断整体 */ }
    perFile.push(Math.round((performance.now() - t) * 100) / 100);
  }
  const storeMs = Math.round(performance.now() - t0);
  // openFile 只做「IPC 读盘 + store.buffers」；Monaco model 由 EditorPane 在 activePath 变化时
  // 按需创建（getModel → createModel → setModel）——等它建完，才是"打开 N 个标签"的端到端成本。
  const t1 = performance.now();
  const deadline = Date.now() + 20000;
  while (monaco.editor.getModels().length - modelsBefore < files.length && Date.now() < deadline) {
    await new Promise((r) => requestAnimationFrame(() => r()));
  }
  const modelsReadyMs = Math.round(performance.now() - t1);
  const models = monaco.editor.getModels();
  let bufBytes = 0;
  for (const [, content] of es.buffers) bufBytes += utf8(content);
  const after = await memStable(600);
  return {
    count: files.length,
    storeMs,
    modelsReadyMs,
    e2eMs: storeMs + modelsReadyMs,
    perFileMs: perFile,
    medianPerFileMs: perFile.slice().sort((a, b) => a - b)[Math.floor(perFile.length / 2)] ?? 0,
    modelsBefore,
    modelsAfter: models.length,
    modelsCreated: models.length - modelsBefore,
    bufferMB: mb(bufBytes),
    memBeforeMB: mb(before),
    memAfterMB: mb(after),
    memDeltaMB: mb(after - before),
    memTotalMB: mb(memTotal()),
  };
})()`;

export { BOOTSTRAP, P0_SWITCH, P1_ENV, P2_OPEN_ALL };
