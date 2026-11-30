# 开发指南

## 1. 环境要求

| 工具 | 版本 |
| --- | --- |
| Rust | stable，MSRV 1.92（edition 2024；由 Tauri 2.13 依赖链决定） |
| Node.js | >= 22 |
| npm | 随 Node.js 提供 |
| Tauri | 2.x（通过 npm devDependency 安装） |

### Linux 系统依赖

Ubuntu / Debian 需要安装 Tauri 2 的 WebKit 依赖：

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential \
  curl \
  file \
  libayatana-appindicator3-dev \
  libjavascriptcoregtk-4.1-dev \
  librsvg2-dev \
  libssl-dev \
  libsoup-3.0-dev \
  libwebkit2gtk-4.1-dev \
  libxdo-dev \
  patchelf \
  wget
```

Host 编辑器的原生文件选择依赖 xdg-desktop-portal（桌面发行版通常已安装）：

```bash
sudo apt-get install -y xdg-desktop-portal xdg-desktop-portal-gnome
```

缺少 `libwebkit2gtk-4.1-dev` 或 `libsoup-3.0-dev` 时，`cargo check -p
remote-agent-desktop` 会在 `pkg-config` 阶段失败；核心 Crate 不受影响。

### SSH 集成测试依赖

`ssh-core` 的集成测试会在 `127.0.0.1` 随机端口启动隔离的 OpenSSH 实例：

```bash
sudo apt-get install -y openssh-client openssh-server
sudo mkdir -p /run/sshd
```

测试使用临时 host key、client key 和 authorized_keys，不会修改用户现有的
`~/.ssh` 配置。

### Codex CLI（桌面 Agent 任务与外部接入）

本机工具：在新建任务选择“本机工作区 + SSH”，选择或输入已有目录后授权启动。
CLI 的工作目录为该目录的 canonical 路径；远程模式仍使用应用数据目录。提交接口
接受可选 executionMode（remote_only/native_workspace）和 workingDirectory，
省略模式时保持 remote_only。任务响应及事件返回 executionMode、workingDirectory。
本机工具不经过 GUI 审批；Claude 按允许工具列表授权，Codex 使用 workspace-write
沙箱和 never 审批策略。工作区外的文件读取仍可能被允许，写入受 Codex 沙箱约束。
Linux 停止任务会杀死整个 CLI 进程组，以清理原生 shell 子进程。
若 Codex 本机执行返回 `bwrap: ... Operation not permitted`，表示当前 Linux 环境
无法创建所需沙箱。需在支持 Codex 沙箱的环境中运行；应用不会自动切换为无沙箱。
需要直接执行时，可显式选择 Codex“本机完全访问 + SSH”，提交接口模式值为
`native_full_access`，仍需 workingDirectory。该模式使用 `danger-full-access`，
保留 `approval_policy="never"`；仅支持 Codex，默认模式保持 remote_only。

新建任务时可选择 Claude Code 或 Codex，默认仍为 Claude Code。Codex 首个验收
版本为 0.172.0，需要先安装并运行 `codex login`，或配置自己的 API 服务商。
使用 `REMOTE_AGENT_CODEX_BIN=/absolute/path/to/codex` 可覆盖 PATH 查找。

默认“仅 SSH”模式通过 `codex exec --json --ephemeral --skip-git-repo-check` 运行，工作目录为
应用数据目录。保留现有 CODEX_HOME 以复用登录，只复制 config.toml 中顶层模型、
model_provider、model_providers、推理和上下文设置；不继承 profile、用户 MCP、插件、
hooks 或项目规则。模型与服务商设置应放在 config.toml 顶层。
启用只读沙箱，关闭 shell、图片、本机浏览器、插件和其他非必要功能；远程操作仍通过
remote_agent MCP 与现有审批流程执行，MCP 工具超时为 600 秒。
桌面将该 MCP 服务的 `default_tools_approval_mode` 设为 `approve`，让调用到达
Remote Core，由应用的 Confirm 审批处理；Codex 的 `auto` 模式仍可能拦截修改工具。

Agent 页选择 Codex (TOML)，复制配置并合并到 `~/.codex/config.toml`，已有
`mcp_servers.remote_agent` 时替换该节。配置含当前 Token，应按凭据保存；轮换 Token
后重新复制。外部 Codex 的本地工具不受 Remote Agent 管理。

### Claude Code CLI（桌面 Agent 任务）

任务页通过本地 Claude Code CLI 执行 prompt，需要先安装并登录：

```bash
claude --version
claude -p "hi"
```

应用会从 `PATH`、`~/.local/bin/claude`、`~/.claude/local/claude` 等位置查找；
找不到或使用自定义安装时，设置 `REMOTE_AGENT_CLAUDE_BIN=/absolute/path/to/claude`
后重启应用。桌面任务只允许 `remote_agent` MCP 工具，不启用 Claude 内置工具。

macOS 与 Windows 的原生依赖参见
[Tauri prerequisites](https://tauri.app/start/prerequisites/)。

## 2. 首次安装

```bash
# 安装前端依赖
cd apps/desktop
npm install
cd ../..

