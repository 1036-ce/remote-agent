# Remote Agent

基于 Rust + Tauri 的本地远程机器管理平台。通过统一的 Rust Core 管理 SSH 连接和
远程任务，同时向 GUI 和外部 AI Agent 提供远程机器操作能力。

## 当前阶段

### v0.2 更新

- 任务页支持选择 Claude Code 或 Codex，Agent 页支持复制两种 CLI 的 MCP 配置。
- 新增“本机工作区 + SSH”模式，支持选择工作目录并授权本机原生工具。
- Codex 可显式选择“本机完全访问 + SSH（无沙箱）”，默认仍为“仅 SSH”。
- 任务详情显示执行模式与工作目录；Linux 停止任务会清理 CLI 进程组。
- `run.sh` 默认构建最新前后端再启动，避免使用旧二进制。

Codex 无沙箱本机命令、文件读写及远程 MCP 允许/拒绝审批已通过真实 GUI 验收；
沙箱模式在 Ubuntu 24.04 上可能需要 bubblewrap 的 AppArmor 配置，见开发指南。

M0–M5 均已完成：

- SSH 连接与认证、Host Key 严格校验、命令执行、SFTP、PTY、连接复用与重连
- 任务生命周期、实时输出订阅、取消、独立 TimedOut 状态、并发限制、输出大小限制
- 并发数、默认超时、输出上限通过 `TaskManagerConfig` 参数化
- 底层任务历史 SQLite 持久化，支持进程重启后通过 MCP `get_task` 查询
- 10 个统一远程工具：主机查询、连接、命令执行、文件读写/列表/传输、任务查询与取消
- 独立 `remote-mcp` stdio Server；Tauri 内置本机 HTTP MCP（127.0.0.1 + Bearer Token）
- `Read Only` / `Confirm` / `Trusted` 权限模式；Trusted 受主机、工具和路径范围约束
- Host Manager：增删改、原生私钥/known_hosts 选择、连接/断开/测试
- Agent 任务：向本地 Claude Code 提交 prompt，Claude 自行选择 `remote_agent`
  MCP 工具；任务页右侧实时显示 Claude 文本输出，而不是底层工具结果
- 审批页：待处理队列、允许/拒绝、进程内审批历史；Claude 等待审批后可继续执行
- Agent Workspace：MCP 接入信息、Claude Code 配置复制、工具调用时间线
- xterm.js 多 Tab 交互式 SSH Terminal
- 固定端口 `18765` + 0600 Token 文件持久化，UI 支持轮换与重启
- 异常退出遗留任务在下次启动时恢复为 Failed
- Linux `.deb` 与 `.AppImage` 发布包
- 本地隔离 OpenSSH、MCP stdio/HTTP、真实 VPS、Claude Code CLI、桌面审批与终端验收均已通过

当前版本为 Linux x86_64 MVP。GUI SFTP 文件浏览器、CSP 严格化、Host Key 变更提示
和持久化审计不在当前发布范围内。

## 目录

```text
apps/desktop/      Tauri 2 + React + TypeScript 桌面应用
crates/            核心 Rust Crate
bins/remote-mcp/   独立 MCP Server 入口
docs/              架构、开发与安全文档
hosts.json 示例     hosts.example.json
```

## 快速开始

```bash
# 核心 Crate 检查（不需要 WebKit 系统依赖）
cargo check --workspace --exclude remote-agent-desktop
cargo test --workspace --exclude remote-agent-desktop

# SSH Core 测试（自动启动隔离 OpenSSH）
cargo test -p ssh-core

# MCP 传输测试
cargo test -p mcp-adapter -p remote-mcp

# 启动 stdio MCP Server
cargo run -p remote-mcp -- --hosts ~/.config/remote-agent/hosts.json

# 桌面应用（需要先安装 Tauri Linux 系统依赖）
./run.sh           # 构建最新前后端并启动（Cargo 增量编译）
./run.sh --build   # 显式构建并启动，与默认行为相同
./run.sh --dev     # Tauri 开发模式（热更新）
```

桌面端默认在本机 `127.0.0.1:18765` 启动 HTTP MCP，Token 保存在应用数据目录的
0600 文件中；Agent 页可复制 Claude Code 配置、轮换 Token 或重启 MCP。Host
Manager 使用原生文件对话框选择私钥与 known_hosts；Linux 需要 xdg-desktop-portal。

主机配置从 `~/.config/remote-agent/hosts.json` 或 `REMOTE_AGENT_HOSTS_FILE`
读取，格式见 [hosts.example.json](hosts.example.json)。该文件只保存私钥路径和
`known_hosts` 路径，不保存私钥内容；密码通过环境变量引用。

系统依赖、MCP 配置、权限模式与故障排查见
[docs/development.md](docs/development.md)。

## 发布任务

