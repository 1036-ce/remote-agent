# 架构设计

## 1. 目标与约束

Remote Agent 是一个基于 Rust + Tauri 的本地远程机器管理平台。它通过统一的
Remote Core 管理 SSH 连接和远程任务，同时向 GUI 和外部 AI Agent 提供远程机器
操作能力。

最重要的架构约束：

> MCP Adapter 和 Tauri Adapter 必须调用同一个 Remote Core，不能各自实现一套
> SSH 逻辑，也不能各自持有独立的 SSH Manager。

## 2. 分层视图

```mermaid
flowchart TB
    Agent["External Local Agent"]
    Desktop["Tauri Desktop<br/>React · TypeScript · xterm.js<br/>Host Manager · Agent Workspace · Terminal"]

    MCP["MCP Adapter<br/>stdio / HTTP"]
    TauriAdapter["Tauri Adapter<br/>Commands / Events"]

    subgraph Core["Remote Core"]
        SSH["SSH Manager"]
        Task["Task Manager"]
        Tools["Tool Registry"]
        Perm["Permission"]
        Store["Storage · SQLite"]
    end

    Transport["SSH Transport<br/>russh · Tokio · SFTP · PTY"]
    Machines["Remote Linux Machines<br/>VPS · Cloud VM · Physical Server"]

    Agent -->|MCP| MCP
    Desktop -->|Tauri Commands / Events| TauriAdapter
    MCP --> Core
    TauriAdapter --> Core
    Core --> Transport
    Transport --> Machines
```

## 3. Workspace 结构

```text
remote-agent/
├── Cargo.toml               # Workspace、共享依赖与 release profile
├── rust-toolchain.toml      # Rust stable + clippy + rustfmt
├── rustfmt.toml
├── .cargo/config.toml       # cargo fmt-check / lint / test-all 别名
├── apps/
│   └── desktop/             # Tauri 2 + React + TypeScript
│       ├── src/             # React 前端
│       └── src-tauri/       # Tauri Rust 入口，依赖 remote-core
├── crates/
│   ├── remote-common/        # 共享 ID 与统一错误类型
│   ├── ssh-core/            # SSH 连接、Channel、SFTP、PTY
│   ├── task-manager/        # 任务生命周期与输出流
│   ├── permission/          # 权限策略与审批
│   ├── remote-tools/        # 与传输无关的工具层
│   ├── storage/             # Host / Task / History 持久化
│   ├── remote-core/         # 组合根，对外提供核心能力
│   └── mcp-adapter/         # MCP Server 实现
├── bins/
│   └── remote-mcp/          # 独立 MCP Server 入口
└── docs/
    ├── architecture.md
    ├── development.md
    └── security.md
```

## 4. Crate 职责与依赖

| Crate | 职责 | 当前 / 计划依赖 |
| --- | --- | --- |
| `remote-common` | `HostId`、`TaskId`、`SessionId`、`RemoteError` | `serde`、`thiserror` |
| `ssh-core` | SSH 连接、Channel、SFTP、PTY、流式命令输出 | `remote-common`、`russh`、`russh-sftp`、`tokio`、`tokio-util`、`serde`、`thiserror`、`tracing` |
| `task-manager` | 任务生命周期、输出流、取消、超时、并发限制 | `remote-common`、`ssh-core`、`storage`、`tokio`、`tokio-util`、`serde`、`thiserror`、`tracing`、`uuid`、`async-trait` |
| `permission` | 权限模式、Trusted 范围、审批接口与决策 | `remote-common`、`async-trait`、`serde`、`thiserror`、`tracing` |
| `remote-tools` | 统一远程操作接口、Host 目录、多 Host 任务执行器 | `permission`、`remote-common`、`ssh-core`、`storage`、`task-manager`、`async-trait`、`serde`、`thiserror`、`tokio`、`tracing` |
| `storage` | Task 历史持久化（SQLite / 内存） | `remote-common`、`sqlx`、`tokio`、`serde`、`thiserror`、`tracing`、`async-trait` |
| `remote-core` | 组合根：Host 配置、SSH、任务、工具、权限 | `permission`、`remote-tools`、`ssh-core`、`storage`、`task-manager`、`serde`、`serde_json`、`thiserror`、`tokio`、`tracing` |
| `mcp-adapter` | MCP Server 实现，stdio / Streamable HTTP | `rmcp`、`axum`、`base64`、`remote-common`、`remote-core`、`serde`、`serde_json`、`tokio`、`tokio-util`、`uuid` |
| `remote-mcp` | 独立 MCP Server 二进制入口与 CLI | `mcp-adapter`、`remote-core`、`permission`、`storage`、`task-manager`、`clap`、`anyhow`、`tokio`、`tracing` |
| `remote-agent-desktop` | GUI、Tauri IPC、本机 HTTP MCP、审批队列、PTY 与 Token 管理 | `remote-core`、`mcp-adapter`、`remote-common`、`ssh-core`、`storage`、`task-manager`、`tauri`、`tauri-plugin-dialog`、`tokio`、`tracing`、`uuid` |