# 编译整个 Workspace（需要先安装上面的 Linux 系统依赖）
cargo check --workspace
```

## 3. 常用命令

```bash
# 格式化
cargo fmt --all

# 格式检查
cargo fmt-check

# Clippy（等同于 CI 中的检查）
cargo lint

# 单元测试
cargo test-all

# 只运行 SSH Core 测试（自动启动隔离 sshd）
cargo test -p ssh-core

# 存储、任务、权限与桌面后端测试
cargo test -p storage
cargo test -p task-manager
cargo test -p permission
cargo test -p remote-tools
cargo test -p remote-core
cargo test -p remote-agent-desktop

# MCP stdio / HTTP 传输测试
cargo test -p mcp-adapter
cargo test -p remote-mcp

# 只检查核心 Crate（不需要 WebKit 系统依赖）
cargo check --workspace --exclude remote-agent-desktop

# 构建（如缺失）并启动桌面应用
./run.sh

# 强制重新构建后启动
./run.sh --build

# Tauri 开发模式（热更新）
./run.sh --dev

# 构建 Linux deb + AppImage 并生成 SHA256SUMS
./release_linux.sh

# 查看 remote-mcp 参数
cargo run -p remote-mcp -- --help
```

### 真实 VPS 验收（可选）

`crates/ssh-core/tests/vps.rs`、`crates/task-manager/tests/vps_tasks.rs` 与
`bins/remote-mcp/tests/vps_mcp.rs` 提供真实服务器验收测试，默认被忽略。设置以下
环境变量后运行：

```bash
export REMOTE_AGENT_SSH_HOST=your-vps.example.com
export REMOTE_AGENT_SSH_USER=your-user
export REMOTE_AGENT_SSH_KEY="$HOME/.ssh/id_ed25519"
export REMOTE_AGENT_SSH_PORT=22
export REMOTE_AGENT_SSH_KNOWN_HOSTS="$HOME/.ssh/known_hosts"

cargo test -p ssh-core --test vps -- --ignored --nocapture
cargo test -p task-manager --test vps_tasks -- --ignored --nocapture
cargo test -p remote-mcp --test vps_mcp -- --ignored --nocapture
```

MCP VPS 测试覆盖两个 Host ID 并发、任务取消、输出限制、SFTP 上传/读取/列表/
下载/清理，以及本地文件缺失、远程文件缺失和越界路径错误。

如私钥有 passphrase，可额外设置 `REMOTE_AGENT_SSH_KEY_PASSPHRASE`。SSH 测试会执行
`uname -a`、`df -h`、stdout/stderr/退出码、SFTP 上传下载和 PTY 交互；Task
Manager 测试会验证并发任务、任务取消、超时、输出限制和连接断开处理。测试不会
打印或记录私钥与密码。

也可以把连接信息写入项目根目录的 `.env`：

```bash
cp .env.example .env
# 编辑 .env，填入 HOST / USER / KEY 等
./test_ssh_vps.sh
```

`test_ssh_vps.sh` 会自动加载 `.env`，依次运行 SSH、Task Manager 和 MCP 三套 VPS
验收。`.env` 已在 `.gitignore` 中忽略，脚本本身不包含任何主机、用户或凭据；
环境变量方式仍然可用。

### M3/M4：Hosts、MCP 与桌面端配置

复制通用模板并填入自己的主机：

```bash
mkdir -p ~/.config/remote-agent
cp hosts.example.json ~/.config/remote-agent/hosts.json
chmod 600 ~/.config/remote-agent/hosts.json
```

`hosts.json` 支持：

- `id`、`name`、`hostname`、`port`、`username`；
- `auth.type = "private_key"`，`path` 为私钥路径，可选 `passphrase_env` 引用
  环境变量；
- `auth.type = "password_env"`，`var` 为保存密码的环境变量名；
- `host_key.type = "known_hosts"`，`path` 为 known_hosts 路径；
- `connect_timeout_secs`、`keepalive_secs`、`keepalive_max`、
  `inactivity_timeout_secs`。

路径支持 `~` / `~/` 前缀。文件中不保存私钥内容；密码只通过环境变量传入。
`REMOTE_AGENT_HOSTS_FILE` 可覆盖默认路径。

启动 stdio MCP：

```bash
# Confirm 模式（stdio 无审批 UI，修改操作失败关闭）
cargo run -p remote-mcp -- --hosts ~/.config/remote-agent/hosts.json

