import type { AgentRunStatus, ConnectionStatus } from "../types";

const CONNECTION_LABELS: Record<ConnectionStatus, string> = {
  disconnected: "未连接",
  connecting: "连接中",
  connected: "已连接",
  reconnecting: "重连中",
  failed: "失败",
};

const AGENT_RUN_LABELS: Record<AgentRunStatus, string> = {
  running: "Claude 运行中",
  completed: "已完成",
  failed: "失败",
  cancelled: "已取消",
};

export function ConnectionBadge({ status }: { status: ConnectionStatus }) {
  return (
    <span className={`status-badge status-${status}`}>
      <span className="status-dot" />
      {CONNECTION_LABELS[status]}
    </span>
  );
}

export function AgentRunBadge({ status }: { status: AgentRunStatus }) {
  return (
    <span className={`task-badge task-${status}`}>{AGENT_RUN_LABELS[status]}</span>
  );
}