M0–M5 的依赖均已接入。`mcp-adapter` 只依赖 `remote-core` 的公共接口，不直接
访问 `ssh-core`；两个 Adapter 共享同一套 `ToolService`、`TaskManager` 和
`SshManager`。

## 5. 依赖规则

1. `remote-common` 是最底层共享库，不能依赖工作区中的其他 Crate。
2. `ssh-core` 是唯一直接使用 `russh` / `russh-sftp` 的 Crate；上层不得绕过它
   直接操作 SSH。
3. `remote-core` 负责组合各核心 Crate，但**不能依赖 Tauri，也不能依赖具体
   的 MCP 传输实现**。
4. `mcp-adapter` 和 `remote-agent-desktop` 都依赖 `remote-core`；两者之间没有
   依赖关系。
5. `remote-tools` 是工具调用的统一入口，MCP 与 GUI 共用同一套工具语义；它通过
   `permission` 授权、通过 `task-manager` 执行、通过 `ssh-core` 访问 SFTP。
6. `task-manager` 通过 `TaskExecutor` 调用 SSH、通过 `TaskStore` 持久化，不直接
   依赖 `russh` 或 `sqlx`。M3 的 `SshTaskExecutor` 增加了 `HostId` 路由，使同一个
   Task Manager 可以服务多个主机。
7. `storage` 只提供存储 DTO 与 `TaskStore` 端口，不依赖 `task-manager`；依赖
   方向为 `task-manager -> storage`，避免循环。
8. `mcp-adapter` 不直接依赖 `ssh-core`；所有工具调用必须经过 `remote-tools` 与
   `permission`，避免 MCP 绕过审批。

## 6. SSH Core 实现（M1）

`ssh-core` 是唯一直接依赖 `russh` / `russh-sftp` 的 Crate，当前提供：

| 能力 | API | 说明 |
| --- | --- | --- |
| 连接 | `SshConnection::connect` | TCP、握手和认证分别受 `connect_timeout` 约束 |
| 连接复用 | `SshManager` | 按 `HostId` 复用；同一连接可并发打开多个 Channel |
| 状态 | `ConnectionStatus` | Disconnected / Connecting / Connected / Reconnecting / Failed |
| 认证 | `AuthMethod` | 私钥（可选 passphrase）或密码；Debug 输出会脱敏 |
| Host Key | `HostKeyPolicy` | 默认 `known_hosts`，也可用 `Pinned` 精确匹配；未知或变更一律拒绝 |
| 命令执行 | `ExecRequest` / `ExecResult` | stdout/stderr 分离、退出码、超时、取消；`human_readable_string` 生成可读摘要 |
| SFTP | `SshConnection::sftp` / `SftpClient` | 上传、下载、读写、目录浏览、元信息 |
| PTY | `SshConnection::open_pty` / `PtySession` | 交互输入、输出事件、窗口调整、关闭 |

连接内部使用一个认证后的 `russh::client::Handle`。打开 Channel 时会短暂持有互斥
锁，Channel 建立后的读写不会阻塞其他 Channel 的创建或使用。超时或取消命令时
只关闭对应 Channel，不影响同一连接上的其他任务。

