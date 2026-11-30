# 安全设计

## 1. 安全边界

Remote Agent 允许外部 Agent 通过 MCP 调用远程 Shell，本质上具有很高的操作
权限。安全设计的目标是：在保留自动化能力的同时，让权限、审批和审计边界清晰
可控。

主要威胁来源：

- 外部 Agent 被提示注入或被恶意构造，尝试执行未授权操作；
- 远程主机被攻陷，返回恶意输出或篡改 Host Key；
- 本地 HTTP MCP 端口被其他本机进程滥用；
- 凭据、私钥或命令输出进入日志、UI 或 Agent 上下文。

## 2. 当前状态（M0–M5）

M0–M2 建立了工程骨架、SSH Core 和 Task Manager；M3 接入了统一工具层、权限与
MCP；M4 接入了桌面 GUI、审批页面、Agent 工具时间线和 PTY 终端；M5 完成 VPS
回归、异常退出恢复与 Linux deb/AppImage 发布。当前安全基线：

- 核心库 Crate 使用 `#![forbid(unsafe_code)]`。
- `ssh-core` 支持私钥（可选 passphrase）和密码认证；`AuthMethod` 的 Debug 输出
  对密码和 passphrase 脱敏，集成测试覆盖该行为。
- Host Key 默认严格校验 `~/.ssh/known_hosts`，也支持 `Pinned` 精确匹配；未知
  或变更的 Host Key 一律拒绝连接。
- 一条 SSH 连接可以并发打开多个 Channel；命令超时或取消只关闭对应 Channel，
  不影响其他任务。
- `task-manager` 为任务提供实时输出、取消、超时和并发限制；命令与保留输出会写入
  `storage`（SQLite 或内存实现），因此命令文本、stdout 和 stderr 属于本地持久化
  数据。
- 输出按 stdout + stderr 总字节数限制（默认 8 MiB），超出部分不保留并在结果中
  标记 `truncated`。
- `remote-tools` 暴露 10 个工具；所有工具调用先经过 `permission`，再进入 SSH、
  SFTP 或 Task Manager。MCP Adapter 不直接依赖 `ssh-core`。
- 三种权限模式已实现：`Read Only` 拒绝修改操作，`Confirm` 通过 `Approver` 审批，
  `Trusted` 要求工具、主机和路径都落在显式 `TrustedScope` 内。
- Tauri 的 Confirm 审批队列通过 `permission-request` 事件推送，5 分钟未处理自动
  拒绝；stdio `remote-mcp` 在 Confirm 下没有交互式 UI，修改操作失败关闭。
- HTTP MCP 只绑定 `127.0.0.1`，路径 `/mcp`，要求 Bearer Token；Token 默认
  256-bit 随机值，环境变量覆盖时不得短于 16 字符。
- HTTP 端点默认固定为 `127.0.0.1:18765`；Token 优先使用
  `REMOTE_AGENT_MCP_TOKEN`，否则保存在应用数据目录的 0600 文件中，应用数据目录
  权限为 0700。桌面 UI 支持轮换 Token 并在同一端口重启。
- HTTP Token 通过本机 Tauri 命令提供给前端，并可复制 Claude Code 配置；Token
  不写入 `tracing` 日志。
- `hosts.json` 只保存私钥路径、`known_hosts` 路径和连接参数；密码通过
  `password_env` 引用环境变量，不保存私钥内容。GUI 保存时使用 0600 原子写入。
- GUI 命令包括 Host CRUD、连接/断开/测试、Agent prompt 提交/停止、审批、MCP 状态
  和 PTY；没有通用“执行任意 shell”命令。终端是用户显式打开并交互的 PTY。
- PTY 会话与 Host 共享 `SshManager`；删除 Host 或关闭终端会关闭对应 Channel。
- Agent 工具时间线在本机 UI 中展示工具名、参数、状态和 task id，参数不会写入
  持久化审计。
- 本地文件路径在进入权限层前会 `canonicalize`，用于防止符号链接逃逸；远程路径
  做绝对路径与词法 `..` 规范化。
- 工具参数有 JSON Schema 和运行时双重校验：命令、路径、ID 长度、超时、输出上限
  均有边界；`ssh_read_file` 单次最多读取 16 MiB。
