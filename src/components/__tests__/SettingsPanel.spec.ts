// SettingsPanel 单测：锁四条**只在界面上成立**的契约——
// ① 设置分页（标签栏把外观/编译/引擎/项目/关于分开，别混成一长条）；
// ② 引擎页只剩 Tectonic 的资源（ADR-0015：引擎不可选、形态固定为内嵌——没有下拉、没有清单、
//    没有"存了但不生效"的形态开关，只剩 bundle / cache 两项资源）；
// ③ bundle 在磁盘上存的是上游认的 `file:///…`，界面上要显示成普通目录路径（用户不该看 URL 前缀）；
// ④ 关于页的第三方许可入口：点击只调后端命令（路径由后端解析，前端不硬编码），失败必须显示（不静默）。
// 路径的**归一化**（`E:\…` → `file:///E:/…`）在 core，由 `latteset-core` 的单测覆盖，不在这里重复。
import { describe, it, expect, vi, beforeEach } from "vitest";
import { mount, flushPromises } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import SettingsPanel from "../SettingsPanel.vue";
import { useSettingsStore } from "../../stores/settings";
import { ipc } from "../../services/ipc";
import type { Settings } from "../../bindings";

/** 后端 settings.json 的当前值（mock 自己的状态；每个用例前重置）。
 *  `tectonic` 在绑定里是可选字段（后端 `#[serde(default)]` 为兼容旧 settings.json），
 *  但这里是我们自己造的完整对象 ⇒ 收紧成必填，免得每处都写 `?.`。
 *  `notices` 是后端的一次性提示（`{id, level, message}`）：绑定重生成前先按结构写进夹具，
 *  这样后端加字段后本文件不必再动。 */
type PanelSettings = Omit<Settings, "tectonic"> & {
  tectonic: NonNullable<Settings["tectonic"]>;
  notices?: { id: string; level: string; message: string }[];
};
let stored: PanelSettings;
/** 最近一次 `update_settings` 的 patch（"恢复默认不再写 engine 键"就是靠它断言的）。 */
let lastPatch: Record<string, unknown> | null = null;

function freshSettings(bundle: string | null): PanelSettings {
  return {
    schema_version: 3,
    compile: { mode: "continuous", debounce_ms: 500, timeout_secs: 120 },
    tectonic: { bundle, cache_dir: null },
    root_file: null,
    notices: [],
  };
}

// A-06：关于页版本号来自运行时（`getVersion()`），不是前端硬编码
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(async () => "9.9.9"),
}));

// 桩，不是后端复刻：只把本文件用到的键写回（bundle），其余原样返回。
vi.mock("../../services/ipc", () => ({
  ipc: {
    getSettings: vi.fn(async () => structuredClone(stored)),
    updateSettings: vi.fn(async (patch: Record<string, unknown>) => {
      lastPatch = patch;
      if (patch.bundle !== undefined) {
        stored.tectonic.bundle = patch.bundle === "" ? null : (patch.bundle as string);
      }
      return structuredClone(stored);
    }),
    // 许可入口：默认成功；失败路径的用例自己 mockRejectedValueOnce（不静默的断言靠它）
    openLicenses: vi.fn(async () => {}),
  },
}));

beforeEach(() => {
  lastPatch = null;
  vi.mocked(ipc.openLicenses).mockReset().mockResolvedValue(null);
});

/** 点某个标签（标签栏是唯一入口，测试也走这条路，不直接改内部状态）。 */
async function openTab(w: ReturnType<typeof mount>, label: string) {
  const btn = w.findAll(".tab-btn").find((b) => b.text().startsWith(label));
  if (!btn) throw new Error(`没有「${label}」标签，现有：${w.findAll(".tab-btn").map((b) => b.text())}`);
  await btn.trigger("click");
  await flushPromises();
}

/**
 * 面板假定 store 已由 App 初始化过 ⇒ 这里直接把设置塞进 store，再挂载。
 * `tab` 显式指定要看哪一页：`activeTab` 是组件内状态（每次挂载都回到「外观」），
 * 所以每个用例都要经 mountPanel 的 openTab 显式点到目标页。
 */
async function mountPanel(bundle: string | null = null, tab = "引擎（Tectonic）") {
  stored = freshSettings(bundle);
  const pinia = createPinia();
  setActivePinia(pinia);
  useSettingsStore().setSettings(structuredClone(stored));
  const w = mount(SettingsPanel, { global: { plugins: [pinia] } });
  await flushPromises(); // 等 onMounted 里的资源回填
  await openTab(w, tab);
  return w;
}