新建任务默认采用“仅 SSH”模式。选择“本机工作区 + SSH”并选择目录后，点击
“授权本机工具并启动”即可让 Claude Code / Codex 读取本机、编辑文件和执行命令。
任务详情显示模式和工作目录。本机工具在启动时一次性授权，不进入应用审批页或
MCP 时间线；远程 MCP 操作继续遵循原有审批模式。Codex 使用工作区写入沙箱；
Claude Bash 的权限不限于所选目录，工作目录不构成 OS 级隔离。

Codex 另提供“本机完全访问 + SSH（无沙箱）”：选择目录并点击“授权完全访问并启动”
后，以当前用户权限直接执行本机命令，不逐次审批，可访问工作目录之外的文件和网络。
它使用 `danger-full-access`，适用于明确授权的无沙箱任务；默认仍为“仅 SSH”，
不会因沙箱失败而自动切换。远程 MCP 审批不受此选项影响。

GUI 任务是一个交给 Claude 的 prompt，而不是直接执行远程命令：

1. 启动应用，在 **主机** 页面添加并测试 Host；
2. 打开 **任务** 页面，点击 **新建任务**；
3. 输入 prompt，例如
   `使用 remote_agent 在 vps-live 上执行 uname -a，并用一句话总结系统信息。`；
4. Claude Code 会自行调用 `list_hosts`、`ssh_exec` 等 MCP 工具；右侧显示
   Claude 的文本输出，而不是原始 API 返回值；
5. 默认 Confirm 模式下，修改操作会出现在 **审批** 页面；允许后 Claude 会继续
   执行。运行中的任务可以点击 **停止任务**。

任务页可选择 **Claude Code** 或 **Codex**（默认 Claude Code），任务列表与详情会显示所用 Agent。
Codex 需要本机安装并完成 `codex login`，也可使用已配置的 API 服务商。
应用从 `PATH`、`~/.local/bin` 等位置查找 `codex`，可通过
`REMOTE_AGENT_CODEX_BIN` 指定路径。Codex 复用 `$CODEX_HOME/config.toml`
（默认 `~/.codex/config.toml`）中的模型、推理和服务商设置，不加载用户 MCP、插件或 hooks。
首个验收版本为 Codex CLI 0.172.0；缺少所需 CLI 参数的旧版本需要升级。
Agent 页可选择复制 Codex TOML 配置，合并到 `~/.codex/config.toml`；轮换 Token 后需重新复制。

Claude Code 运行需要本机已安装并登录 Claude Code CLI。应用会从 `PATH`、`~/.local/bin`
等位置查找 `claude`，也可通过 `REMOTE_AGENT_CLAUDE_BIN` 指定路径。GUI 启动的
Claude 只允许 `remote_agent` MCP 工具并关闭内置工具，但仍继承用户级 Claude 设置；
这不是 OS 级隔离。任务运行记录当前保存在本次桌面会话内。

外部 Agent：

- 从 **Agent** 页面复制 Claude Code HTTP MCP 配置；
- 让 Agent 调用 `list_hosts` + `ssh_exec`；
- 默认 Confirm 模式下在 **审批** 页面允许操作；调用过程出现在 **Agent** 页面的
  工具时间线中。

## Linux 发布包

```bash
./release_linux.sh
```

脚本会执行 `npm run tauri build`，然后在 bundle 目录生成 `SHA256SUMS`。

产物：

- `target/release/bundle/deb/Remote Agent_0.2.0_amd64.deb`
- `target/release/bundle/appimage/Remote Agent_0.2.0_amd64.AppImage`

安装 `.deb`：

```bash
sudo apt install "./target/release/bundle/deb/Remote Agent_0.2.0_amd64.deb"
```

运行 AppImage：

```bash
chmod +x "./target/release/bundle/appimage/Remote Agent_0.2.0_amd64.AppImage"
"./target/release/bundle/appimage/Remote Agent_0.2.0_amd64.AppImage"
```

发布产物与校验文件位于被 Git 忽略的 `target/` 下，不提交到仓库。

### 自动发布 GitHub Release

推送 `v*` Tag 会触发 CI 构建 Linux 产物，并由 `release` job 自动创建或更新
GitHub Release：

```bash
git tag -a v0.2 -m "Remote Agent v0.2"
git push origin v0.2
```

CI 会上传 `.deb`、`.AppImage` 和与 Release 文件名一致的 `SHA256SUMS`。GitHub
会将文件名中的空格规范化为点号，例如 `Remote.Agent_0.2.0_amd64.deb`。

## 文档

- [架构设计](docs/architecture.md)
- [开发指南](docs/development.md)
- [安全设计](docs/security.md)
- [项目执行计划](spec.md)

## 许可证

本项目使用 MIT License，详见 [LICENSE](LICENSE)。
