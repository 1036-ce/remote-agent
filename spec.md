# Remote Agent：项目执行计划

项目正式定义为一个基于 Rust + Tauri 的本地远程机器管理平台。

项目的核心目标是：

通过统一的 Rust Core 管理 SSH 连接和远程任务，同时向 GUI 和外部 AI Agent 提供远程机器操作能力。

整个项目采用我们前面确定的架构：

- Tauri：桌面应用和资源管理者。
- Remote Core：核心业务逻辑。
- SSH Manager：远程连接与命令执行。
- Task Manager：任务生命周期和实时输出。
- MCP Adapter：为外部 Agent 提供工具接口。
- Tauri Adapter：为 GUI 提供交互接口。

我建议采用渐进式开发方式，先完成 SSH 核心能力，再实现 GUI 和 MCP 集成，最后完善多 Agent 支持。

## 一、项目目标与范围

### 1.1 核心功能

| 模块 | 功能 | 优先级 |
| --- | --- | --- |
| SSH 管理 | SSH 连接、认证、断开、重连 | P0 |
| SSH 执行 | 远程命令执行、输出捕获 | P0 |
| 任务管理 | 任务状态、取消、超时 | P0 |
| 文件管理 | SFTP 上传、下载、目录浏览 | P1 |
| GUI | Host 管理、终端、任务展示 | P0 |
| MCP | 工具发现、工具调用 | P0 |
| 权限管理 | 命令审批、操作审计 | P0 |
| Agent | 外部 Agent 接入 | P0 |
| 多主机 | 多主机并发操作 | P1 |
| 高级功能 | 跳板机、连接复用、文件浏览器 | P2 |

### 1.2 第一版明确不做的事情

为了控制开发范围，第一版暂时不实现：

- 自己开发完整 Agent Runtime。
- 远程机器安装 Remote Agent。
- Kubernetes 集群管理。
- Docker 容器管理。
- 复杂的自动化工作流引擎。
- 多用户远程协作。

这些功能可以在核心架构稳定后逐步增加。

## 二、总体架构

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

这里需要特别注意：MCP Adapter 和 Tauri Adapter 都调用同一个 Remote Core，不应该分别实现一套 SSH 逻辑。

## 三、技术栈

| 层次 | 技术 | 说明 |
| --- | --- | --- |
| Desktop | Tauri 2 | 桌面应用 |
| Frontend | React + TypeScript | GUI |
| Terminal | xterm.js | 终端模拟 |
| Backend | Rust | 核心业务 |
| Async | Tokio | 异步任务 |
| SSH | russh | 原生 SSH 实现 |
| SFTP | russh-sftp | 文件传输 |
| Agent Interface | MCP | Agent 工具接口 |
| Database | SQLite + sqlx | 持久化 |
| Serialization | serde | 数据序列化 |
| Logging | tracing | 日志和诊断 |
| Error | thiserror / anyhow | 错误管理 |

建议优先采用 Rust 原生 SSH 实现，避免后续从 OpenSSH 子进程迁移到 russh 时重新设计连接和 Channel 管理。

## 四、Rust Workspace 设计

建议从一开始就采用 Cargo Workspace，按职责拆分 Crate。

```text
remote-agent/
├── Cargo.toml
├── rust-toolchain.toml
│
├── apps/
│   └── desktop/
│       ├── src/
│       │   ├── App.tsx
│       │   ├── components/
│       │   ├── pages/
│       │   │   ├── HostsPage.tsx
│       │   │   ├── TasksPage.tsx
│       │   │   ├── ApprovalsPage.tsx
│       │   │   ├── AgentPage.tsx
│       │   │   └── TerminalPage.tsx
│       │   └── lib/
│       └── src-tauri/
│           └── src/
│               ├── lib.rs
│               ├── state.rs
│               ├── agent_runs.rs
│               ├── approval.rs
│               ├── hosts_state.rs
│               ├── terminal.rs
│               └── token.rs
│
├── crates/
│   ├── remote-common/
│   ├── remote-core/
│   ├── ssh-core/
│   ├── task-manager/
│   ├── remote-tools/
│   ├── mcp-adapter/
│   ├── storage/
│   └── permission/
│
├── bins/
│   └── remote-mcp/
│       └── src/main.rs
│
└── docs/
    ├── architecture.md
    ├── development.md
    └── security.md
```