describe("SettingsPanel：标签栏分页", () => {
  it("五个标签都在（引擎页点名 Tectonic、末页是「关于」），且第一页是「外观」", async () => {
    const w = await mountPanel(null, "外观");
    expect(w.findAll(".tab-btn").map((b) => b.text())).toEqual([
      "外观",
      "编译",
      "引擎（Tectonic）",
      "项目",
      "关于",
    ]);
    expect(w.find(".tab-btn.on").text()).toBe("外观");
    // 分页生效：别的页的字段**不在 DOM 里**（不是藏起来）
    expect(w.find("#set-theme").exists()).toBe(true);
    expect(w.find("#set-bundle-source").exists()).toBe(false);
    expect(w.find("#set-root").exists()).toBe(false);
    expect(w.find("#open-notices").exists()).toBe(false);
    // 引擎页不再有"存了但不生效"的提示点（ADR-0015：没有别的引擎可选了）
    expect(w.find(".tab-dot").exists()).toBe(false);
    w.unmount();
  });

  it("每页只渲染自己那组字段", async () => {
    const cases: [string, string, string][] = [
      ["编译", "#set-mode", "#set-bundle-source"],
      ["引擎（Tectonic）", "#set-bundle-source", "#set-mode"],
      ["项目", "#set-root", "#set-bundle-source"],
      ["关于", "#open-notices", "#set-mode"],
    ];
    for (const [tab, present, absent] of cases) {
      const w = await mountPanel(null, tab);
      expect(w.find(present).exists(), `${tab} 页应有 ${present}`).toBe(true);
      expect(w.find(absent).exists(), `${tab} 页不该有 ${absent}`).toBe(false);
      w.unmount();
    }
  });

  it("方向键切页（tablist 的键盘约定）", async () => {
    const w = await mountPanel(null, "外观");
    await w.find(".settings-tabs").trigger("keydown", { key: "ArrowRight" });
    expect(w.find(".tab-btn.on").text()).toBe("编译");
    await w.find(".settings-tabs").trigger("keydown", { key: "ArrowRight" });
    expect(w.find(".tab-btn.on").text()).toBe("引擎（Tectonic）");
    await w.find(".settings-tabs").trigger("keydown", { key: "ArrowLeft" });
    expect(w.find(".tab-btn.on").text()).toBe("编译");
    await w.find(".settings-tabs").trigger("keydown", { key: "End" });
    expect(w.find(".tab-btn.on").text()).toBe("关于");
    w.unmount();
  });

  it("记住上次看的那页（关掉重开不必再点一次）", async () => {
    const first = await mountPanel(null, "项目");
    expect(first.find(".tab-btn.on").text()).toBe("项目");
    first.unmount(); // 面板是 v-if 挂载的：关掉即卸载
    const second = await mountPanel(null, "项目");
    expect(second.find(".tab-btn.on").text()).toBe("项目");
    second.unmount();
  });
});

// ADR-0015：引擎只剩 Tectonic ⇒ 页签里没有"选谁"，也没有形态开关，只剩 bundle / cache 两项资源。
describe("SettingsPanel：引擎页（唯一引擎，ADR-0015）", () => {
  it("没有引擎下拉、没有引擎清单文案", async () => {
    const w = await mountPanel();
    expect(w.find("#set-engine").exists()).toBe(false);
    expect(w.find("select#set-engine").exists()).toBe(false);
    expect(w.text()).not.toContain("TeX 引擎");
    expect(w.text()).not.toContain("（不可用）");
    w.unmount();
  });

  it("页标题点名 Tectonic，并说明引擎固定为内嵌（不再暗示可选）", async () => {
    const w = await mountPanel();
    expect(w.find("#tabpanel-engine .sec-title").text()).toBe("编译引擎（Tectonic）");
    expect(w.text()).toContain("引擎固定为");
    expect(w.text()).toContain("内嵌 Tectonic");
    w.unmount();
  });

  it("两项资源都在：宏包集 / 缓存目录（形态设置已随 v3 删除）", async () => {
    for (const bundle of [null, "file:///E:/bundles/tex"] as const) {
      const w = await mountPanel(bundle);
      // 形态开关已删除：不存在"驱动形态"按钮组
      expect(w.find("#set-form").exists()).toBe(false);
      expect(w.find("#set-bundle-source").exists()).toBe(true);
      expect(w.find("#set-bundle-path").exists()).toBe(!!bundle);
      expect(w.find("#set-cache").exists()).toBe(true);
      w.unmount();
    }
  });

  it("「恢复默认」先二次确认（A-14）：列出影响范围，确认后才写 patch，且不写 engine 键", async () => {
    const w = await mountPanel();
    const reset = w.findAll("button").find((b) => b.text() === "恢复编译项默认")!;
    await reset.trigger("click");
    await flushPromises();
    // 确认前不得动设置
    expect(lastPatch).toBeNull();
    const dialog = w.find('[data-testid="confirm-dialog"]');
    expect(dialog.exists()).toBe(true);
    expect(dialog.text()).toContain("根文件覆盖与引擎资源设置");
    expect(dialog.text()).toContain("防抖 = 500 毫秒");

    await w.find('[data-testid="confirm-ok"]').trigger("click");
    await flushPromises();
    expect(lastPatch, "恢复默认应发过一次 patch").not.toBeNull();
    expect(Object.keys(lastPatch!)).not.toContain("engine");
    expect(lastPatch).toMatchObject({ mode: "continuous", debounce_ms: 500, timeout_secs: 120 });
    w.unmount();
  });

  it("Tectonic 段只在自己的页里（切到别的页不该带走它）", async () => {
    const w = await mountPanel(null, "引擎（Tectonic）");
    expect(w.find("#set-bundle-source").exists()).toBe(true);
    await openTab(w, "编译");
    expect(w.find("#set-bundle-source").exists()).toBe(false);
    expect(w.find("#set-mode").exists()).toBe(true);
    w.unmount();
  });
});

