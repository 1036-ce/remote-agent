import { useState } from "react";
import type { AgentToolCall, McpStatus, PendingApproval } from "../types";
import { agentLabel, type AgentProvider } from "../types";

type Props = {
  mcpStatus: McpStatus | null;
  toolCalls: AgentToolCall[];
  pending: PendingApproval[];
  onRotate: () => Promise<void>;
  onRestart: () => Promise<void>;
  onShowApprovals: () => void;
};

function formatTime(timestamp: number): string {
  if (!timestamp) {
    return "—";
  }
  return new Date(timestamp).toLocaleTimeString();
}

function formatDuration(durationMs?: number): string {
  if (durationMs === undefined) {
    return "运行中";
  }
  return durationMs < 1000 ? `${durationMs} ms` : `${(durationMs / 1000).toFixed(1)} s`;
}

function prettyArguments(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

export function AgentPage({
  mcpStatus,
  toolCalls,
  pending,
  onRotate,
  onRestart,
  onShowApprovals,
}: Props) {
  const [busy, setBusy] = useState<"rotate" | "restart" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [showToken, setShowToken] = useState(false);
  const [provider, setProvider] = useState<AgentProvider>("claude");

  const endpoint = mcpStatus?.endpoint ?? null;
  const token = mcpStatus?.token ?? null;
  const config =
    endpoint && token
      ? provider === "codex"
        ? `[mcp_servers.remote_agent]\nurl = ${JSON.stringify(endpoint)}\nhttp_headers = { Authorization = ${JSON.stringify(`Bearer ${token}`)} }\ntool_timeout_sec = 600\n`
        : JSON.stringify(
          {
            mcpServers: {
              remote_agent: {
                type: "http",
                url: endpoint,
                headers: { Authorization: `Bearer ${token}` },
              },
            },
          },
          null,
          2,
        )
      : null;

  const act = async (kind: "rotate" | "restart", action: () => Promise<void>) => {
    setBusy(kind);
    setError(null);
    try {
      await action();
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(null);
    }
  };

  const copyConfig = async () => {
    if (!config) {
      return;
    }
    setError(null);
    try {
      await navigator.clipboard.writeText(config);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch (reason: unknown) {
      setError(`复制失败：${reason instanceof Error ? reason.message : String(reason)}`);
    }
  };

  return (
    <section className="page agent-page">
      <header className="page-header">
        <div>
          <p className="eyebrow">MCP Workspace · Tool Timeline</p>
          <h1>Agent 工作区</h1>
          <p className="page-subtitle">
            任务页与外部 Agent 都通过本机 MCP 访问 Remote Core。这里展示接入信息、工具调用时间线、执行状态和待审批操作。
          </p>
        </div>
        {pending.length > 0 ? (
          <button className="button primary" onClick={onShowApprovals}>
            处理 {pending.length} 个审批
          </button>
        ) : null}
      </header>

      {error ? <p className="error inline-error">{error}</p> : null}

      {mcpStatus?.error ? (
        <div className="banner error-banner">
          <div>
            <strong>HTTP MCP 服务不可用</strong>
            <p>{mcpStatus.error}</p>
          </div>
          <button
            className="button"
            disabled={busy !== null}
            onClick={() => void act("restart", onRestart)}
          >
            重试启动
          </button>
        </div>
      ) : null}

      <div className="agent-grid">
        <section className="card mcp-card">
          <div className="section-heading">
            <h2>接入信息</h2>
            <span className={endpoint ? "pill ok" : "pill warn"}>
              {endpoint ? "MCP running" : "offline"}
            </span>
          </div>

          <dl className="mcp-facts">
            <div>
              <dt>Endpoint</dt>
              <dd className="mono">{endpoint ?? "—"}</dd>
            </div>
            <div>
              <dt>权限模式</dt>
              <dd>{mcpStatus?.permissionMode ?? "—"}</dd>
            </div>
            <div>
              <dt>端口</dt>
              <dd className="mono">{mcpStatus?.port ?? "—"}</dd>
            </div>
            <div>
              <dt>Token 来源</dt>
              <dd>{mcpStatus?.tokenSource ?? "—"}</dd>
            </div>
            <div className="span-2">
              <dt>Token 文件</dt>
              <dd className="mono">{mcpStatus?.tokenFile ?? "—"}</dd>
            </div>
            <div className="span-2">
              <dt>Bearer Token</dt>
              <dd className="token-row">
                <code>{token ? (showToken ? token : "•".repeat(32)) : "—"}</code>
                {token ? (
                  <button
                    className="button small"
                    onClick={() => setShowToken((visible) => !visible)}
                  >
                    {showToken ? "隐藏" : "显示"}
                  </button>
                ) : null}
              </dd>
            </div>
          </dl>

          <div className="row-actions">
            <select aria-label="MCP 配置格式" value={provider} onChange={(event) => {
              setProvider(event.target.value as AgentProvider);
              setCopied(false);
            }}>
              <option value="claude">Claude Code (JSON)</option>
              <option value="codex">Codex (TOML)</option>
            </select>
            <button
              className="button primary"
              disabled={!config}
              onClick={() => void copyConfig()}
            >
              {copied ? "已复制" : `复制 ${agentLabel(provider)} 配置`}
            </button>
            <button
              className="button"
              disabled={busy !== null}
              onClick={() => void act("restart", onRestart)}
            >
              {busy === "restart" ? "重启中…" : "重启 MCP"}
            </button>
            <button
              className="button"
              disabled={!mcpStatus?.canRotate || busy !== null}
              onClick={() => void act("rotate", onRotate)}
              title={
                mcpStatus?.canRotate
                  ? "生成新的文件 Token"
                  : "Token 由环境变量控制，无法从界面轮换"
              }
            >
              {busy === "rotate" ? "轮换中…" : "轮换 Token"}
            </button>
          </div>

          <p className="muted small mcp-note">
            任务页启动本地 Claude Code 或 Codex CLI，外部 Agent 使用复制的 HTTP MCP 配置。
            {provider === "codex" ? "将 TOML 配置合并到 ~/.codex/config.toml；已有同名配置请替换，避免重复。" : "将 JSON 配置添加到 Claude Code MCP 设置。"}
            轮换 Token 后需重新复制外部配置。两条路径的工具调用都会出现在本页。
          </p>
        </section>

        <section className="card agent-feed-card">
          <div className="section-heading">
            <h2>工具调用</h2>
            <span className="muted small">最近 {toolCalls.length} 次</span>
          </div>

          {toolCalls.length === 0 ? (
            <div className="agent-empty">
              <div className="empty-mark">MCP</div>
              <p className="muted">
                等待 Agent 调用工具。可在任务页新建 prompt，或让外部 Claude Code / Codex 使用上方 MCP 配置。
              </p>
            </div>
          ) : (
            <div className="tool-feed">
              {toolCalls.map((call) => (
                <article
                  className={`tool-call tool-${call.status}`}
                  key={call.callId}
                >
                  <header className="tool-call-head">
                    <div>
                      <div className="tool-name">{call.tool}</div>
                      <div className="muted small">
                        {formatTime(call.startedAtMs)} · {formatDuration(call.durationMs)}
                      </div>
                    </div>
                    <span
                      className={
                        call.status === "success"
                          ? "tag readonly"
                          : call.status === "error"
                            ? "tag error-tag"
                            : "tag attention"
                      }
                    >
                      {call.status === "success"
                        ? "成功"
                        : call.status === "error"
                          ? "失败"
                          : "运行中"}
                    </span>
                  </header>

                  <div className="tool-meta">
                    {call.taskId ? (
                      <span className="mono small">task: {call.taskId}</span>
                    ) : null}
                    {call.error ? (
                      <span className="error small">{call.error}</span>
                    ) : null}
                  </div>

                  <details className="tool-args">
                    <summary>参数</summary>
                    <pre>{prettyArguments(call.arguments)}</pre>
                  </details>
                </article>
              ))}
            </div>
          )}
        </section>
      </div>

      {pending.length > 0 ? (
        <section className="card pending-strip">
          <div>
            <h2>Agent 正在等待审批</h2>
            <p className="muted">
              {pending
                .map((item) => `${item.request.tool} · ${item.request.summary}`)
                .join("；")}
            </p>
          </div>
          <button className="button primary" onClick={onShowApprovals}>
            打开审批队列
          </button>
        </section>
      ) : null}
    </section>
  );
}
