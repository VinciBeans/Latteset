// useFileTreeSearch（FileTree 搜索，roadmap ㊾；模块拆分：自 FileTree.vue 逐字外移）：
// 树上方一个输入框，模糊匹配后只留命中项与它们的祖先；hitCount 供"N 个文件匹配"计数行。
// relativeToRoot 由组件注入（与删/改名收口共用）。

import { computed, ref } from "vue";
import { useProjectStore } from "../stores/project";
import { fuzzyMatch } from "../services/fuzzy";
import { toSlashes } from "../services/paths";
import type { DirEntryInfo } from "../bindings";

interface Node {
  entry: DirEntryInfo;
  children: Node[];
}

export function useFileTreeSearch(relativeToRoot: (abs: string) => string) {
  const project = useProjectStore();

  const query = ref("");
  const searching = computed(() => query.value.trim().length > 0);

  function buildTree(): Node[] {
    const norm = toSlashes;
    const map = new Map<string, Node>();
    const roots: Node[] = [];
    for (const e of project.tree) {
      const path = norm(e.path);
      map.set(path, { entry: { ...e, path }, children: [] });
    }
    for (const e of project.tree) {
      const path = norm(e.path);
      const node = map.get(path)!;
      // 分隔符无关：Windows 反斜杠 / WSL 正斜杠都能切
      const pos = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
      const parentPath = pos < 0 ? "" : path.slice(0, pos);
      const parent = map.get(parentPath);
      if (parent && parent.entry.is_dir) parent.children.push(node);
      else roots.push(node);
    }
    const sort = (ns: Node[]) => {
      ns.sort((a, b) =>
        a.entry.is_dir === b.entry.is_dir
          ? a.entry.name.localeCompare(b.entry.name)
          : a.entry.is_dir
            ? -1
            : 1
      );
      for (const n of ns) sort(n.children);
    };
    sort(roots);
    return roots;
  }

  /**
   * 搜索过滤（roadmap ㊾）：只留**命中项**与它们的**祖先目录**（祖先靠 structure 保住上下文——
   * 只给一串扁平结果，用户不知道文件在哪）。
   *
   * 目录本身命中时，把它的整棵子树留下：搜 `chapters` 想看的是"这个目录里有什么"，
   * 而不是一个空壳目录。
   */
  function filterTree(nodes: Node[], q: string): Node[] {
    const out: Node[] = [];
    for (const n of nodes) {
      const hit = fuzzyMatch(relativeToRoot(n.entry.path), q);
      const kids = filterTree(n.children, q);
      if (hit) {
        out.push(n); // 命中 ⇒ 整棵子树留着（不动 children）
      } else if (kids.length > 0) {
        out.push({ entry: n.entry, children: kids }); // 只是"路过" ⇒ 只留下有命中的分支
      }
    }
    return out;
  }

  const tree = computed(() => {
    const base = buildTree();
    const q = query.value.trim();
    return q ? filterTree(base, q) : base;
  });

  /** 搜索结果计数（搜索栏下方独立一行显示"N 个文件匹配"，空结果要能一眼看出来）。 */
  const hitCount = computed(() => {
    if (!searching.value) return project.tree.length;
    let n = 0;
    const walk = (ns: Node[]) => {
      for (const x of ns) {
        if (!x.entry.is_dir) n++;
        walk(x.children);
      }
    };
    walk(tree.value);
    return n;
  });

  function clearSearch() {
    query.value = "";
  }

  return { query, searching, tree, hitCount, clearSearch };
}