- Tauri 前端目前暴露 `app_info`、`mcp_status`、Host CRUD/连接、Agent prompt
  提交/查询/停止、审批查询/决策、Agent 事件和 PTY 命令。GUI 不提供直接执行远程
  命令的 Tauri command。
- GUI prompt run 通过本地 `claude` 子进程启动，使用 `--tools ""` 关闭 Claude Code
  内置工具，并通过 `--allowedTools` 仅允许 10 个 `mcp__remote_agent__*` 工具；
  当前 MCP endpoint 与 Token 写入应用数据目录的 `agent-mcp.json`（0600）。
- `tauri.conf.json` 的 CSP 目前为 `null`，在 GUI 功能落地前必须收紧（见第 4 节）。
- 审计目前写入 `tracing` 日志，尚未持久化到独立审计表。Agent run 的 prompt 和
  Claude 输出只保存在当前桌面进程内。

## 3. 强制约束

### 3.1 SSH

- 默认严格校验 SSH Host Key；Host Key 变化目前直接拒绝连接，GUI 中的变更提示
  与确认流程待 M5 实现。
- 私钥仅由 `ssh-core` 读取，不允许通过工具接口返回给 GUI 或 Agent。
- 连接、认证、超时和重连由 `ssh-core` / `SshManager` 统一管理。M3 的 stdio MCP、
  Tauri HTTP MCP 和 GUI 最终都通过同一个 `RemoteCore` 与 `SshManager` 访问主机，
  不各自建立连接。

### 3.2 MCP

- HTTP MCP Server 只监听 `127.0.0.1`，不绑定外部网卡；实现使用
  `TcpListener::bind(127.0.0.1)`。
- HTTP MCP 使用 256-bit 随机 Bearer Token，不允许无认证暴露；无 Token 或错误
  Token 返回 401。覆盖 Token 时强制至少 16 字符。
- 固定端口 `18765` 便于外部 Agent 配置复用；端口冲突不会阻止桌面应用启动，
  Agent 页显示错误并允许重试。
- Token 文件与应用数据目录使用私有权限；轮换后旧 Token 立即失效。
- stdio 与 HTTP 共用同一套工具定义和 `ToolDispatcher`，避免两套逻辑产生权限差异。
- MCP 工具参数使用严格 JSON Schema（`additionalProperties: false`）并在
  `ToolService` 再做长度、范围和空值校验。
- 不向 LLM 暴露 SSH 密钥、密码、Token 等内容；`list_hosts` 只返回主机元数据。
- HTTP Token 不写入日志；仅通过本机 Tauri IPC 提供给前端。stdio 模式不生成 Token。

### 3.3 权限与审批

第一版默认使用 `Confirm` 模式：

| 模式 | 行为 |
| --- | --- |
| Read Only | 只允许读取和查询 |
| Confirm | 操作前要求用户批准 |
| Trusted | 允许预先授权范围内的操作 |

`Trusted` 不等于任意 Shell 命令无限制执行，必须同时受主机范围、工具范围和
路径策略约束。当前实现要求：

- 工具必须显式加入 `TrustedScope.allowed_tools`，只读工具也不例外；
- 目标 Host 必须加入 `allowed_hosts`；
- 文件工具的本地路径必须落在 `local_roots`，远程路径必须落在绝对路径
  `remote_roots`；
- scope 为空时所有操作被拒绝。

Confirm 模式在 Tauri 中有真实审批 UI；stdio `remote-mcp` 没有交互式审批入口，
因此使用 `AutoDeny` 失败关闭。需要非交互验收时使用显式 Trusted scope。

Tauri 审批历史保存在当前进程内最近 100 条记录，不写入 SQLite；退出应用后清空。

GUI 的“新建任务”表单提交的是给 Claude 的 prompt。Claude Code 子进程通过
Remote Agent HTTP MCP 调用工具，因此 `ssh_exec` 等修改操作仍按权限模式处理：
默认 Confirm 模式会在审批页等待用户允许，允许后 Claude 继续执行。GUI 本身不再
直接向 TaskManager 提交远程命令，也不绕过审批层。Prompt 提交动作视为本地用户
发起；底层工具调用仍受 MCP 权限约束。

### 3.4 文件传输

- 明确区分本地路径与远程路径，禁止隐式路径推断。
- SFTP 上传、下载、读取和目录浏览通过 `remote-tools` 暴露；每次操作使用独立
  SFTP Channel。