各 Crate 的职责：

| Crate | 职责 | 依赖方向 |
| --- | --- | --- |
| remote-common | 共享 ID 类型、统一错误类型 | 独立 |
| ssh-core | SSH 连接、Channel、SFTP、PTY | russh、remote-common |
| task-manager | 任务生命周期、输出流 | ssh-core、remote-common |
| permission | 权限策略、审批 | 独立 |
| remote-tools | 对外提供统一远程操作接口 | task-manager、permission |
| storage | Host、Task、History 持久化 | sqlx、remote-common |
| remote-core | 组合和管理上述模块 | 各核心 Crate |
| mcp-adapter | MCP Server 实现 | remote-core |
| desktop | GUI 和 Tauri IPC | remote-core、mcp-adapter |
| remote-mcp | 独立 MCP Server 入口 | mcp-adapter |

建议遵循依赖倒置原则：remote-core 不依赖 Tauri，也不依赖具体的 MCP 传输实现。

例如：

```text
desktop ──────────────┐
                      │
remote-mcp ───────────┤
                      ▼
                 remote-core
                      │
           ┌──────────┼──────────┐
           ▼          ▼          ▼
        ssh-core  task-manager  storage
```

实际开发中，remote-tools 和 permission 也属于 Core 的底层依赖。

remote-common 是所有核心 Crate 共享的最底层依赖，承载 `HostId`、`TaskId`、`SessionId` 和统一错误类型 `RemoteError`。

## 五、分阶段执行计划

我建议分为六个阶段。每个阶段都要有可运行的交付物，而不是只完成代码框架。

### 项目里程碑

1. **M0 · 工程初始化** — 基础设施：建立 Cargo Workspace、Tauri 工程和基础开发规范。
2. **M1 · SSH Core** — 核心能力：完成 SSH 连接、命令执行、SFTP、PTY。
3. **M2 · Task Manager** — 核心能力：完成异步任务管理、实时输出、取消和持久化。
4. **M3 · MCP Adapter** — Agent 接入：完成工具发现、调用、权限检查和两种传输模式。
5. **M4 · Tauri GUI** — 桌面应用：完成主机管理、终端、Agent 工作区和任务可视化。
6. **M5 · 集成与完善** — MVP 发布：完成 Agent 集成测试、安全检查、异常恢复和打包。

### M0：工程初始化

**目标：** 建立可持续扩展的项目结构。

**具体任务：**

- [x] 创建 Rust Cargo Workspace。
- [x] 创建 Tauri 2 + React + TypeScript 项目。
- [x] 创建各个核心 Crate。
- [x] 配置 Tokio、Serde、Tracing。
- [x] 配置 Clippy、Rustfmt。
- [x] 建立统一错误类型。
- [x] 建立基础 CI（编译、格式检查、单元测试）。
- [x] 完成开发文档。

建议首先确定几个基础类型：

```rust
pub struct HostId(String);

pub struct TaskId(String);

pub struct SessionId(String);
```

这些基础类型和统一错误类型定义在 `remote-common` Crate 中。统一使用 ID 类型，而不是在所有模块中传递普通字符串。

**验收标准：**

- Cargo Workspace 能够正常编译。
- Tauri 应用能够正常启动。
- 各 Crate 之间的依赖关系明确。
- CI 可以完成基础检查。

### M1：SSH Core

> 状态：已完成（2026-11-29）。SSH 连接、密钥/密码认证、Host Key 严格校验、命令执行、SFTP、PTY、连接复用与重连均已完成；本地隔离 OpenSSH 的 7 项集成测试通过，真实 VPS 验收测试也已通过。

**最高优先级**

这是整个项目最重要的基础模块。

#### 1. SSH Connection

**实现：**

- SSH TCP 连接。
- 密钥认证。
- 密码认证（可选）。
- Host Key 验证。
- 连接超时。
- Keepalive。
- 断开和重连。
- SSH 连接复用。

建议将 Host 配置和运行时连接状态分离：

