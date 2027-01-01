<template>
        <!-- 关于 / 第三方许可（T21b / G-L3）：声明与 GPL 字体源码随安装包分发，落点由后端解析后交系统打开。
             文案如实：内嵌引擎不运行外部工具（biber/makeindex/glossaries），与状态栏的能力边界提示同口径。 -->
        <section class="sec" id="tabpanel-about" role="tabpanel">
          <h3 class="sec-title">关于</h3>
          <p class="field-hint">
            <b>Latteset{{ appVersion ? ` ${appVersion}` : "" }}</b>：LaTeX 编辑器。编译引擎固定为内嵌 <b>Tectonic</b>（MIT 许可，随产品静态链接），
            不依赖本机 TeX Live / latexmk。
          </p>

          <div class="field">
            <label class="field-label">第三方组件</label>
            <p class="field-hint">
              内置精简宏包集以 LPPL 系许可为主，另含 OFL（amsfonts）、GFL（Latin Modern）、
              Knuth（CM）与 GPL 字体（Fandol / zapfding）等；Rust / C 依赖与逐包清单见第三方声明。
            </p>
            <p class="field-hint">
              内嵌引擎<b>不运行外部工具</b>：文档请求 biber 时参考文献可能未解析（biblatex 请用
              <code>backend=bibtex</code>，或先自行生成 <code>.bbl</code>）；makeindex / glossaries 也不会自动运行。
              出现这类情况时，状态栏会给出提示。
            </p>
            <p class="field-hint">
              GPL 字体的源码（Fandol 6 套 + zapfding AFM）随安装包分发在
              <code>licenses/sources/</code> 下。
            </p>
          </div>

          <div class="field">
            <label class="field-label">许可材料</label>
            <div class="root-row">
              <button
                class="btn small"
                id="open-notices"
                :disabled="licenseOpening !== null"
                title="用系统默认程序打开随安装包分发的 THIRD-PARTY-NOTICES.md"
                @click="openLicenses('notices')"
              >打开第三方声明</button>
              <button
                class="btn small"
                id="open-sources"
                :disabled="licenseOpening !== null"
                title="在文件管理器中打开随包分发的 GPL 字体源码目录"
                @click="openLicenses('sources')"
              >打开字体源码目录</button>
            </div>
            <p class="field-hint err" v-if="licenseError">{{ licenseError }}</p>
          </div>
        </section>
</template>

<script setup lang="ts">
// 关于页（版本号 + 第三方许可材料入口）——模块拆分：自 SettingsPanel.vue 逐字外移。
// 父组件以 v-if="activeTab === 'about'" 控制挂载。
import { onMounted, ref } from "vue";
import { getVersion } from "@tauri-apps/api/app";
import { ipc } from "../services/ipc";

/** A-06：关于页版本号来自运行时（`getVersion()`，不硬编码、不新增后端命令）。 */
const appVersion = ref("");
async function loadVersion() {
  // 单测/纯浏览器里没有 Tauri 运行时：静默跳过，别让面板挂载失败。
  if (!(window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__) return;
  try {
    appVersion.value = await getVersion();
  } catch (e) {
    console.error("读取版本号失败：", e);
  }
}
onMounted(loadVersion);

// ---------------------------------------------------------------- 关于 / 第三方许可（T21b）

/**
 * 第三方许可材料入口（G-L3；交付清单见 `docs/dev/tectonic-licensing.md` §8.4）：
 * `licenses/THIRD-PARTY-NOTICES.md` 与 `licenses/sources/` 都随安装包分发。
 *
 * **路径由后端解析**（`open_licenses` 从安装资源目录找固定落点再交给系统打开），前端只传"看哪一个"：
 * 安装形态决定路径，硬编码会在开发/安装两种形态下都错。失败必须显示 —— 缺资源 = 安装包不完整，
 * 后端给"重装 / 手动路径"的可行动错误，不静默。
 */
const licenseError = ref("");
const licenseOpening = ref<"notices" | "sources" | null>(null);

async function openLicenses(kind: "notices" | "sources") {
  licenseError.value = "";
  licenseOpening.value = kind;
  try {
    await ipc.openLicenses(kind);
  } catch (e) {
    const msg = (e as { message?: string })?.message ?? String(e);
    licenseError.value = `打开许可材料失败：${msg}`;
  } finally {
    licenseOpening.value = null;
  }
}
</script>