describe("SettingsPanel：未应用输入（A-15/C-14）", () => {
  it("有未应用输入时切页先确认；取消则留在原页且输入不丢", async () => {
    const w = await mountPanel(null, "编译");
    await w.find("#set-debounce").setValue("700");
    expect(w.find('[data-testid="pending-inputs"]').exists()).toBe(true);

    await openTab(w, "项目"); // 触发确认框
    expect(w.find('[data-testid="confirm-dialog"]').exists()).toBe(true);
    expect(w.find(".tab-btn.on").text()).toBe("编译");

    await w.find('[data-testid="confirm-cancel"]').trigger("click");
    await flushPromises();
    expect(w.find(".tab-btn.on").text()).toBe("编译");
    // 输入没有被清掉（不丢输入）
    expect((w.find("#set-debounce").element as HTMLInputElement).value).toBe("700");
    w.unmount();
  });

  it("确认丢弃后才切页", async () => {
    const w = await mountPanel(null, "编译");
    await w.find("#set-timeout").setValue("999");
    await openTab(w, "项目");
    await w.find('[data-testid="confirm-ok"]').trigger("click");
    await flushPromises();
    expect(w.find(".tab-btn.on").text()).toBe("项目");
    w.unmount();
  });
});

// B-23：防抖/超时越界要可见说明；不静默改值
describe("SettingsPanel：数值范围提示（B-23）", () => {
  it("防抖超出上限：提示被调整到上限，并把值写进设置", async () => {
    const w = await mountPanel(null, "编译");
    await w.find("#set-debounce").setValue("99999");
    await w.find("#set-debounce").trigger("blur");
    await flushPromises();
    expect(w.find('[data-testid="range-note"]').text()).toContain("5000");
    expect(lastPatch).toMatchObject({ debounce_ms: 5000 });
    w.unmount();
  });

  it("字段下给出范围与默认值", async () => {
    const w = await mountPanel(null, "编译");
    expect(w.text()).toContain("范围 100–5000 毫秒（默认 500）");
    expect(w.text()).toContain("范围 5–1800 秒（默认 120）");
    w.unmount();
  });
});

describe("SettingsPanel：bundle 路径的展示形态", () => {
  it("磁盘上的 file:/// URL 显示成普通 Windows 路径", async () => {
    const w = await mountPanel("file:///E:/Works/tex-presso/test_file/tectonic-bundle");
    const text = w.text();
    expect(text).toContain("当前：E:/Works/tex-presso/test_file/tectonic-bundle");
    expect(text).not.toContain("file:///");
    w.unmount();
  });

  it("POSIX 形态的 file:/// 只剥掉前缀、保留根斜杠", async () => {
    const w = await mountPanel("file:///home/u/bundle");
    expect(w.text()).toContain("当前：/home/u/bundle");
    w.unmount();
  });

  it("相对路径（上游认的第二种给法）原样显示", async () => {
    const w = await mountPanel("bundles/local");
    expect(w.text()).toContain("当前：bundles/local");
    w.unmount();
  });

  it("输入框回填的也是无前缀形态（与「当前：」一致）", async () => {
    // 输入框要在 bundle 区可见时才有值：先选「本地目录」（三档来源：内置 / 在线 / 本地）
    const w = await mountPanel("file:///E:/Works/bundle");
    const localBtn = w.findAll("#set-bundle-source .seg-btn")[2];
    await localBtn.trigger("click");
    await flushPromises();
    const input = w.find<HTMLInputElement>("#set-bundle-path");
    expect(input.exists()).toBe(true);
    expect(input.element.value).toBe("E:/Works/bundle");
    w.unmount();
  });
});