```rust
pub struct HostConfig {
    pub id: HostId,
    pub name: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
}

pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Failed,
}
```

#### 2. Command Execution

**实现：**

- 执行远程命令。
- 捕获 stdout。
- 捕获 stderr。
- 获取退出码。
- 命令超时。
- 取消执行。

#### 3. SFTP

**实现：**

- 文件上传。
- 文件下载。
- 目录列表。
- 文件读取。
- 文件写入。
- 文件元信息查询。

#### 4. PTY

**实现：**

- 创建远程 Shell。
- 请求 PTY。
- 输入数据。
- 接收终端输出。
- 调整终端大小。
- 关闭终端。

建议将 PTY 和普通命令执行分开设计。前者是交互式会话，后者是一次性的 exec Channel。

**验收标准：**

使用一个真实 Linux VPS 完成以下测试：

- SSH 密钥认证。
- 执行 `uname -a`。
- 执行 `df -h`。
- 获取 stdout、stderr 和退出码。
- 上传和下载文件。
- 进入交互式 Shell。
- 同一连接上同时运行多个独立任务。

### M2：Task Manager

> 状态：已完成（2026-11-29）。命令任务（ExecTask）的任务创建、状态管理、实时输出订阅、取消、独立 TimedOut 状态、参数化配置、并发限制、SQLite 持久化、输出大小限制和连接断开处理均已实现；本地 9 项 Task Manager 测试与真实 VPS 验收通过。M3 已通过 remote-tools 提供同步 SFTP 工具；M4 的 PTY 终端使用独立驱动，不进入 Task Manager。TerminalSession / TransferTask 的任务化封装仍未实现，留待 M5 及后续版本。

这一阶段重点是把 SSH 操作转化成可管理的任务。

建议定义统一接口：

```rust
#[async_trait]
pub trait TaskExecutor: Send + Sync {
    async fn execute(
        &self,
        host_id: &HostId,
        request: ExecRequest,
        output: mpsc::Sender<ExecOutput>,
    ) -> Result<ExecResult>;
}
```

`host_id` 让同一个 Task Manager 能把任务路由到不同主机的共享 SSH 连接；
`output` 用于实时转发 stdout/stderr。M3 通过 `SshTaskExecutor` 实现该接口。

这里可以进一步区分：

- ExecTask：一次性命令执行。
- LongRunningTask：长时间运行的任务。
- TerminalSession：持续交互的终端会话。
- TransferTask：文件传输任务。

**任务状态：**

```rust
pub enum TaskStatus {
    Pending,
    Running,
    TimedOut,
    Completed,
    Failed,
    Cancelled,
}
```

**任务输出建议使用 Tokio MPSC Channel：**

```rust
pub struct TaskEvent {
    pub task_id: TaskId,
    pub event: TaskEventKind,
}

pub enum TaskEventKind {
    Started,
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Progress(u8),
    Completed(ExecResult),
    TimedOut(ExecResult),
    Failed(String),
    Cancelled,
}
```

这里建议保留原始字节流，不要在 SSH 接收层直接假设所有输出都是 UTF-8。终端渲染和 Agent 文本结果可以在各自的上层进行转换。

**需要实现：**

- [x] 任务创建和 ID 分配。
- [x] 任务状态管理。
- [x] 实时输出订阅。
- [x] 任务取消。
- [x] 超时控制。
- [x] 并发限制。
- [x] 任务结果持久化。
- [x] 输出大小限制。
- [x] 连接断开后的任务状态处理。

**验收标准：**

同时运行多个远程命令，可以独立查看输出、取消任务和获取最终结果；Tauri 窗口切换或关闭不应导致已经交由 Core 管理的任务意外丢失。

### M3：Remote Tools + MCP Adapter

> 状态：已完成（2026-11-29）。10 个工具、Host 目录、stdio MCP、Tauri 内置
> HTTP MCP（127.0.0.1 + Bearer Token）、三种权限模式、Trusted 范围约束和桌面
> 审批队列均已实现；stdio / HTTP / Claude Code CLI / 真实 VPS 验收通过。

这是 Agent 接入阶段。

首先定义不依赖 MCP 的统一工具接口。

**第一版工具列表：**