# 非交互验收：显式 Trusted 范围
cargo run -p remote-mcp -- \
  --hosts ~/.config/remote-agent/hosts.json \
  --permission-mode trusted \
  --trusted-host vps-01 \
  --trusted-tool list_hosts \
  --trusted-tool ssh_exec \
  --trusted-tool ssh_read_file \
  --trusted-remote-root /srv/app \
  --task-db /tmp/remote-agent-tasks.db
```

启动独立 HTTP MCP（仅用于本机测试；Tauri 会自动启动同类服务）：

```bash
cargo run -p remote-mcp -- \
  --hosts ~/.config/remote-agent/hosts.json \
  --permission-mode trusted \
  --trusted-host vps-01 \
  --trusted-tool list_hosts \
  --trusted-tool ssh_exec \
  --transport http --port 0
```

程序会把 endpoint 和 bearer token 打印到 stderr。HTTP 只监听 `127.0.0.1`。

Tauri 桌面端默认使用 Confirm 模式，并在页面中显示审批队列：

```bash
REMOTE_AGENT_HOSTS_FILE="$HOME/.config/remote-agent/hosts.json" \
REMOTE_AGENT_PERMISSION_MODE=confirm \
./run.sh --build
```

Tauri 启动的 HTTP MCP 默认监听 `http://127.0.0.1:18765/mcp`。Token 优先读取
`REMOTE_AGENT_MCP_TOKEN`，否则从应用数据目录的 `mcp-token` 文件读取；不存在时
自动生成并以 0600 权限保存。桌面端 Agent 页可以轮换 Token 并在同一端口重启 MCP。

需要覆盖端口或使用固定测试 Token 时：

```bash
REMOTE_AGENT_MCP_PORT=18765 \
REMOTE_AGENT_MCP_TOKEN="$(openssl rand -hex 32)" \
./run.sh
```

使用环境变量 Token 时，UI 的“轮换 Token”按钮会被禁用；取消环境变量后可回到文件
Token。端口被占用时应用仍会启动，Agent 页显示错误并提供“重启 MCP”。

M4 桌面端页面：

- **主机**：添加/编辑/删除、私钥与 known_hosts 原生文件选择、连接/断开/测试。
- **任务**：输入给 Claude 的 prompt；Claude 通过 MCP 自行选择工具，右侧显示
  Claude 文本输出；运行中的任务可停止。运行记录当前仅保存在本次桌面会话内。
- **审批**：Confirm 队列、允许/拒绝、进程内最近 100 条历史。
- **Agent**：MCP endpoint/Token、复制 Claude Code 配置、Token 轮换、工具调用时间线。
- **终端**：xterm.js 多 Tab PTY、输入输出、resize、关闭会话。

Linux 上原生文件选择使用 xdg-desktop-portal。若“浏览…”按钮无响应，安装并启动：

```bash
sudo apt-get install -y xdg-desktop-portal xdg-desktop-portal-gnome
```

Tauri 使用 Trusted 模式时通过以下环境变量配置范围（逗号分隔）：

```bash
REMOTE_AGENT_PERMISSION_MODE=trusted \
REMOTE_AGENT_TRUSTED_HOSTS=vps-01 \
REMOTE_AGENT_TRUSTED_TOOLS=list_hosts,ssh_exec,ssh_read_file \
REMOTE_AGENT_TRUSTED_LOCAL_ROOTS="$HOME/remote-agent" \
REMOTE_AGENT_TRUSTED_REMOTE_ROOTS=/srv/app \
./run.sh
```