- 本地上传源必须存在且为普通文件；下载目标会先规范化，已存在的符号链接会解析
  到真实路径后再检查 Trusted 根目录。
- 远程路径必须是绝对路径（Trusted 模式）并拒绝 `..` 逃逸到根之外。当前远程
  路径校验是词法校验，远程主机上的符号链接仍可能逃逸；后续可通过 SFTP realpath
  加强。
- `Read Only` 和 `Confirm` 不限制具体文件路径，边界是 SSH 用户自身的文件权限；
  路径根目录约束仅在 `Trusted` 模式生效。

### 3.5 审计与日志

- `PermissionService` 记录工具名、主机、模式和允许/拒绝结果；Tauri
  `ApprovalBroker` 记录审批请求、允许/拒绝和超时。
- 这些记录当前写入 `tracing` 日志；审批历史在本机内存中保留最近 100 条，尚未
  持久化到独立审计表。
- Agent Workspace 的工具时间线只在当前桌面进程内保存，不写入数据库。
- 不记录密码、私钥、访问令牌等凭据；`AuthMethod` Debug 已脱敏，HTTP Token 不
  进入日志。
- 对超大输出设置大小限制，避免日志或内存被耗尽。
- MCP 工具创建的底层 Task Manager 任务会把命令文本、stdout/stderr 和执行结果
  写入任务历史；需要明确本地数据库的保留策略和敏感信息处理方式。GUI Agent run
  的 prompt 和 Claude 输出当前只在进程内，不写入数据库。

## 4. 发布硬化项（当前决策：部分暂缓）

M5 已完成 Linux MVP 发布；以下未勾选项按当前决策暂缓，不影响当前 Linux 发布包，
但仍是后续版本的安全债务。

- [ ] 为 Tauri 配置严格 CSP，移除当前的 `csp: null`。
- [x] 实现 SSH Host Key 严格校验（`known_hosts` / `Pinned`，未知或变更直接拒绝）。
- [ ] 在 GUI 中对 Host Key 变化进行提示与确认。
- [x] 实现 MCP HTTP 的本地绑定与访问令牌（127.0.0.1 + Bearer，401 已验收）。
- [x] 实现 HTTP Token 的本地保存、轮换与重启策略（固定 18765 + 0600 文件 + UI 轮换）。
- [x] 实现 `Read Only` / `Confirm` / `Trusted` 权限模式。
- [x] 实现命令审批（Tauri Confirm 队列，允许/拒绝/超时）。
- [ ] 将审批与工具调用审计持久化（当前决策：暂缓；仅 tracing + 进程内历史）。
- [x] 对文件传输路径做边界校验（本地 canonicalize；Trusted 本地/远程根目录）。
- [x] 对任务输出做大小限制（`ssh-core` 截断，Task Manager 与持久化结果同步受控）。
- [x] 确认认证错误信息和日志不泄露凭据（Debug 脱敏、Token 不写日志）。
- [x] 实现 Host Manager、Agent 任务面板、审批页与多 Tab PTY 终端。
- [ ] 为 GUI 增加 SFTP 文件浏览器（MCP 文件工具已可用）。

## 5. Agent 执行边界（方案 C：策略约束）

任务默认使用“仅 SSH”模式。显式选择“本机工作区 + SSH”并提交时，用户为该任务
一次性授权原生本机工具：Claude 开放 Read/Glob/Grep/Edit/Write/Bash，Codex 开放
shell、编辑和图片读取，使用 workspace-write 沙箱。此模式下的本机操作不经过
Remote Core 审批，也不进入 MCP 时间线；远程 MCP 审批仍独立生效。Claude 的工作
目录不是文件访问边界，Bash 可访问当前用户有权限的其他位置。Codex 沙箱不允许
的操作直接失败，不请求绕过沙箱。Linux 任务使用独立进程组，停止时结束整个组。

以下关闭原生工具及只读沙箱的描述适用于默认“仅 SSH”模式。

Codex 的“本机完全访问 + SSH”是用户每次提交时显式选择的独立模式：
`--sandbox danger-full-access` 配合 `approval_policy="never"`，以当前用户权限执行。
本机文件和网络访问不受工作目录限制，不经过本应用审批；remote_agent MCP 仍由
Remote Core 审批。此模式不修改系统 AppArmor，也不因其他模式沙箱失败而自动启用。

