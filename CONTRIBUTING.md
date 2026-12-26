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

PR 描述建议写清三件事：**改了什么、为什么改、如何验证**（构建/测试/文档同步）。CI 会在 PR 上自动运行。

### 5. 合并与清理

评审与 CI 通过后合并 PR（GitHub 网页，或 `gh pr merge <编号> --delete-branch`），随后同步本地并删除已合并分支：

```bash
git checkout master
git pull origin master
git branch -d feat/my-feature
```

## 硬性约束

- **禁止把 `master` 当作日常开发分支**：直接推送主线会被 ruleset 拒绝，force push 与删除分支同样被禁止。
- **一个 PR 只承载一个功能点/主题**，保持变更可评审、可回滚。
- **文档与文案改动同样走本流程**，不得以"小改动"为由直推主线。
- 本地代理手册 `AGENTS.md` 被 `.gitignore` 忽略、不随仓库分发；**权威约定以本文件为准**，新机器克隆仓库后请阅读本文件。