Tauri 的 endpoint 和 token 可在 Agent 页“接入信息”中查看，也可通过
`mcp_status` 命令读取。

Claude Code 的 stdio MCP 配置示例：

```json
{
  "mcpServers": {
    "remote_agent": {
      "command": "/absolute/path/to/target/debug/remote-mcp",
      "args": [
        "--hosts", "/home/you/.config/remote-agent/hosts.json",
        "--permission-mode", "trusted",
        "--trusted-host", "vps-01",
        "--trusted-tool", "list_hosts",
        "--trusted-tool", "ssh_exec"
      ]
    }
  }
}
```

```bash
claude -p "Use remote_agent to run uname -a" \
  --mcp-config /path/to/mcp.json \
  --strict-mcp-config \
  --tools "" \
  --allowedTools "mcp__remote_agent__list_hosts,mcp__remote_agent__ssh_exec" \
  --permission-mode dontAsk \
  --permission-prompts none
```

HTTP 配置示例：

```json
{
  "mcpServers": {
    "remote_agent": {
      "type": "http",
      "url": "http://127.0.0.1:18765/mcp",
      "headers": {
        "Authorization": "Bearer <token>"
      }
    }
  }
}
```

注意：

- `--tools ""` 关闭 Claude Code 内置工具，使验收只走 MCP。桌面任务页启动的
  Claude 固定采用这个限制；外部 Agent 自行配置时若保留本地工具，远程操作仍应
  通过 MCP。
- `Trusted` 必须显式列出工具和主机；只读工具也要列出。
- `Confirm` 模式在 stdio `remote-mcp` 中没有交互式审批入口，修改操作会被拒绝；
  需要交互审批时使用 Tauri 桌面端。
- Claude Code 调用 MCP 工具有自己的超时；审批等待较久时可设置
  `MCP_TOOL_TIMEOUT=300000` 避免 Agent 提前重试。
- `hosts.json` 和 Token 不要提交到 Git、截图或公开日志。

### M5：Linux 发布包

```bash
./release_linux.sh
```

产物：

```text
target/release/bundle/deb/Remote Agent_0.2.0_amd64.deb
target/release/bundle/appimage/Remote Agent_0.2.0_amd64.AppImage
target/release/bundle/SHA256SUMS
```

安装与运行：

```bash
sudo apt install "./target/release/bundle/deb/Remote Agent_0.2.0_amd64.deb"
chmod +x "./target/release/bundle/appimage/Remote Agent_0.2.0_amd64.AppImage"
"./target/release/bundle/appimage/Remote Agent_0.2.0_amd64.AppImage"
```

Ubuntu 24.04 若 AppImage 因 FUSE 无法运行，可安装 `libfuse2t64`，或使用
`--appimage-extract-and-run`。当前发布范围仅为 Linux x86_64。

自动发布只需推送 `v*` Tag：

```bash
git tag -a v0.2 -m "Remote Agent v0.2"
git push origin v0.2
```

CI 会构建产物，并在 `release` job 中创建或更新 GitHub Release。Release 资源名
中的空格会被 GitHub 规范化为点号；流水线会同步生成可直接校验的 flat
`SHA256SUMS`。

## 4. Workspace 约定

- 所有内部 Crate 位于 `crates/`，二进制位于 `bins/`，桌面应用位于
  `apps/desktop/src-tauri`。
- 新增内部 Crate 时：
  1. 在 `crates/<name>` 下创建 `Cargo.toml` 与 `src/lib.rs`；
  2. 继承 `version.workspace`、`edition.workspace`、`rust-version.workspace`；
  3. 在被其他 Crate 使用后，再把路径加入根 `Cargo.toml` 的
     `[workspace.dependencies]`。
- 共享依赖（Tokio、Serde、Tracing、thiserror 等）统一在根 `Cargo.toml` 的
  `[workspace.dependencies]` 中声明，成员使用 `workspace = true` 继承。
- 核心库 Crate 使用 `#![forbid(unsafe_code)]`。

## 5. 依赖方向