| 工具 | 参数 | 作用 |
| --- | --- | --- |
| list_hosts | 无 | 获取主机列表 |
| get_host_status | host_id | 获取连接状态 |
| ssh_connect | host_id | 建立连接 |
| ssh_exec | host_id, command；可选 timeout_secs / max_output_bytes / wait | 执行命令 |
| ssh_read_file | host_id, path | 读取文件 |
| ssh_list_dir | host_id, path | 浏览目录 |
| ssh_upload | host_id, local_path, remote_path | 上传文件 |
| ssh_download | host_id, remote_path, local_path | 下载文件 |
| get_task | task_id | 获取任务状态 |
| cancel_task | task_id | 取消任务 |

工具设计要遵循几个原则：

1. 每次操作明确目标 Host。
2. 参数必须经过严格校验。
3. 不向 LLM 暴露 SSH 密钥等敏感信息。
4. 命令执行需要权限检查。
5. 文件操作必须明确本地和远程路径的边界。

**需要实现：**

- [x] Host 目录与 `hosts.json` 加载；私钥只保存路径，密码通过环境变量提供。
- [x] `remote-tools::ToolService` 统一实现 10 个工具。
- [x] 严格 MCP 输入 Schema（`additionalProperties: false`、长度/范围约束）。
- [x] `remote-mcp` stdio MCP Server。
- [x] Tauri Backend 内置 HTTP MCP Server，绑定 `127.0.0.1` 并要求 Bearer Token。
- [x] `Read Only` / `Confirm` / `Trusted` 三种权限模式。
- [x] Trusted 的主机、工具、本地路径和远程路径范围。
- [x] Confirm 模式的桌面审批队列与 allow / deny。
- [x] Task Manager 按 `host_id` 路由，`ssh_exec` 默认同步等待，也支持 `wait=false`。
- [x] stdio / HTTP / 权限 / 真实 VPS / Claude Code CLI 验收测试。

**关键设计决定：**

- `hosts.json` 只包含主机、用户名、私钥路径、`known_hosts` 路径和超时配置；
  不保存私钥内容。密码使用 `password_env` 引用环境变量。
- `ssh_exec` 默认等待任务完成并返回保留输出；`wait=false` 立即返回 `task_id`，
  由 `get_task` 轮询、`cancel_task` 取消。
- MCP 使用官方 Rust SDK `rmcp 3.12`；stdio 与 HTTP 共用同一套工具定义和
  `ToolDispatcher`，不复制 SSH 逻辑。
- HTTP Token 默认 256-bit 随机值；可由环境变量覆盖，但不得短于 16 字符。
- `Trusted` 不是无限制授权：工具必须显式列入 tool scope，主机必须列入 host
  scope，文件路径必须落在配置的本地/远程根目录内。

#### 第一步：stdio MCP Server

实现独立 `remote-mcp` 可执行程序。

**验收：** 可以被支持 MCP 的 Agent CLI 启动，成功发现并调用 `ssh_exec`。

> 已完成：Claude Code CLI 通过 stdio 成功发现 10 个工具，并调用 `list_hosts`
> 与 `ssh_exec`；真实 VPS 返回 `completed`。真实 VPS 的 SFTP 上传、读取、列目录、
> 下载和远程清理也已通过 MCP 验收。

#### 第二步：HTTP MCP Server

在 Tauri Backend 中启动 MCP Server。

**验收：** 外部 Agent CLI 能通过本地 HTTP Endpoint 连接，并与 GUI 共享同一套 Remote Core。

> 已完成：Tauri 启动后仅监听 `127.0.0.1`，未携带 Token 返回 401；Claude Code
> CLI 通过 Bearer Token 调用 `ssh_exec` 成功。HTTP 与 GUI 共用同一个
> `RemoteCore`。

#### 第三步：权限机制

建议设计三种模式：

| 模式 | 行为 |
| --- | --- |
| Read Only | 只允许读取和查询 |
| Confirm | 操作前要求用户批准 |
| Trusted | 允许预先授权范围内的操作 |

第一版建议默认采用 Confirm 模式。

特别注意：Trusted 不应等于任意 Shell 命令无限制执行，而应受主机范围、工具范围和路径策略约束。