集成测试位于 `crates/ssh-core/tests/acceptance.rs`：在 `127.0.0.1` 随机端口启动
隔离的 OpenSSH 实例，使用临时 host key、client key 和 authorized_keys，不修改
用户 SSH 配置。真实 VPS 验收由 `crates/ssh-core/tests/vps.rs` 覆盖（默认
`#[ignore]`，已于 2026-11-29 通过）。

## 7. Task Manager 实现（M2）

`task-manager` 把 SSH 执行转化为可观察、可取消、可持久化的任务：

| 能力 | API | 说明 |
| --- | --- | --- |
| 提交任务 | `TaskManager::submit` | 返回 `SubmittedTask`，订阅在启动前创建，不丢早期事件 |
| 执行端口 | `TaskExecutor` | 默认实现调用 `SshConnection::exec_streaming`；测试使用 FakeExecutor |
| 状态 | `TaskStatus` | Pending / Running / TimedOut / Completed / Failed / Cancelled |
| 事件 | `TaskEvent` / `TaskEventKind` | Started、Stdout、Stderr、Progress、Completed、TimedOut、Failed、Cancelled |
| 订阅 | `TaskSubscription` | 每个任务独立广播，另有全局事件流 |
| 取消 | `TaskManager::cancel` | 运行中取消会终止 SSH Channel；排队中取消不会开始执行 |
| 并发限制 | `Semaphore` | 默认 4，可通过 `TaskManagerConfig` 调整 |
| 超时 | `TaskRequest::with_timeout` | 传入 `ExecRequest`；超时后状态为 `TimedOut` |
| 输出限制 | `TaskRequest::with_max_output_bytes` | 由 `ssh-core` 截断，事件与最终结果同时受限 |
| 配置 | `TaskManagerConfig` | 并发数、默认超时、输出上限均参数化 |
| 持久化 | `storage::TaskStore` | Pending / Running / 终态均保存；支持 SQLite 与内存实现 |

### 7.1 状态语义

- 命令正常结束（包括非零退出码）→ `Completed`，实际状态看 `exit_status`。
- 超时 → `TimedOut`，`ExecResult::timed_out = true`，并发送
  `TaskEventKind::TimedOut(result)`。
- 用户取消 → `Cancelled`；若执行器返回部分结果，`wait()` 返回带
  `cancelled = true` 的结果。
- 执行器错误、连接断开、命令未返回退出码 → `Failed`，错误信息会持久化。
- 排队中被取消 → `Cancelled`，不会占用执行槽。

### 7.2 事件与生命周期

`submit` 在 spawn 前创建广播订阅，因此调用方不会错过 `Started` 和早期输出。
每个任务的广播只包含该任务的事件；`subscribe_all` 提供全局事件流。`events(id)`
返回进程内历史，`history(limit)` 从存储读取摘要，`stored_task(id)` 可读取包含
保留输出在内的完整快照。

任务自身不依赖 Tauri 生命周期：即使所有订阅者都被丢弃，任务仍会继续执行并
写入存储。GUI 真正接入 Task Manager 在 M4。

### 7.3 当前边界

M2 的 Task Manager 目前以一次性命令任务（ExecTask）为主。M3 已通过
`remote-tools` 提供同步 SFTP 文件工具，但尚未把 `TransferTask` 和
`TerminalSession` 封装为可持久化任务；M4 的终端使用独立 PTY 驱动，不进入 Task
Manager。可持久化终端/传输任务留待 M5 及后续版本。

## 8. Remote Tools、权限与 MCP（M3）

### 8.1 Host 目录与工具层

`remote-core` 从 `hosts.json` 构建 `StaticHostCatalog`。该文件只保存主机元数据、
私钥路径、`known_hosts` 路径和连接参数；密码使用 `password_env` 引用环境变量，
文件中不出现私钥内容。默认路径为 `~/.config/remote-agent/hosts.json`，可由
`REMOTE_AGENT_HOSTS_FILE` 覆盖。

`remote-tools::ToolService` 是唯一的工具实现入口：

| 工具 | 实现要点 |
| --- | --- |
| `list_hosts` / `get_host_status` | 返回 Host 元数据与 `ConnectionStatus`，不返回认证信息 |
| `ssh_connect` | 通过 `SshManager` 建立或复用连接 |
| `ssh_exec` | 提交 `TaskManager` 任务；默认等待结果，`wait=false` 返回 task id |
| `ssh_read_file` / `ssh_list_dir` | 每次操作打开独立 SFTP Channel；读取上限 16 MiB |
| `ssh_upload` / `ssh_download` | 本地路径先规范化，再交给权限层检查 |
| `get_task` / `cancel_task` | 从 SQLite 快照读取结果或请求取消 |