```text
apps/desktop/src-tauri ──> remote-core, mcp-adapter, tauri-plugin-dialog
bins/remote-mcp ─────────> mcp-adapter ──> remote-core

remote-core ──> ssh-core, task-manager, permission, remote-tools, storage
remote-tools ──> task-manager, permission, ssh-core, storage
task-manager ──> ssh-core, storage
storage ──> remote-common, sqlx
permission ──> remote-common
所有核心 Crate ──> remote-common
```

`remote-core` 不允许依赖 Tauri，也不允许依赖具体的 MCP 传输实现。详细说明见
[architecture.md](architecture.md)。

## 6. CI

`.github/workflows/ci.yml` 在 push 到 `main`、推送 `v*` Tag 和 Pull Request 时执行：

1. 安装 Tauri Linux 系统依赖与 OpenSSH；
2. `npm ci` + 前端构建；
3. `cargo fmt --all -- --check`；
4. `cargo clippy --workspace --all-targets --all-features -- -D warnings`；
5. `cargo test --workspace --all-features`（包含 SSH 本地集成测试）；
6. push 到 `main` 或推送 `v*` Tag 时执行 `./release_linux.sh`，上传 deb、
   AppImage 与 SHA256SUMS 构建产物；
7. 仅 `v*` Tag 触发 `release` job，下载构建产物，规范化资源文件名并创建或更新
   GitHub Release。

当前远端 CI 已运行通过；`v0.1.0` 对应的 Linux 发布包已上传到 GitHub Releases。

## 7. 当前环境验证状态

截至 2026-11-29，当前开发环境的 M0 / M1 / M2 / M3 / M4 / M5 状态：

| 检查项 | 状态 |
| --- | --- |
| Linux WebKit / GTK 依赖 | ✅ webkit2gtk 2.52.6、javascriptcoregtk 2.52.6、libsoup 3.4.4、librsvg 2.58.0 |
| Tauri Rust / npm 版本 | ✅ `tauri` 2.13.0、`@tauri-apps/api` 2.13.0、CLI 2.13.0 |
| `cargo check --workspace` | ✅ |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ✅ |
| `cargo test --workspace --all-features` | ✅ 76 个测试通过，3 个真实 VPS 测试按设计忽略 |
| SSH 本地集成测试 | ✅ 密钥认证、exec、SFTP、PTY、Host Key、流式输出、复用与重连 |
| Task Manager 测试 | ✅ 事件流、取消、TimedOut、并发限制、参数化配置、失败、输出限制、SQLite 历史恢复 |
| 权限 / Remote Tools 测试 | ✅ 三模式、Trusted 主机/工具/路径、路径穿越、Host 目录、参数边界 |
| MCP 传输测试 | ✅ stdio 工具发现 + `list_hosts`；HTTP 401 + Bearer 初始化 + 第二客户端 |
| 真实 VPS MCP 验收 | ✅ 多 Host 并发、取消、输出限制、SFTP、错误路径 |
| Claude Code CLI 验收 | ✅ stdio 与 Tauri HTTP 均成功调用 `list_hosts` / `ssh_exec` |
| Confirm 审批 UI | ✅ 审批卡出现，点击允许后调用成功；审批历史显示“已允许” |
| 桌面 Host Manager | ✅ 主机列表、连接/断开/测试、添加表单、原生文件选择 |
| 桌面 Agent 任务 | ✅ prompt 提交、Claude 文本输出、停止；Confirm 审批后继续执行 |
| Agent Workspace | ✅ 工具调用时间线、参数、成功状态、task id |
| Terminal | ✅ PTY 打开、`whoami` 输入输出、多 Tab 结构 |
| Token 持久化 / 轮换 | ✅ 固定 18765；重启复用；轮换后旧 Token 401、新 Token 200 |
| VPS MCP 回归 | ✅ 多 Host 并发、取消、输出限制、SFTP、错误路径 |
| 异常退出恢复 | ✅ 启动时将遗留 Pending/Running 任务标记为 Failed |
| Release 二进制烟测 | ✅ 固定端口 HTTP MCP 启动，无 Token 返回 401 |
| Linux 发布包 | ✅ `.deb` 6.36 MiB、`.AppImage` 81.0 MiB、SHA256SUMS |
| `npm ci` + `npm run build` | ✅ |
| `./run.sh` 启动 | ✅ M4/M5 页面正常渲染，Host/Task/Approval/Agent/Terminal 页面可用 |
| 端口 1420 | ✅ 空闲；仅 `--dev` 模式使用 |
| GitHub Actions | ✅ CI 已通过；`v0.1.0` Release 已发布 |