> 已完成：Tauri 使用桌面审批队列实现 Confirm；stdio `remote-mcp` 在 Confirm
> 模式下没有交互式审批 UI，因此对需要审批的操作失败关闭，非交互验收使用显式
> Trusted scope。

### M4：Tauri GUI

> 状态：已完成（2026-11-29）。Host Manager、Agent 任务面板、审批历史、Agent
> Workspace 和多 Tab PTY 终端均已实现；Host 配置以 `hosts.json` 为唯一来源，
> Token 采用固定端口 18765 + 0600 文件持久化，并支持 UI 轮换。

GUI 不应该只是 SSH 配置界面，而应该围绕 Agent 工作流设计。

**已完成：**

- [x] 应用壳：侧边栏、页面导航、MCP/审批状态、全局事件。
- [x] Host Manager：添加/编辑/删除、原生文件选择私钥与 known_hosts、连接/断开/测试、状态展示。
- [x] `hosts.json` 读写与动态 Host 目录；保存后无需重启 MCP。
- [x] Agent 任务面板：提交给 Claude 的 prompt、Claude 自行选择 MCP 工具、右侧实时显示 Claude 文本输出、停止任务与 Confirm 审批联动。
- [x] 审批页：待处理队列、允许/拒绝、当前进程内审批历史。
- [x] Agent Workspace：MCP 接入信息、复制 Claude Code 配置、工具调用时间线、参数、状态、task id、待审批提示。
- [x] 终端：xterm.js 多 Tab、PTY 输入输出、resize、关闭会话。
- [x] MCP Token 持久化：固定端口 `18765`、0600 Token 文件、环境变量优先、UI 轮换与重启。
- [x] 真实 VPS 验收：Host 连接、Agent 工具调用、Claude prompt 任务、审批、终端与 Token 轮换。

**当前边界：**

- 不实现自有 Agent Runtime：任务页通过本地 Claude Code CLI 子进程执行 prompt，外部 Claude Code 通过 HTTP MCP 接入；页面负责展示 Claude 输出、工具调用和审批。
- 审批历史仅保存在当前进程内，不写入 SQLite（按当前阶段决策）。
- 文件传输已通过 MCP 工具可用，GUI 暂未提供独立文件浏览器。
- Tauri CSP 与主机 Key 变更提示仍留待 M5。

建议按以下顺序实现。

#### 页面一：Host Manager ✅

*参考来源：blog.kylerobins.com*

**功能：**

- 添加、编辑、删除 Host。
- SSH 密钥选择。
- 连接和断开。
- 显示连接状态。
- 测试连接。

#### 页面二：Terminal ✅

*参考来源：nyaterm.app*

**功能：**

- xterm.js。
- 多终端 Tab。
- PTY 输入输出。
- 终端大小同步。
- 命令执行状态。
- 终端会话关闭。

#### 页面三：Agent Workspace ✅

*参考来源：medevel.com*

**功能：**

- Agent 对话区域。
- Tool Call 展示。
- 工具参数展示。
- 工具执行状态。
- 执行审批。
- Claude 输出展示。
- 最终结果展示。

第一版不实现自有 Agent Runtime；GUI 任务页启动本地 Claude Code CLI，Agent
Workspace 负责接入信息和工具调用可视化。

#### 页面四：Agent 任务 ✅

**功能：**

- 提交给 Claude 的 prompt。
- Claude 自行选择 MCP 工具。
- 右侧显示 Claude 文本输出，不展示底层工具结果。
- 运行状态与停止任务。
- 通过审批页处理 Confirm 模式的修改操作。

### M5：集成测试与 MVP 发布

> 状态：已完成（2026-11-29）。完成 M1–M4 的 VPS 回归、MCP 多工具/多 Host
> 验收、异常退出任务恢复、Release 二进制烟测与 Linux `.deb` / `.AppImage`
> 打包。按当前决策不增加 GUI SFTP 浏览器、CSP/Host Key 硬化与持久化审计。

**发布范围：**

- Linux x86_64：`.deb` 与 `.AppImage`。
- 不实现自有 Agent Runtime：任务页启动本地 Claude Code CLI；外部 Agent 通过
  HTTP/stdio MCP 接入。