`SshTaskExecutor` 实现 `TaskExecutor`，按 `host_id` 从 Host 目录取配置，再通过
共享 `SshManager` 连接。因此 MCP 调用和底层任务历史看到的是同一套连接与任务
状态；GUI Agent 任务通过 HTTP MCP 间接使用这条路径。

### 8.2 权限层

`PermissionService` 接收 `PermissionRequest`（工具名、主机、是否只读、本地/远程
路径、摘要），按模式决策：

| 模式 | 行为 |
| --- | --- |
| `Read Only` | 只允许 `read_only = true` 的工具 |
| `Confirm` | 只读工具直接允许；修改操作交给 `Approver` |
| `Trusted` | 工具、主机、本地路径、远程路径必须全部落在 `TrustedScope` 内 |

`TrustedScope` 的工具范围必须显式配置，即使是只读工具也需要列出。本地路径在
进入权限层前会 `canonicalize`，防止符号链接逃逸；远程路径必须是绝对路径并做
词法规范化。远程符号链接逃逸仍是策略层限制，后续可通过 SFTP realpath 加强。

Tauri 的 `ApprovalBroker` 实现 `Approver`：把待审批请求放入队列，通过
`permission-request` 事件推送给前端，等待 `resolve_approval` 的允许/拒绝。
请求 5 分钟未处理会自动拒绝。stdio `remote-mcp` 没有交互式审批 UI，Confirm 模式
对修改操作失败关闭；非交互验收使用显式 Trusted scope。

### 8.3 MCP Adapter

`mcp-adapter` 使用官方 `rmcp 3.12`，同一套 `ToolDispatcher` 同时服务：

- `remote-mcp` 的 stdio transport；
- Tauri Backend 的 Streamable HTTP transport。

工具定义包含严格的 JSON Schema（`additionalProperties: false`、字段长度、数值
范围）和 read-only 注解。工具执行错误以 `CallToolResult::structured_error` 返回，
参数错误以 MCP `invalid_params` 返回。

HTTP Server 只绑定 `127.0.0.1`，路径为 `/mcp`，所有请求要求
`Authorization: Bearer <token>`。Token 默认 256-bit 随机值；环境变量覆盖时不得
短于 16 字符。端点与 Token 通过 Tauri 命令 `mcp_status` 提供给本机前端，不写入
日志。

验收结果：

- Claude Code CLI 通过 stdio 和 HTTP 均成功发现工具并调用 `ssh_exec`；
- 真实 VPS 返回 `completed`、退出码 0；
- 真实 VPS 的 SFTP 上传、读取、列目录、下载和远程清理通过 MCP 验收；
- Confirm 模式下桌面审批卡出现，点击允许后调用成功；
- 无 Token 的 HTTP 请求返回 401。

### 8.4 当前边界

- 审计目前写入 `tracing` 日志，尚未持久化到独立审计表。
- Host Key 变更提示、主机管理 UI、Agent 任务面板属于 M4。
- Tauri CSP 仍为 `null`，发布前必须收紧。
- 方案 C 仍是策略约束，本地 Bash 可绕过 MCP，详见
  [security.md](security.md)。

## 9. Tauri GUI 与 Agent Workspace（M4）

### 9.1 应用壳与 Host Manager

React 前端通过 Tauri commands 访问 `CoreState`，不直接触碰 SSH 或数据库。应用壳
包含 Hosts、Tasks、Approvals、Agent、Terminal 五个页面；侧边栏显示 MCP 与待审批
状态。

Host Manager 以 `hosts.json` 为唯一配置源：

- `HostFileDocument` 负责解析、校验和 0600 原子写入；
- `DynamicHostCatalog` 与 `RemoteCore` / `ToolService` 共享，保存后立即对 MCP 生效；
- 编辑或删除 Host 时会断开旧 SSH 连接，下一次操作重新读取新配置；
- 私钥和 `known_hosts` 可通过 Tauri dialog 插件选择，也可以直接输入路径。

