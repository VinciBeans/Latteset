# 贡献指南

欢迎参与 Latteset！本仓库有一条最重要的硬性约定：**`master` 主线不接受直接推送，一切代码都必须通过 Pull Request 进入 `master`。**

## 代码提交与合并流程（GitHub PR）

仓库通过 `pr-workflow` ruleset 保护 `master`：禁止删除分支、禁止非快进（force）推送、合入必须走 PR。因此**每一次功能点修改（含文档、修复、重构）都不得直接在 `master` 上提交后推送**，必须遵循以下步骤。

### 1. 同步主线

基于最新的 `master` 开发，避免在过期基线上产生冲突：

```bash
git checkout master
git pull origin master
```

### 2. 切换非主线分支

分支名用 `类型/简述`，类型与提交信息前缀保持一致（`feat/`、`fix/`、`docs/`、`refactor/`、`chore/` 等）：

```bash
git checkout -b feat/my-feature
```

### 3. 提交并推送分支

提交信息沿用本仓库惯例：`type(scope): 中文描述`（如 `feat(ui): 新增项目设置面板`）：

```bash
git add -A
git commit -m "feat(scope): 中文描述本次变更"
git push -u origin feat/my-feature
```

### 4. 向 `master` 发起 PR

通过 GitHub 网页，或 `gh` CLI：

```bash
gh pr create --base master --head feat/my-feature \
  --title "feat(scope): 中文描述" \
  --body "改了什么、为什么改、如何验证"
```

PR 描述建议写清三件事：**改了什么、为什么改、如何验证**（构建/测试/文档同步）。CI 会自动触发，并按改动范围分层跳过非相关 job（详见下节「CI 分层运行」）。

### 5. 合并与清理

评审与 CI 通过后合并 PR（GitHub 网页，或 `gh pr merge <编号> --delete-branch`），随后同步本地并删除已合并分支：

```bash
git checkout master
git pull origin master
git branch -d feat/my-feature
```

## CI 分层运行

CI 不再逢 push 必跑全量：`changes` job 按 PR 改动文件决定跑哪些 job（定义见 `.github/workflows/ci.yml`）：

| 改动范围 | Linux check（类型检查+测试） | Windows（内嵌引擎测试 + NSIS 冒烟，两作业并行） |
|---|---|---|
| 纯文档（`*.md`、`docs/**`、`LICENSE*`、`COPYING*`） | 跳过 | 跳过 |
| 纯前端（`src/**`、`package*.json`、`index.html`、`vite.config.*`、`tsconfig*.json`、`public/**`） | 运行 | 跳过 |
| 引擎/依赖/构建链（`src-tauri/**`、`Cargo.*`、`scripts/**`、`ci/**`、`test_file/**` 等）或未识别文件 | 运行 | 运行 |

补充说明：

- **fail-safe 优先**：空 diff、改动 `.github/workflows/**` 自身、或出现任何未知文件类型 ⇒ 一律全量；非 PR 事件（tag 推送、手动触发）同样全量。
- **代码规模核查**：轻量 `code-limits` job 运行 `scripts/check-code-limits.mjs`（具名函数 ≤100 行、模块 ≤300 行，违规退出码 1），与 Linux check 同档运行（纯文档 PR 跳过），结果并入 `ci-gate`。
- **合并后不再重复全量**：`push: master` 触发已移除——PR CI 验证的就是同一代码树。上游依赖/环境漂移（如 2026-12 那次 GitLab 归档格式变更）由**每周定时巡检**（周一 02:00 北京时间 = 周日 18:00 UTC；全量）与手动 `workflow_dispatch` 兜底。
- **并发取消**：同一 PR 推送新提交时，进行中的旧 CI run 会被自动取消，不排队白跑。
- **rust-cache 只从 master 播种**：PR 上只恢复、不保存（rust-cache 的 `save-if` 仅 master）。PR 作用域缓存按 PR 隔离且每套约 1.1 GB，会挤掉仓库 10 GB 缓存配额里的 master 种子，导致后续所有 PR 冷编译（2026-12 实测 7 个已合并 PR 缓存约 9.5 GB，master 的 rust-cache 被 LRU 淘汰）。改动 `prefix-key` 或 `Cargo.lock` 后，需在 master 手动执行 `gh workflow run ci.yml --ref master`（或等下一次周巡检）重新播种。
- 现行 ruleset 未配置 required status checks，因此被跳过的 job 不会阻塞合并；将来若把 CI 设为必过项，需补一个 `always()` 汇总 job 作为必过检查名（skipped 的必过检查会阻塞合并）。

## 硬性约束

- **禁止把 `master` 当作日常开发分支**：直接推送主线会被 ruleset 拒绝，force push 与删除分支同样被禁止。
- **一个 PR 只承载一个功能点/主题**，保持变更可评审、可回滚。
- **文档与文案改动同样走本流程**，不得以"小改动"为由直推主线。
- 本地代理手册 `AGENTS.md` 被 `.gitignore` 忽略、不随仓库分发；**权威约定以本文件为准**，新机器克隆仓库后请阅读本文件。