**已完成：**

- [x] 真实 VPS SSH / Task Manager / MCP 回归。
- [x] MCP 多 Host、并发、取消、输出限制、SFTP 与错误路径。
- [x] 应用异常退出后，将遗留 Pending/Running 任务恢复为 Failed。
- [x] Release 二进制启动与固定端口 MCP 烟测。
- [x] Linux deb/AppImage 打包与 SHA256SUMS。
- [x] 文档同步发布与安装方式。

**已知边界：**

- GUI SFTP 文件浏览器、CSP 严格化、Host Key 变更提示、持久化审计按当前决策未实现。
- GUI 进程退出后不继续运行 Agent run；下次启动会把遗留的底层任务标记为 Failed。
- stdio `remote-mcp` 与 Tauri 默认使用不同任务数据库；共享数据库时不可同时运行两个
  Task Manager。

最后重点验证整个系统的完整工作流：

```text
用户启动 Tauri
       |
       v
添加 VPS-01
       |
       v
建立 SSH 连接
       |
       v
启动 MCP Server
       |
       v
外部 Agent CLI 连接 MCP
       |
       v
用户提出任务
       |
       v
Agent 调用 SSH Tool
       |
       v
Remote Core 执行命令
       |
       +------> Agent 获取执行结果
       |
       +------> GUI 实时展示输出
       |
       v
Agent 汇总结果
```

**重点测试：**

- [x] SSH 连接中断：VPS Task 测试在运行中断开连接，任务进入 Failed。
- [x] Agent 中途退出：MCP/任务生命周期独立；外部 CLI 退出不会取消已提交任务（GUI 级断线未做自动化）。
- [x] GUI 中途退出：启动时把遗留 Pending/Running 任务恢复为 Failed。
- [x] MCP Client 重连：HTTP MCP 测试覆盖第二次 initialize。
- [x] 同一 Host 多任务并发：VPS Task 测试。
- [x] 不同 Host 并发执行：VPS MCP 测试使用两个 Host ID 同时执行。
- [x] 任务取消：本地、VPS Task 与 MCP 测试。
- [x] 敏感操作审批：权限单元测试与 Tauri Confirm 手工验收。
- [x] 超大输出处理：Task/VPS/MCP 输出限制测试。
- [x] SSH Host Key 发生变化：ssh-core 本机集成测试拒绝不匹配 Host Key。
- [x] 文件传输异常：MCP 测试覆盖缺失本地文件、缺失远程文件和越界路径。

## 六、关键设计决策

开发过程中有几个问题需要提前确定，避免后期重构。

### 6.1 SSH Connection 与 Channel 的关系

建议采用以下模型：

```text
Host
  |
  v
SshConnection
  |
  +---- Channel 1: Exec
  |
  +---- Channel 2: Exec
  |
  +---- Channel 3: PTY
  |
  +---- SFTP Session
```

一个 Host 对应一个逻辑连接管理器，一个连接可以拥有多个 Channel。

注意需要区分逻辑 Session 和底层 TCP/SSH Connection，避免将一个连接错误地设计成只能执行一个任务。

### 6.2 Task Manager 是否应该独立于 Tauri？

建议独立于 GUI 生命周期，但第一版不必独立于 Tauri 进程。

也就是说：

```text
Tauri Process
    |
    +-- Remote Core
          |
          +-- SSH Manager
          |
          +-- Task Manager
```

用户关闭 GUI 窗口时，可以保留后台运行；用户退出整个应用时，需要执行优雅关闭。

如果未来要求 Agent 或 GUI 完全退出后，任务仍然持续运行，就需要将 Remote Core 部署成独立后台服务，而不是仅仅依赖 Tauri 的窗口生命周期。

### 6.3 MCP Server 不应该持有独立 SSH Manager

这是一个重要约束：

```text
                   Remote Core
                       |
                  SSH Manager
                       |
                  Task Manager
                       |
              +--------+--------+
              |                 |
          MCP Adapter      Tauri Adapter
              |                 |
          Agent CLI             GUI
```

不要出现：

```text
MCP Server -> SSH Manager A
Tauri      -> SSH Manager B
```