### 9.2 Agent 任务、审批与事件

任务页发布的是给 Claude 的 prompt，而不是 Host + 远程命令：

- `submit_agent_prompt` 检查 HTTP MCP 是否在线，然后把当前 endpoint 与 Bearer
  Token 写入应用数据目录的 `agent-mcp.json`（0600），再启动本地 `claude` CLI；
- CLI 使用 `--strict-mcp-config`、`--tools ""` 和显式 `--allowedTools`，只允许
  `mcp__remote_agent__*` 的 10 个工具。Claude 根据 prompt 自行选择工具；
- `--output-format stream-json` 的 assistant 文本写入当前 run，`result` 事件确定
  最终状态；任务页只显示 Claude 输出，不展示底层工具返回值；
- 运行记录和输出保存在桌面进程内；`agent-run-update` 事件驱动左侧状态和右侧
  文本更新。`cancel_agent_run` 终止 Claude 子进程；
- `ApprovalBroker` 保存当前进程内最近 100 条审批记录，并发送
  `permission-request` / `approval-resolved` 事件；Confirm 审批允许后，等待中的
  MCP 调用继续执行。按当前决策审批不写入 SQLite。

### 9.3 Agent Workspace 与外部接入

`mcp-adapter` 增加 `ToolObserver` 端口。HTTP MCP 的每次 `tools/call` 产生：

- `ToolCallStarted`：call id、工具名、参数、开始时间；
- `ToolCallFinished`：成功/失败、错误、耗时、可选 task id。

Tauri 的 `TauriToolObserver` 将两者转发为 `agent-tool-started` /
`agent-tool-finished` 事件，前端按 call id 合并成工具时间线。Agent 页同时展示 MCP
endpoint、Token、权限模式，并提供复制 Claude Code 配置、轮换 Token 和重启 MCP。

第一版不实现自有 Agent Runtime：任务页通过本地 Claude Code CLI 子进程执行
prompt，外部 Agent 仍通过 HTTP/stdio MCP 接入。两条路径共享同一个 Remote Core
和工具实现。

### 9.4 MCP Token 生命周期

- 默认端口固定为 `18765`，保证外部 Agent 配置可跨桌面重启复用；
- Token 优先读取 `REMOTE_AGENT_MCP_TOKEN`，否则读取/创建应用数据目录下的
  `mcp-token`（0600，应用数据目录 0700）；
- Token 文件存在时跨重启复用；UI 可生成新 Token 并在同一端口重启服务；
- 端口被占用或 Token 文件不可用时，桌面端仍可启动，Agent 页显示错误并允许重试。

### 9.5 Terminal

`TerminalManager` 为每个 Tab 创建独立 PTY Channel 和驱动任务；命令通过 MPSC 发送，
避免读写锁跨 `next_event` 持有。输出经 `pty-event` 发送到 xterm.js，输入与 resize
通过 Tauri commands 回到同一 PTY。关闭 Tab 会关闭对应 PTY，不影响其他 Tab。

### 9.6 当前边界

- Agent 对话本身由 Claude Code CLI 负责；GUI 负责任务 prompt、输出展示和审批。
- GUI Agent run 仅保存在当前桌面会话内，不写入 SQLite。
- 审批历史不持久化；GUI 文件浏览器和 SFTP 管理器尚未实现。
- Tauri CSP、Host Key 变更提示、远程符号链接 realpath 校验仍未完成。

## 10. M5 发布与恢复

### 10.1 集成回归

`test_ssh_vps.sh` 现在依次执行：

- `ssh-core` 真实 VPS：连接、exec、SFTP、PTY、超时/取消、连接中断；
- `task-manager` 真实 VPS：并发、取消、超时、输出限制、断连失败；
- `remote-mcp` 真实 VPS：多 Host、并发、取消、输出限制、SFTP、参数/路径错误。

MCP HTTP 测试额外覆盖第二个客户端重新 initialize。

### 10.2 异常退出恢复

桌面任务数据库属于当前 Tauri 进程。启动时 `recover_stale_tasks` 扫描最近任务，把
上一次进程遗留的 Pending/Running 任务标记为 Failed，并写入结束时间与错误信息。
这样可以避免 GUI/进程异常退出后历史永远显示“运行中”。

