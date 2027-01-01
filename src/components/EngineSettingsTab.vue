<template>
        <!-- 引擎：只剩 Tectonic（ADR-0015）——没有"选谁"，驱动形态也固定为内嵌；
             这一页只放 Tectonic 的资源（bundle、cache）。 -->
        <section class="sec" id="tabpanel-engine" role="tabpanel">
          <h3 class="sec-title">编译引擎（Tectonic）</h3>
          <p class="field-hint">
            引擎固定为 <b>内嵌 Tectonic</b>：自带宏包集，不依赖本机 TeX Live / latexmk；不提供其它引擎。
          </p>

          <div class="field">
            <span class="field-label" id="set-bundle-source-label">宏包集（bundle）来源</span>
            <div
              class="mode-seg"
              id="set-bundle-source"
              role="radiogroup"
              aria-labelledby="set-bundle-source-label"
            >
              <button
                class="seg-btn"
                :class="{ on: bundleMode === 'shipped' }"
                title="内置精简宏包集：随安装包分发，离线可用、覆盖常用文档；缺包时可切在线完整宏包集"
                role="radio"
                :aria-checked="bundleMode === 'shipped'"
                @click="setBundleMode('shipped')"
              >内置精简宏包集</button>
              <button
                class="seg-btn"
                :class="{ on: bundleMode === 'online' }"
                title="在线完整宏包集：需联网，覆盖全部常用 TeX 宏包；不会自动切换，需你显式选择"
                role="radio"
                :aria-checked="bundleMode === 'online'"
                @click="setBundleMode('online')"
              >在线完整宏包集</button>
              <button
                class="seg-btn"
                :class="{ on: bundleMode === 'local' }"
                title="本地目录宏包集：离线/内网部署或自备（需是 Latteset 可识别的宏包集目录）"
                role="radio"
                :aria-checked="bundleMode === 'local'"
                @click="setBundleMode('local')"
              >本地目录宏包集</button>
            </div>
            <div class="root-row" v-if="bundleMode === 'local'" style="margin-top: 6px">
              <input
                id="set-bundle-path"
                class="input"
                type="text"
                spellcheck="false"
                aria-label="本地目录宏包集路径"
                placeholder="E:/bundles/tex  或  bundles/tex"
                v-model="bundleInput"
                @keydown.enter="applyBundle"
              />
              <button class="btn small" @click="applyBundle">应用</button>
            </div>
            <p class="field-hint" id="set-bundle-current">{{ currentBundleLabel }}</p>
            <p class="field-hint" v-if="bundleMode === 'shipped'">
              内置精简宏包集不是完整 TeX Live：文档用到集合外的宏包时会报缺文件，届时可切「在线完整宏包集」或把宏包补进本地目录宏包集。
            </p>
            <p class="field-hint" v-else-if="bundleMode === 'online'">
              在线完整宏包集首次编译需联网（之后离线复用缓存）；换来源不会自动回退，失败会显式报错。
            </p>
          </div>

          <div class="field">
            <label class="field-label" for="set-cache">缓存目录（引擎与宏包集缓存）</label>
            <div class="root-row">
              <input
                id="set-cache"
                class="input"
                type="text"
                spellcheck="false"
                placeholder="留空 = 程序缓存目录"
                v-model="cacheInput"
                @keydown.enter="applyCacheDir"
              />
              <button class="btn small" @click="applyCacheDir">应用</button>
              <button
                class="btn small ghost"
                :disabled="!tectonic.cache_dir"
                title="回到程序缓存目录"
                @click="cacheInput = ''; applyCacheDir()"
              >用默认目录</button>
            </div>
            <p class="field-hint">
              可留空（用程序缓存目录）；填写时必须是绝对路径。缓存文件<b>不会</b>落进你的项目目录。
            </p>
          </div>

          <!-- 两项资源都是"改完下一趟编译就生效"（装配点每趟读设置）；保存失败要说得出来 -->
          <p class="field-hint err" v-if="resourceError">{{ resourceError }}</p>
        </section>
</template>

<script setup lang="ts">
// Tectonic 引擎设置页（宏包集 / 缓存目录）——模块拆分：自 SettingsPanel.vue 逐字外移。
// 父组件以 v-if="activeTab === 'engine'" 控制挂载；store 为同一 pinia 实例，
// 设置读写行为与原面板内联时一致。
import { computed, onMounted, ref } from "vue";
import { useSettingsStore } from "../stores/settings";
import { bundleSourceKind, bundleSourceLabel, ONLINE_BUNDLE_URL } from "../services/bundleSource";
import type { BundleSourceKind } from "../services/bundleSource";