否则会造成连接状态、任务状态和资源管理不一致。

### 6.4 安全边界

尤其需要注意，Agent 能够调用远程 Shell，本质上具有很高的操作权限。

**建议：**

- SSH Host Key 默认严格校验。
- 不允许 Agent 读取 SSH 私钥。
- HTTP MCP 只监听 127.0.0.1。
- MCP HTTP 使用随机访问令牌或等效认证。
- 对有副作用的操作进行审批。
- 文件传输路径明确区分本地和远程。
- 不允许通过参数注入绕过工具权限策略。
- 日志记录工具调用和审批结果，但不记录密码、私钥等凭据。

## 七、MVP 验收标准

我建议将以下内容作为第一版正式交付标准。

### MVP Definition of Done

**Release Criteria**

**验收进度：12/12**

- [x] 能够添加、编辑和删除 SSH Host
- [x] 能够使用 SSH Key 连接 Linux VPS
- [x] 能够执行命令并实时获取 stdout / stderr
- [x] 能够使用 SFTP 上传和下载文件（MCP 工具已验收；GUI 文件浏览器待后续）
- [x] 能够打开交互式 SSH Terminal
- [x] 能够管理异步任务、取消任务和查看结果
- [x] 能够启动 MCP stdio Server
- [x] 能够启动本地 HTTP MCP Server
- [x] 外部 Agent CLI 能够发现和调用 SSH Tools
- [x] GUI 能够展示 Agent 的工具调用和执行状态
- [x] 能够对敏感操作进行审批
- [x] 能够记录任务历史和执行结果

## 八、实际开发顺序与工作安排

我建议不要严格按照前面六个阶段完全串行开发，可以适当并行：

| 顺序 | 工作内容 | 主要交付物 |
| --- | --- | --- |
| 1 | Workspace + Tauri 初始化 | 可运行工程 |
| 2 | SSH Connection | SSH 连接模块 |
| 3 | Command Execution | 命令执行模块 |
| 4 | Task Manager | 任务管理模块 |
| 5 | MCP stdio | 可供 CLI 使用的 MCP Server |
| 6 | Tauri Host Manager | 主机管理界面 |
| 7 | MCP HTTP | GUI 管理的 MCP 服务 |
| 8 | SFTP + PTY | 文件和终端能力 |
| 9 | Agent Workspace | Agent 操作可视化 |
| 10 | Permission + History | 权限和审计 |
| 11 | 集成测试与打包 | MVP |

这里我有一个特别建议：尽早完成 MCP stdio 的端到端测试。

原因是它能在 GUI 尚未完成时，就验证整个架构最重要的部分：

```text
Agent CLI
   |
   v
MCP Server
   |
   v
Remote Tools
   |
   v
SSH Manager
   |
   v
VPS
```

只要这条链路打通，就证明项目的核心价值已经实现。

## 九、第一轮具体开发任务

我建议现在就进入 M0，先不要同时开发所有模块。

第一轮只完成以下内容：

### Sprint 1：工程骨架与 SSH 技术验证

**第一轮开发**

任务列表：

- [ ] 创建 Cargo Workspace。
- [ ] 创建 ssh-core Crate。
- [ ] 创建 remote-core Crate。
- [ ] 创建 remote-tools Crate。
- [ ] 创建 mcp-adapter Crate。
- [ ] 创建 Tauri 2 工程。
- [ ] 使用 russh 实现最小 SSH 连接。
- [ ] 使用 SSH 执行 `uname -a`。
- [ ] 实现 stdout、stderr 和退出码获取。
- [ ] 编写 SSH 单元测试和集成测试。

**本轮最终交付：**

```text
Local Rust Program
     |
     v
russh
     |
     v
Remote VPS
     |
     v
Execute uname -a
     |
     v
Return ExecResult
```

暂时不做 GUI 交互、不做 Agent、不做复杂任务调度。

我的建议是先把这个项目当作一个 Rust 系统工程来建设，而不是先做一个漂亮的 GUI。SSH Connection、Channel、Task 生命周期这些基础抽象一旦设计正确，后面的 GUI 和 Agent 接入会容易很多。
