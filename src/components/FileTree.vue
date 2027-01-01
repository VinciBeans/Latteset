<!-- 文件树（modules.md §9.4）：从扁平 list_dir 结果构建嵌套。展开状态只在组件内。 -->
<script setup lang="ts">
import { ref } from "vue";
import { useProjectStore } from "../stores/project";
import { relativize } from "../services/paths";
import { useFileTreeCreate } from "../composables/useFileTreeCreate";
import { useFileTreeOps } from "../composables/useFileTreeOps";
import { useFileTreeSearch } from "../composables/useFileTreeSearch";
import FileTreeItem from "./FileTreeItem.vue";
import NewFileWizard from "./NewFileWizard.vue";
import ConfirmDialog from "./ConfirmDialog.vue";

const project = useProjectStore();

/** 右键菜单（位置 + 落点 + 目标节点）；菜单项由本组件渲染 —— 只有它知道项目根与创建流程。 */
const menu = ref<{
  x: number;
  y: number;
  dirPath: string;
  label: string;
  /** 被右键的节点本身（改名用；"落点目录"是另一回事）。 */
  nodePath: string;
} | null>(null);


const {
  createKind, createError, createInput, expandPath, newName,
  wizard, wizardBusy, wizardError, createPlaceholder,
  startCreate, cancelCreate, submitCreate, onWizardConfirm, onWizardFolder,
} = useFileTreeCreate(menu);

const {
  pendingDelete, deleteBusy, deleteError, renamingPath, deleteLines,
  askDelete, confirmDelete, startRename, submitRename,
} = useFileTreeOps(menu, createError, relativeToRoot);

const { query, searching, tree, hitCount, clearSearch } = useFileTreeSearch(relativeToRoot);

/** 右键：目录 ⇒ 建在它里面；文件 ⇒ 建在它所在的目录里。 */
function openMenu(payload: { x: number; y: number; path: string; isDir: boolean; name: string }) {
  if (!project.project) return;
  createError.value = "";
  const dirPath = payload.isDir ? payload.path : payload.path.slice(0, Math.max(0, payload.path.lastIndexOf("/")));
  menu.value = {
    // 贴着视口右下边时往回收一点，菜单不出屏
    x: Math.min(payload.x, window.innerWidth - 190),
    y: Math.min(payload.y, window.innerHeight - 140),
    dirPath,
    label: payload.isDir ? payload.name : `${payload.name} 所在目录`,
    nodePath: payload.path,
  };
}


/** 项目内绝对路径 → 相对路径（`update_settings` 只接受相对形态）。
 *
 *  用 `services/paths` 的**唯一实现**：不在根内时返回**空串**（而不是原样返回绝对路径 —— 那会把
 *  绝对路径当相对路径发给后端，用户只看到一句莫名其妙的"root_file 指向的文件不存在"）。 */
function relativeToRoot(abs: string): string {
  return relativize(abs, project.project?.root ?? "");
}
</script>