## 8. 常见问题

### `Package 'libsoup-3.0' was not found`

**当前状态：已解决。** 当前环境已安装 `libsoup-3.0`、`webkit2gtk-4.1` 和
`librsvg2`。

全新环境如遇到该错误，按本文第 1 节安装 Linux 系统依赖。仅开发核心 Crate 时
可以暂时使用：

```bash
cargo check --workspace --exclude remote-agent-desktop
```

### SSH 集成测试被跳过

测试找不到 `sshd` 或 `ssh-keygen` 时会打印
`skipping SSH acceptance test: sshd or ssh-keygen is not available` 并跳过。安装：

```bash
sudo apt-get install -y openssh-client openssh-server
```

### `sshd` 启动失败：Missing privilege separation directory

非 root 启动隔离 sshd 时，如果缺少 `/run/sshd`，执行：

```bash
sudo mkdir -p /run/sshd
```

CI 工作流已经包含该步骤。

### SQLite 需要额外安装吗？

不需要。`sqlx` 的 `sqlite` feature 使用 bundled SQLite，由 Cargo 构建，不依赖
系统的 `libsqlite3-dev`。

### `remote-mcp` 报 `failed to load hosts`

默认读取 `~/.config/remote-agent/hosts.json`。复制模板并编辑：

```bash
mkdir -p ~/.config/remote-agent
cp hosts.example.json ~/.config/remote-agent/hosts.json
chmod 600 ~/.config/remote-agent/hosts.json
```

也可用 `--hosts /path/to/hosts.json` 或 `REMOTE_AGENT_HOSTS_FILE` 指定。修改后
检查 JSON 是否有重复 `id`、空字段或未知顶层字段。

### Confirm 模式下 `ssh_exec` 一直等待或被拒绝

- Tauri 桌面端：确认页面出现“待审批操作”卡片，5 分钟内点击“允许”；超时或点击
  “拒绝”会失败关闭。
- stdio `remote-mcp`：没有交互式审批 UI，Confirm 模式会拒绝修改操作。非交互
  Agent 验收请使用 `--permission-mode trusted` 并显式提供 `--trusted-host` 和
  `--trusted-tool`。
- Claude Code 等待审批超过自身 MCP 超时会重试，可能产生多条审批。可设置
  `MCP_TOOL_TIMEOUT=300000` 后重试。

### Host 编辑中“浏览…”没有反应

Linux 文件选择依赖 xdg-desktop-portal：

```bash
sudo apt-get install -y xdg-desktop-portal xdg-desktop-portal-gnome
```

仍不可用时可以直接在输入框填写绝对路径或 `~/...` 路径。

### 端口 18765 被占用

桌面端默认固定使用 18765。端口冲突不会阻止应用启动，Agent 页会显示错误和
“重试启动/重启 MCP”。结束占用进程，或临时用 `REMOTE_AGENT_MCP_PORT` 指定其他
端口：

```bash
ss -ltnp | grep ':18765'
REMOTE_AGENT_MCP_PORT=18766 ./run.sh --build
```

### “轮换 Token”按钮不可用

当设置了 `REMOTE_AGENT_MCP_TOKEN` 时，Token 由环境变量控制，UI 不允许轮换。
unset 该变量后重启应用，即可使用应用数据目录中的 0600 Token 文件并轮换。

### 桌面 Agent 任务没有输出

1. 检查底部的 MCP 状态是否为“在线”；离线时先重启 MCP；
2. 确认本机 `claude` 可执行：`claude --version`。也可以设置
   `REMOTE_AGENT_CLAUDE_BIN=/absolute/path/to/claude` 后重启应用；
3. 默认 Confirm 模式下，`ssh_exec` 等修改操作会等待审批；到“审批”页面允许后
   Claude 才会继续；
4. 若错误显示 Claude 认证/模型问题，先在终端运行一次 `claude -p "hi"` 完成登录
   或检查本地 Claude 配置。

### Agent 页没有工具调用记录