// T16 / ADR-0016 候选 A：宏包集来源三档（内置精简集默认 / 在线完整集显式 / 本地目录），
// 且**不静默回退**——只有用户点「在线完整」才把来源写成在线地址。
describe("SettingsPanel：宏包集来源三档（ADR-0016 候选 A）", () => {
  it("默认（未设置）显示「内置精简宏包集」，且不出现本地路径输入框", async () => {
    const w = await mountPanel(null);
    const label = w.find("#set-bundle-current").text();
    expect(label).toContain("内置精简宏包集");
    expect(w.find("#set-bundle-path").exists()).toBe(false);
    // 三档按钮都在
    expect(w.findAll("#set-bundle-source .seg-btn").map((b) => b.text())).toEqual([
      "内置精简宏包集",
      "在线完整宏包集",
      "本地目录宏包集",
    ]);
    w.unmount();
  });

  it("点「在线完整宏包集」才把默认在线地址显式写进设置（不静默改网络）", async () => {
    const w = await mountPanel(null);
    const onlineBtn = w.findAll("#set-bundle-source .seg-btn")[1];
    await onlineBtn.trigger("click");
    await flushPromises();
    expect(lastPatch).toMatchObject({ bundle: expect.stringMatching(/^https:\/\//) });
    expect(w.find("#set-bundle-current").text()).toContain("在线完整宏包集");
    w.unmount();
  });

  it("从在线切回「内置精简宏包集」写空串 = 清除（不保留在线地址）", async () => {
    const w = await mountPanel("https://relay.fullyjustified.net/default_bundle_v33.tar");
    const shippedBtn = w.findAll("#set-bundle-source .seg-btn")[0];
    await shippedBtn.trigger("click");
    await flushPromises();
    expect(lastPatch).toMatchObject({ bundle: "" });
    expect(w.find("#set-bundle-current").text()).toContain("内置精简宏包集");
    w.unmount();
  });

  it("本地目录为空时给可行动提示（不写设置）", async () => {
    const w = await mountPanel("file:///E:/Works/bundle");
    const input = w.find<HTMLInputElement>("#set-bundle-path");
    await input.setValue("   ");
    const apply = w.findAll("button").find((b) => b.text() === "应用")!;
    await apply.trigger("click");
    await flushPromises();
    expect(lastPatch, "空输入不得写设置").toBeNull();
    expect(w.text()).toContain("本地目录不能为空");
    w.unmount();
  });
});

// C-06：分段选择器的 label 以前 `for` 指向 `div`（无效关联）；改成 radiogroup + aria-labelledby，
// 选项带 aria-checked，且全页面不留悬空 label[for]。
describe("SettingsPanel：控件可标注（C-06）", () => {
  it("分段选择器是 radiogroup（label 不再指向 div），选项带 aria-checked", async () => {
    const w = await mountPanel(null, "外观");
    const theme = w.find("#set-theme");
    expect(theme.attributes("role")).toBe("radiogroup");
    expect(theme.attributes("aria-labelledby")).toBe("set-theme-label");
    expect(w.find("#set-theme-label").text()).toBe("主题");
    expect(theme.findAll('[role="radio"]')).toHaveLength(3);

    await openTab(w, "编译");
    expect(w.find("#set-mode").attributes("role")).toBe("radiogroup");
    expect(w.find("#set-mode button").attributes("aria-checked")).toBe("true");
    expect(w.find("#set-wizard").attributes("role")).toBe("radiogroup");

    await openTab(w, "引擎（Tectonic）");
    const bundleGroup = w.find("#set-bundle-source");
    expect(bundleGroup.attributes("role")).toBe("radiogroup");
    // 三档全部是 radio（此前漏了「本地目录宏包集」），aria-checked 与当前来源一致
    const radios = () => w.findAll('#set-bundle-source [role="radio"]');
    expect(radios()).toHaveLength(3);
    expect(radios().map((r) => r.attributes("aria-checked"))).toEqual(["true", "false", "false"]);

    // 切换来源后 aria-checked 跟着更新（不是写死的）
    await radios()[1].trigger("click");
    await flushPromises();
    expect(radios().map((r) => r.attributes("aria-checked"))).toEqual(["false", "true", "false"]);
    w.unmount();
  });

  it("没有悬空 label[for]（每个 for 都指向本页存在的控件）", async () => {
    for (const tab of ["外观", "编译", "引擎（Tectonic）", "项目"]) {
      const w = await mountPanel(null, tab);
      for (const label of w.findAll("label[for]")) {
        const id = label.attributes("for")!;
        expect(w.find(`#${id}`).exists(), `${tab} 页 label[for=${id}] 指向不存在的控件`).toBe(true);
      }
      w.unmount();
    }
  });
});

// T21b / G-L3：第三方许可材料（NOTICE + GPL 字体源码）随安装包分发。
// 前端**不硬编码路径**：入口只调后端 `open_licenses`（后端解析资源目录并交系统打开），
// 缺资源时显示可行动错误 —— 不静默。
describe("SettingsPanel：关于页 / 第三方许可入口（G-L3）", () => {
  it("关于页显示运行时版本号（A-06，非硬编码）", async () => {
    const internals = window as unknown as { __TAURI_INTERNALS__?: unknown };
    internals.__TAURI_INTERNALS__ = {};
    try {
      const w = await mountPanel(null, "关于");
      await flushPromises();
      expect(w.text()).toContain("Latteset 9.9.9");
      w.unmount();
    } finally {
      delete internals.__TAURI_INTERNALS__;
    }
  });

  it("关于页有许可入口，文案如实（Tectonic MIT / 宏包集许可 / biber 边界 / 源码位置）", async () => {
    const w = await mountPanel(null, "关于");
    expect(w.find("#open-notices").exists()).toBe(true);
    expect(w.find("#open-sources").exists()).toBe(true);
    const text = w.text();
    expect(text).toContain("Tectonic");
    expect(text).toContain("MIT");
    expect(text).toContain("LPPL");
    expect(text).toContain("biber"); // 能力边界要写清：不运行外部工具
    expect(text).toContain("licenses/sources/"); // GPL 字体源码随包位置
    w.unmount();
  });

  it("点「打开第三方声明」只调后端命令（notices），前端不传路径", async () => {
    const w = await mountPanel(null, "关于");
    await w.find("#open-notices").trigger("click");
    await flushPromises();
    expect(ipc.openLicenses).toHaveBeenCalledTimes(1);
    expect(ipc.openLicenses).toHaveBeenCalledWith("notices");
    expect(w.find(".field-hint.err").exists()).toBe(false);
    w.unmount();
  });

  it("点「打开字体源码目录」调 sources", async () => {
    const w = await mountPanel(null, "关于");
    await w.find("#open-sources").trigger("click");
    await flushPromises();
    expect(ipc.openLicenses).toHaveBeenCalledWith("sources");
    w.unmount();
  });

  it("缺资源时不静默：后端错误原文可见（含重装/手动路径的行动指引）", async () => {
    vi.mocked(ipc.openLicenses).mockRejectedValueOnce({
      code: "NotFound",
      message:
        "找不到第三方许可声明：C:\\app\\licenses\\THIRD-PARTY-NOTICES.md。安装包可能不完整或被清理；请重新安装 Latteset。",
    });
    const w = await mountPanel(null, "关于");
    await w.find("#open-notices").trigger("click");
    await flushPromises();
    const err = w.find(".field-hint.err");
    expect(err.exists()).toBe(true);
    expect(err.text()).toContain("打开许可材料失败");
    expect(err.text()).toContain("找不到第三方许可声明");
    expect(err.text()).toContain("重新安装");
    w.unmount();
  });

  it("打开成功不留错误（点击前先清掉上一次的失败提示）", async () => {
    vi.mocked(ipc.openLicenses).mockRejectedValueOnce({ code: "Internal", message: "系统未关联程序" });
    const w = await mountPanel(null, "关于");
    await w.find("#open-notices").trigger("click");
    await flushPromises();
    expect(w.find(".field-hint.err").exists()).toBe(true);

    await w.find("#open-sources").trigger("click");
    await flushPromises();
    expect(ipc.openLicenses).toHaveBeenCalledWith("sources");
    expect(w.find(".field-hint.err").exists()).toBe(false);
    w.unmount();
  });
});
