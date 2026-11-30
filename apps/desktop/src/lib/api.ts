import { invoke } from "@tauri-apps/api/core";
import type {
  AgentRun,
  AgentProvider,
  ExecutionMode,
  AppInfo,
  ApprovalRecord,
  HostEntry,
  HostInfo,
  HostsSnapshot,
  McpStatus,
  PendingApproval,
} from "../types";

function messageOf(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }
  if (error instanceof Error) {
    return error.message;
  }
  return String(error);
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw new Error(messageOf(error));
  }
}

export const api = {
  appInfo: () => call<AppInfo>("app_info"),
  mcpStatus: () => call<McpStatus>("mcp_status"),
  rotateMcpToken: () => call<McpStatus>("rotate_mcp_token"),
  restartMcp: () => call<McpStatus>("restart_mcp"),

  hostsSnapshot: () => call<HostsSnapshot>("hosts_snapshot"),
  listHostInfos: () => call<HostInfo[]>("list_host_infos"),
  saveHost: (entry: HostEntry) => call<HostsSnapshot>("save_host", { entry }),
  deleteHost: (id: string) => call<HostsSnapshot>("delete_host", { id }),
  reloadHosts: () => call<HostsSnapshot>("reload_hosts"),
  connectHost: (id: string) => call<HostInfo>("connect_host", { id }),
  testHost: (id: string) => call<HostInfo>("test_host", { id }),
  disconnectHost: (id: string) => call<HostInfo>("disconnect_host", { id }),

  submitAgentPrompt: (prompt: string, provider: AgentProvider = "claude", executionMode: ExecutionMode = "remote_only", workingDirectory?: string) =>
    call<AgentRun>("submit_agent_prompt", { prompt, provider, executionMode, workingDirectory }),
  listAgentRuns: () => call<AgentRun[]>("list_agent_runs"),
  getAgentRun: (runId: string) =>
    call<AgentRun | null>("get_agent_run", { runId }),
  cancelAgentRun: (runId: string) =>
    call<AgentRun>("cancel_agent_run", { runId }),

  pendingApprovals: () => call<PendingApproval[]>("list_pending_approvals"),
  approvalHistory: () => call<ApprovalRecord[]>("approval_history"),
  resolveApproval: (id: string, approved: boolean) =>
    call<boolean>("resolve_approval", { id, approved }),

  openTerminal: (hostId: string, cols: number, rows: number) =>
    call<string>("open_terminal", { hostId, cols, rows }),
  ptyWrite: (sessionId: string, data: string) =>
    call<void>("pty_write", { sessionId, data }),
  ptyResize: (sessionId: string, cols: number, rows: number) =>
    call<void>("pty_resize", { sessionId, cols, rows }),
  closeTerminal: (sessionId: string) =>
    call<boolean>("close_terminal", { sessionId }),
};
