export type ConnectionStatus =
  | "disconnected"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "failed";

export type HostInfo = {
  id: string;
  name: string;
  hostname: string;
  port: number;
  username: string;
  status: ConnectionStatus;
};

export type AuthSpec =
  | {
      type: "private_key";
      path: string;
      passphrase_env?: string | null;
    }
  | {
      type: "password_env";
      var: string;
    };

export type HostKeySpec = {
  type: "known_hosts";
  path?: string | null;
};

export type HostEntry = {
  id: string;
  name: string | null;
  hostname: string;
  port: number;
  username: string;
  auth: AuthSpec;
  host_key: HostKeySpec;
  connect_timeout_secs: number | null;
  keepalive_secs: number | null;
  keepalive_max: number | null;
  inactivity_timeout_secs: number | null;
};

export type HostsSnapshot = {
  path: string;
  error: string | null;
  hosts: HostEntry[];
};

export type McpStatus = {
  endpoint: string | null;
  token: string | null;
  permissionMode: string;
  hostsFile: string;
  port: number;
  tokenSource: "environment" | "file" | "unavailable";
  tokenFile: string;
  canRotate: boolean;
  error: string | null;
};

export type AgentRunStatus = "running" | "completed" | "failed" | "cancelled";
export type AgentProvider = "claude" | "codex";
export type ExecutionMode = "remote_only" | "native_workspace" | "native_full_access";

export const agentLabel = (provider: AgentProvider) =>
  provider === "codex" ? "Codex" : "Claude Code";

export type AgentRun = {
  executionMode: ExecutionMode;
  workingDirectory: string;
  provider: AgentProvider;
  id: string;
  prompt: string;
  status: AgentRunStatus;
  output: string;
  error: string | null;
  createdAtMs: number;
  finishedAtMs: number | null;
};

export type PermissionRequest = {
  tool: string;
  hostId: string | null;
  readOnly: boolean;
  localPaths: string[];
  remotePaths: string[];
  summary: string;
};

export type PendingApproval = {
  id: string;
  request: PermissionRequest;
  createdAtMs: number;
};

export type ApprovalRecord = {
  id: string;
  request: PermissionRequest;
  decision: "allowed" | "denied" | "expired" | "withdrawn";
  reason: string | null;
  createdAtMs: number;
  resolvedAtMs: number;
};

export type TerminalEventKind =
  | { type: "data"; data: number[] }
  | { type: "extended_data"; ext: number; data: number[] }
  | { type: "exit_status"; status: number }
  | { type: "closed" }
  | { type: "error"; message: string };

export type TerminalEvent = {
  sessionId: string;
  event: TerminalEventKind;
};

export type ToolCallStarted = {
  callId: string;
  tool: string;
  arguments: unknown;
  startedAtMs: number;
};

export type ToolCallFinished = {
  callId: string;
  tool: string;
  success: boolean;
  error: string | null;
  durationMs: number;
  taskId: string | null;
  finishedAtMs: number;
};

export type AgentToolCall = ToolCallStarted & {
  status: "running" | "success" | "error";
  error?: string | null;
  durationMs?: number;
  taskId?: string | null;
  finishedAtMs?: number;
};

export type AppInfo = {
  name: string;
  version: string;
  coreVersion: string;
};

export type PageId = "hosts" | "tasks" | "approvals" | "agent" | "terminal";