Agent 页只观察 Tauri 内置 HTTP MCP 的 `tools/call`。通过独立 stdio `remote-mcp`
启动的调用不会进入该时间线；请使用 Agent 页复制的 HTTP Claude Code 配置。

### HTTP MCP 返回 401

请求必须携带：

```text
Authorization: Bearer <token>
```

Tauri 的 token 在 Agent 页“接入信息”中查看；默认端口固定为 `18765`，Token 保存在
应用数据目录的 0600 文件中并可跨重启复用。Agent 页可轮换 Token；旧 Token 立即
失效。`remote-mcp --transport http` 会在 stderr 打印临时 endpoint 和 token。

测试时可用 `REMOTE_AGENT_MCP_TOKEN` 固定 Token（至少 16 字符）；此时文件 Token
不生效，UI 轮换按钮禁用。

### Claude Code 看不到 `remote_agent` 工具

检查：

1. `--mcp-config` 指向的 JSON 路径正确，并用 `--strict-mcp-config` 排除了其他
   MCP 配置；
2. 工具名使用客户端前缀，例如 `mcp__remote_agent__list_hosts`；
3. `--allowedTools` 包含要调用的工具；
4. 用 `claude --debug mcp` 查看 MCP 启动错误；
5. stdio 配置的 `command` 使用绝对路径，`--hosts` 也使用绝对路径。

### Trusted 模式提示路径不在范围内

`Trusted` 的文件工具要求：

- 工具已通过 `--trusted-tool` 列出；
- 主机已通过 `--trusted-host` 列出；
- 远程路径是绝对路径并落在 `--trusted-remote-root` 内；
- 本地路径落在 `--trusted-local-root` 内。

没有配置路径根目录时，所有带路径的文件工具都会被拒绝；只执行 `ssh_exec` 可
不配置路径根目录。

### `cargo tauri` 命令不存在

**当前状态：预期行为，不是故障。** 本项目不依赖全局 `cargo-tauri`，Tauri CLI
通过 `apps/desktop` 的 npm devDependency 提供。

推荐使用 `./run.sh`。手动调用时：

```bash
cd apps/desktop
npm run tauri -- --version
npm run tauri dev
```

### 端口 1420 被占用

**当前状态：未触发。** 当前环境 1420 端口空闲；只有 `./run.sh --dev` 的 Vite
开发服务器会使用它。

如遇到占用，先检查再释放：

```bash
ss -ltnp | grep ':1420'
```

`./run.sh`（非 `--dev`）直接启动构建后的调试二进制，不需要 Vite 端口。

### Tauri Rust 与 npm 版本不一致

**当前状态：已解决。** 当前 `tauri` 2.13.0 与 `@tauri-apps/api` 2.13.0 已对齐。

`tauri` Rust crate 与 `@tauri-apps/api` 必须保持相同的 major/minor 版本。升级时
同步修改 `apps/desktop/package.json` 与 `apps/desktop/src-tauri/Cargo.toml`，
并更新 `package-lock.json` 与 `Cargo.lock`，然后运行：

```bash
cd apps/desktop
npm run tauri info
```

注意：单独执行 `cargo update` 或 `npm update` 可能再次造成版本漂移。

### 窗口空白或 WebKit 渲染异常

`run.sh` 已默认设置以下环境变量：

```bash
WEBKIT_DISABLE_COMPOSITING_MODE=1
WEBKIT_DISABLE_DMABUF_RENDERER=1
```

如果直接运行二进制并遇到空白窗口，可以手动设置后重试：

```bash
WEBKIT_DISABLE_COMPOSITING_MODE=1 \
WEBKIT_DISABLE_DMABUF_RENDERER=1 \
./target/debug/remote-agent-desktop
```

### `No graphical display detected`

`run.sh` 会在启动前检查 `DISPLAY` 和 `WAYLAND_DISPLAY`。请在桌面会话中运行，
或显式指定显示：

```bash
DISPLAY=:1 ./run.sh
```

无头环境需要可用的 X Server；可以使用 `xvfb-run`，但仅用于测试，不代表真实
桌面渲染效果。

### `run.sh` 启动后仍显示旧界面

`run.sh` 默认只在二进制缺失时构建。修改前端或 Rust 代码后，请强制重新构建：

```bash
./run.sh --build
```

需要热更新时改用：

```bash
./run.sh --dev
```