Codex 桌面任务使用 `exec --ephemeral`、只读沙箱和 `approval_policy="never"`，
关闭 shell、view_image、apps、plugins、hooks、浏览器及多 Agent 功能，只配置
remote_agent MCP 的 10 个工具。Codex CLI 可能仍暴露模型内置的辅助工具（如计划、
补丁）；本地文件修改由只读沙箱拒绝，不能将工具开关视为 OS 级隔离保证。
不使用绕过沙箱或持久化 trust 参数。
Codex 对 `remote_agent` 服务使用 `default_tools_approval_mode="approve"`，将工具
调用交给 Remote Core；它不批准 Core 中的请求，Confirm 模式仍需在应用审批页允许。
用户配置仅提取模型和服务商字段，登录仍使用现有 CODEX_HOME；不继承用户 MCP、
hooks、插件和项目指令。HTTP Token 仅通过子进程环境传入，不放入 Codex 命令行或
新增配置文件；输出中的 Token 会脱敏。外部 Codex 配置复制包含 Token，轮换后需更新。

当前选择采用**策略约束**，而不是硬隔离：

- **GUI prompt run（较严格）**：任务页启动的 Claude Code 子进程使用
  `--tools ""` 关闭内置工具，只允许 `mcp__remote_agent__*`，因此不能通过 Claude
  内置的 Bash 等工具绕过 MCP。它仍会加载用户级 Claude 设置（`--setting-sources
  user`），用户配置的 hooks/插件可能执行本地代码；且进程以当前用户身份运行，
  因此不是 OS 级沙箱。
- **外部 Agent（策略约束）**：通过 Agent 页配置接入的外部 Claude Code 可以使用
  本地工具；其内置 Read、Edit、Bash、WebFetch 等只在 host 上运行。
- **远程域**：Agent 对远程 Linux 主机的操作应通过 `remote_agent` MCP 工具执行
  （exec、SFTP 等已暴露工具；PTY 尚未通过 MCP 暴露）。Remote Agent 的权限与审计
  覆盖这条路径。
- **MCP Server 只在 host 运行**：监听 `127.0.0.1` 并要求访问令牌；远程机器只运行
  标准 sshd / SFTP，不安装 Remote Agent。
- GUI 通过 Tauri Adapter 启动 Claude 任务；外部 Agent 通过 MCP 访问同一个 Core。
  MCP 工具调用经过 Agent 权限层；主机管理、审批和终端等本地操作直接使用 Core。

**明确限制：**

- 策略约束不是强制隔离。外部 Claude Code 的本地 Bash 仍然可以直接执行 `ssh`、
  `scp`、`curl` 等命令绕过 MCP；Remote Agent 无法阻止。GUI prompt run 关闭了
  内置工具，但仍加载用户级设置、以用户权限运行，不能替代容器或独立用户隔离。
- Agent 路径的审计只记录 MCP 工具调用；本地工具调用不会进入 Remote Agent 的
  审计记录。GUI 操作（包括终端）只写 tracing 日志，审批历史仅在内存中保留。
- UI 必须区分“本地工具执行”和“远程 MCP 执行”，文档不得声称已经硬隔离。
- 该模式适用于可信本地用户/Agent，以及开源用户自行审查代码的场景。

如果未来需要硬隔离，可选方案包括：限制本地工具白名单、OS 沙箱/网络 egress
限制、独立操作系统用户或容器。这些都不在当前 v1 范围内。

## 6. 待决策

以下问题尚未确定，需要在对应里程碑前明确：

- SSH 私钥的存储方式（系统 keyring、加密文件，或仅引用用户已有文件）。当前
  仅保存并使用用户提供的私钥路径，不复制私钥内容。
- Host Key 变更时 GUI 的提示与确认交互（待 M5）。
- SQLite 中命令历史与输出的保留时间、清理策略，以及是否需要静态加密。
- 任务历史中可能包含敏感命令或输出，是否需要按 Host/工具进行脱敏或禁止持久化。
- 是否需要持久化审计数据库，以及审批历史的保留周期。
- GUI SFTP 文件浏览器的路径选择与覆盖确认交互。
- 是否持久化 GUI Agent run 的 prompt 与 Claude 输出，以及保留/清理策略。
- 远程符号链接逃逸的 realpath 校验时机（M4 / M5）。
- Tauri CSP 的具体策略与前端资源白名单。