stdio `remote-mcp` 默认使用独立任务数据库；如果手动让两个 Task Manager 共享同一
数据库，启动恢复会相互影响，因此文档要求不要共享运行。

### 10.3 Linux 发布包

Tauri bundle 只生成 Linux 目标：

```text
target/release/bundle/deb/Remote Agent_0.2.0_amd64.deb
target/release/bundle/appimage/Remote Agent_0.2.0_amd64.AppImage
```

Release 二进制已做启动烟测：固定端口 HTTP MCP 正常启动且无 Token 返回 401。
`SHA256SUMS` 由打包后的构建流程生成，不提交到仓库。

推送 `v*` Tag 会触发同一个 CI 工作流：`checks` job 构建并上传 Linux 产物，
`release` job 下载产物、将文件名规范化为 GitHub Release 兼容格式、生成 flat
`SHA256SUMS`，然后创建或更新对应 GitHub Release。

### 10.4 发布边界

- 不提供 GUI SFTP 文件浏览器。
- 不实现 CSP 严格化、Host Key 变更 GUI、持久化审计（按当前决策）。
- Agent 接入保持 Claude Code CLI；不实现自有 Agent Runtime。
- GUI 退出后 Agent run 结束；遗留的 Task Manager 远程任务在下次启动时恢复为
  Failed。

## 11. 关键数据流

### 11.1 外部 Agent 执行命令

```text
External Agent
  -> MCP Adapter (tool call)
  -> remote-tools (参数校验)
  -> permission (模式 / Trusted 范围 / 审批)
  -> task-manager (创建任务、订阅输出)
       -> storage (任务快照与历史)
  -> ssh-core (exec Channel)
  -> Remote Linux Host
```

### 11.2 GUI Agent 任务

```text
React UI (prompt)
  -> Tauri submit_agent_prompt
  -> Claude Code CLI (local subprocess, stream-json)
       -> HTTP MCP (127.0.0.1 + Bearer)
            -> remote-tools / permission / task-manager / ssh-core
                 -> storage (底层任务快照与历史)
            -> Remote Linux Host
  -> agent-run-update
  -> 任务页右侧显示 Claude 文本输出
```

GUI 不再直接构造远程命令；所有远程操作由 Claude 通过 MCP 发起，因此经过同一个
权限与审批层。任务页保留 Claude 输出，底层 `TaskManager` 任务仍写入 SQLite，但
不在任务页展开原始工具结果。GUI 关闭窗口时底层任务可以继续运行；退出整个应用
时执行优雅关闭。第一版不要求 Remote Core 完全脱离 Tauri 进程，但未来需要任务
在应用退出后继续执行时，应将 Remote Core 部署为独立后台服务。

## 12. 基础类型与错误

- `HostId`、`TaskId`、`SessionId` 定义在 `remote-common`，使用 newtype 包装
  `String`，避免在模块之间传递裸字符串。
- 所有跨 Crate 的错误统一收敛到 `RemoteError`；具体模块可以定义内部错误，但
  在边界处转换为 `RemoteError`。
- 任务输出保留原始字节流（`Vec<u8>`），由终端渲染层或 Agent 文本层自行决定
  编码方式。

## 13. 里程碑

| 里程碑 | 内容 | 状态 |
| --- | --- | --- |
| M0 | Workspace、Tauri 工程、核心 Crate 骨架、CI、开发文档 | 已完成 |
| M1 | SSH 连接、命令执行、SFTP、PTY | 已完成（本地 OpenSSH + 真实 VPS 验收） |
| M2 | 任务管理、实时输出、取消、超时、持久化 | 已完成（本地 + 真实 VPS 验收） |
| M3 | Remote Tools、MCP stdio / HTTP、权限机制 | 已完成（stdio / HTTP / Claude Code / 真实 VPS 验收） |
| M4 | Tauri GUI：Host Manager、Tasks、Approvals、Agent Workspace、Terminal | 已完成（桌面端端到端验收） |
| M5 | 集成测试、异常恢复、Linux 打包与发布文档 | 已完成（VPS 回归 + deb/AppImage） |
