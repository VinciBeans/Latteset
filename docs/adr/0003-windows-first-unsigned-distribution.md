# Windows 首发 + 不签名分发策略

平台优先级 Windows → Linux → macOS；通过 GitHub Releases + NSIS 安装包分发，**不购买代码签名证书**（SmartScreen"未知发布者"警告由用户自行承担风险）；仓库 MVP 前私有、之后开源；内置自动更新但不强制。

- **状态**：已接受
- **备选方案**：购买签名证书（费用与发版流程成本，v1 用户规模不值得）；Linux 首发（不符合实际使用需求）
- **影响**：未签名安装包存在信任门槛；后续可补签名与强制更新，不受本决策阻碍
- **实现状态（2026-12 核对）**：内置自动更新尚未落地——仓库无 updater 插件/配置（`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`、`package.json` 均无）