const store = useSettingsStore();
const settings = computed(() => store.settings);
const tectonic = computed(
  () => settings.value?.tectonic ?? { bundle: null, cache_dir: null },
);

// ---------------------------------------------------------------- Tectonic 资源（⑫ 里程碑）

/**
 * 存储形态 → 展示形态。磁盘上 bundle 存的是上游认的 `file:///…`（见 core
 * `TectonicSettings::normalize_bundle`），但用户眼里它就是一条目录路径 ⇒ 界面上不摆 URL 前缀。
 */
function bundleDisplay(stored: string | null | undefined): string {
  const s = (stored ?? "").trim();
  if (!s.startsWith("file://")) return s;
  const rest = s.slice("file://".length); // `/E:/x`（Windows）或 `/home/u`（POSIX）
  return /^\/[A-Za-z]:/.test(rest) ? rest.slice(1) : rest;
}

const bundleInput = ref("");
/**
 * 宏包集来源（ADR-0016 候选 A）：`shipped` 内置精简集（随安装包，默认、离线可用）/
 * `online` 在线完整集（用户显式选择，需联网）/ `local` 本地目录（自备，需 SHA256SUM）。
 * 存储口径见 `services/bundleSource.ts`：空值 = 内置；http(s) = 在线；其余 = 本地。
 */
const bundleMode = ref<BundleSourceKind>("shipped");
const cacheInput = ref("");
const resourceError = ref("");

/** 当前生效来源的用户可读文案（模板展示；测试按它断言）。 */
const currentBundleLabel = computed(() => {
  const stored = tectonic.value.bundle;
  const kind = bundleSourceKind(stored);
  return kind === "local"
    ? `当前：${bundleDisplay(stored)}（本地目录）`
    : `当前：${bundleSourceLabel(kind)}`;
});

onMounted(() => {
  const t = tectonic.value;
  if (t) {
    bundleMode.value = bundleSourceKind(t.bundle);
    bundleInput.value = t.bundle ? bundleDisplay(t.bundle) : "";
    cacheInput.value = t.cache_dir ?? "";
  }
});

/**
 * 切来源：内置 / 在线直接落盘（清空 = 内置；写在线 URL = **显式**在线，不做静默回退）；
 * 本地目录要等用户填路径后点「应用」。
 *
 * 这里**不管路径形态**：`E:\…` 与 `file:///E:/…` 都照原样发出去，由 core 统一归一化成存储形态
 * （`TectonicSettings::normalize_bundle`，LB-1）。应用后回填**展示形态**，保证输入框与磁盘一致
 * ——否则用户粘一条 `E:\…`，输入框留着反斜杠、磁盘上却是 URL，看起来像"没生效"。
 */
async function setBundleMode(mode: BundleSourceKind) {
  resourceError.value = "";
  if (mode === "local") {
    bundleMode.value = "local";
    return;
  }
  const next = mode === "online" ? ONLINE_BUNDLE_URL : "";
  if ((tectonic.value.bundle ?? "") === next) {
    bundleMode.value = mode;
    return;
  }
  try {
    await store.update({ bundle: next });
    bundleMode.value = mode;
    bundleInput.value = tectonic.value.bundle ? bundleDisplay(tectonic.value.bundle) : "";
  } catch (e) {
    resourceError.value = String((e as { message?: string })?.message ?? e);
    bundleMode.value = bundleSourceKind(tectonic.value.bundle);
  }
}

/** 应用本地目录 bundle（只对 `local` 生效；空值/网络地址给可行动提示）。 */
async function applyBundle() {
  resourceError.value = "";
  const raw = bundleInput.value.trim();
  if (raw === "") {
    resourceError.value = "本地目录不能为空；想用内置精简宏包集请点「内置精简宏包集」";
    return;
  }
  if (/^https?:\/\//i.test(raw)) {
    resourceError.value = "网络地址请用「在线完整宏包集」选项，不要填在本地目录里";
    return;
  }
  if (raw === bundleDisplay(tectonic.value.bundle)) return;
  try {
    await store.update({ bundle: raw });
    bundleInput.value = bundleDisplay(tectonic.value.bundle);
    bundleMode.value = bundleSourceKind(tectonic.value.bundle);
  } catch (e) {
    resourceError.value = String((e as { message?: string })?.message ?? e);
  }
}

/** 缓存目录：留空 = 宿主的应用缓存目录（必须绝对路径，相对路径会被后端拒绝）。 */
async function applyCacheDir() {
  resourceError.value = "";
  const raw = cacheInput.value.trim();
  const cur = tectonic.value.cache_dir ?? "";
  if (raw === cur) return;
  try {
    await store.update({ cache_dir: raw });
  } catch (e) {
    resourceError.value = String((e as { message?: string })?.message ?? e);
  }
}
</script>