<template>
  <div class="file-tree">
    <div class="tree-panel">
      <div class="panel-title">
        <span class="panel-icon">🗂</span>
        <span>资源管理器</span>
        <!-- **一个**新建入口贴这一列右缘（roadmap ㊺）：建文件还是建文件夹在下面那行的
             小切换里选（默认文件）—— 两个"＋"并排既占地方又让人先做一次无谓的选择。
             右键菜单那条路仍然直接给两项（菜单里罗列本来就自然，而且能指定落在哪个目录）。 -->
        <button
          class="new-file"
          title="新建文件或文件夹（右键可建到目录）"
          data-testid="new-file-button"
          @click="startCreate('file')"
        >＋</button>
      </div>
      <div v-if="createKind" class="new-row">
        <input
          ref="createInput"
          v-model="newName"
          class="new-input"
          :placeholder="createPlaceholder"
          data-testid="new-file-input"
          spellcheck="false"
          @keydown.enter.prevent="submitCreate"
          @keydown.esc.prevent="cancelCreate"
          @blur="cancelCreate"
        />
        <!-- 类型切换（同一个入口里的"建什么"）：挨着输入框，占位文案跟着变 -->
        <div class="new-kind" role="group" aria-label="要建的类型">
          <button
            class="kind-btn"
            :class="{ on: createKind === 'file' }"
            title="新建文件"
            data-testid="new-kind-file"
            @mousedown.prevent
            @click="createKind = 'file'"
          >📄</button>
          <button
            class="kind-btn"
            :class="{ on: createKind === 'dir' }"
            title="新建文件夹"
            data-testid="new-kind-dir"
            @mousedown.prevent
            @click="createKind = 'dir'"
          >📁</button>
        </div>
      </div>
      <div v-if="createError" class="new-error" data-testid="new-file-error">{{ createError }}</div>

      <!-- 搜索栏（roadmap ㊾）：树上方一个输入框，模糊匹配文件名/路径 -->
      <div class="search-row">
        <span class="search-icon">🔍</span>
        <input
          v-model="query"
          class="search-input"
          type="text"
          spellcheck="false"
          placeholder="输入文件名片段"
          data-testid="tree-search"
          @keydown.esc.prevent="clearSearch"
        />
        <button v-if="searching" class="search-clear" title="清空搜索" data-testid="tree-search-clear" @click="clearSearch">×</button>
      </div>
      <div v-if="searching" class="search-count" data-testid="tree-search-count">
        {{ hitCount }} 个文件匹配
      </div>

      <div class="tree-scroll">
        <div v-if="!project.project" class="empty">
          <span class="empty-card">
            <span class="empty-icon">📂</span>
            <span class="empty-title">还没打开项目</span>
            <span class="empty-hint">点顶部「打开项目」开始</span>
          </span>
        </div>
        <div v-else-if="searching && hitCount === 0" class="empty">
          <span class="empty-card">
            <span class="empty-icon">🔍</span>
            <span class="empty-title">没有匹配的文件</span>
            <span class="empty-hint">换个关键词试试</span>
          </span>
        </div>
        <FileTreeItem
          v-for="n in tree"
          :key="n.entry.path"
          :node="n"
          :expand-path="expandPath"
          :renaming-path="renamingPath"
          :force-expand="searching"
          @menu="openMenu"
          @remove="askDelete"
          @rename="submitRename"
          @rename-cancel="renamingPath = ''"
        />
      </div>
    </div>

    <!-- 节点右键菜单（roadmap ㊺/㊽）：目录 ⇒ 建在它里面；文件 ⇒ 建在它所在的目录里；改名对两者都可用 -->
    <div
      v-if="menu"
      class="ctx-backdrop"
      data-testid="tree-context-menu"
      @click="menu = null"
      @contextmenu.prevent="menu = null"
    >
      <div class="ctx-menu" :style="{ left: `${menu.x}px`, top: `${menu.y}px` }" @click.stop>
        <div class="ctx-title" :title="menu.dirPath">建在：{{ menu.label }}</div>
        <button class="ctx-item" data-testid="ctx-new-file" @click="startCreate('file', menu.dirPath)">
          📄 新建文件
        </button>
        <button class="ctx-item" data-testid="ctx-new-dir" @click="startCreate('dir', menu.dirPath)">
          📁 新建文件夹
        </button>
        <button class="ctx-item" data-testid="ctx-rename" @click="startRename(menu.nodePath)">
          ✏️ 重命名
        </button>
      </div>
    </div>

    <!-- 删除二次确认（roadmap ㊼）：把"删什么、里面有多少东西"讲清楚再动手 -->
    <ConfirmDialog
      v-if="pendingDelete"
      title="删除确认"
      :lines="deleteLines"
      confirm-label="删除"
      :busy="deleteBusy"
      :error="deleteError"
      @confirm="confirmDelete"
      @cancel="pendingDelete = null"
    />

    <!-- 新建向导（roadmap ㊺ §6.13.1-A）：只在"空项目里的第一个 .tex + 开关为开"时出现 -->
    <NewFileWizard
      v-if="wizard"
      :file-name="wizard.name"
      :initial-title="wizard.title"
      :busy="wizardBusy"
      :error="wizardError"
      @confirm="onWizardConfirm"
      @cancel="wizard = null"
      @folder="onWizardFolder"
    />
  </div>
</template>

<style scoped src="../FileTree.css"></style>
