import { lazy, Suspense, useEffect, useState, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "./lib/api";
import { AgentPage } from "./pages/AgentPage";
import { ApprovalsPage } from "./pages/ApprovalsPage";
import { HostsPage } from "./pages/HostsPage";
import { TasksPage } from "./pages/TasksPage";

const TerminalPage = lazy(() =>
  import("./pages/TerminalPage").then((module) => ({
    default: module.TerminalPage,
  })),
);
import type {
  AgentToolCall,
  AppInfo,
  ApprovalRecord,
  HostEntry,
  HostInfo,
  HostsSnapshot,
  McpStatus,
  PageId,
  PendingApproval,
  ToolCallFinished,
  ToolCallStarted,
} from "./types";
import "./App.css";

type NavItem = {
  id: PageId;
  label: string;
  hint: string;
  icon: ReactNode;
};

const NAV_ITEMS: NavItem[] = [
  {
    id: "hosts",
    label: "主机",
    hint: "SSH Host Manager",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <rect x="3" y="4" width="18" height="7" rx="2" />
        <rect x="3" y="13" width="18" height="7" rx="2" />
        <path d="M7 7.5h.01M7 16.5h.01" />
      </svg>
    ),
  },
  {
    id: "tasks",
    label: "任务",
    hint: "Claude Prompt Runs",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M9 6h11M9 12h11M9 18h11" />
        <path d="m4 6 1.2 1.2L7 5.4M4 12l1.2 1.2L7 11.4M4 18l1.2 1.2L7 17.4" />
      </svg>
    ),
  },
  {
    id: "approvals",
    label: "审批",
    hint: "Permission Queue",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M12 3 5 6v5c0 4.4 2.9 8.1 7 9 4.1-.9 7-4.6 7-9V6l-7-3Z" />
        <path d="m9 12 2 2 4-4" />
      </svg>
    ),
  },
  {
    id: "agent",
    label: "Agent",
    hint: "MCP Workspace",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <rect x="4" y="7" width="16" height="12" rx="3" />
        <path d="M12 3v4M8 12h.01M16 12h.01M8 16h8" />
      </svg>
    ),
  },
  {
    id: "terminal",
    label: "终端",
    hint: "Interactive PTY",
    icon: (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <rect x="3" y="4" width="18" height="16" rx="2" />
        <path d="m7 9 3 3-3 3M13 15h4" />
      </svg>
    ),
  },
];

const PAGE_TITLES: Record<PageId, string> = {
  hosts: "主机",
  tasks: "任务",
  approvals: "审批",
  agent: "Agent",
  terminal: "终端",
};

function App() {
  const [page, setPage] = useState<PageId>("hosts");
  const [appInfo, setAppInfo] = useState<AppInfo | null>(null);
  const [mcpStatus, setMcpStatus] = useState<McpStatus | null>(null);
  const [snapshot, setSnapshot] = useState<HostsSnapshot | null>(null);
  const [hostInfos, setHostInfos] = useState<HostInfo[]>([]);
  const [pending, setPending] = useState<PendingApproval[]>([]);
  const [history, setHistory] = useState<ApprovalRecord[]>([]);
  const [toolCalls, setToolCalls] = useState<AgentToolCall[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let disposed = false;
    let unlistenRequest: (() => void) | undefined;
    let unlistenResolved: (() => void) | undefined;
    let unlistenToolStarted: (() => void) | undefined;
    let unlistenToolFinished: (() => void) | undefined;

    const initialize = async () => {
      try {
        const stopRequest = await listen<PendingApproval>("permission-request", (event) => {
          if (disposed) {
            return;
          }
          setPending((current) =>
            current.some((item) => item.id === event.payload.id)
              ? current
              : [...current, event.payload],
          );
        });
        if (disposed) {
          stopRequest();
          return;
        }
        unlistenRequest = stopRequest;

        const stopResolved = await listen<ApprovalRecord>("approval-resolved", (event) => {
          if (disposed) {
            return;
          }
          setPending((current) => current.filter((item) => item.id !== event.payload.id));
          setHistory((current) =>
            current.some((item) => item.id === event.payload.id)
              ? current
              : [event.payload, ...current].slice(0, 100),
          );
        });
        if (disposed) {
          stopResolved();
          return;
        }
        unlistenResolved = stopResolved;

        const stopToolStarted = await listen<ToolCallStarted>(
          "agent-tool-started",
          (event) => {
            if (disposed) {
              return;
            }
            setToolCalls((current) =>
              [
                { ...event.payload, status: "running" as const },
                ...current,
              ].slice(0, 100),
            );
          },
        );
        if (disposed) {
          stopToolStarted();
          return;
        }
        unlistenToolStarted = stopToolStarted;

        const stopToolFinished = await listen<ToolCallFinished>(
          "agent-tool-finished",
          (event) => {
            if (disposed) {
              return;
            }
            const finished = event.payload;
            setToolCalls((current) => {
              const exists = current.some((call) => call.callId === finished.callId);
              if (!exists) {
                return [
                  {
                    callId: finished.callId,
                    tool: finished.tool,
                    arguments: null,
                    startedAtMs: 0,
                    status: finished.success
                      ? ("success" as const)
                      : ("error" as const),
                    error: finished.error,
                    durationMs: finished.durationMs,
                    taskId: finished.taskId,
                    finishedAtMs: finished.finishedAtMs,
                  },
                  ...current,
                ].slice(0, 100);
              }
              return current.map((call) =>
                call.callId === finished.callId
                  ? {
                      ...call,
                      status: finished.success
                        ? ("success" as const)
                        : ("error" as const),
                      error: finished.error,
                      durationMs: finished.durationMs,
                      taskId: finished.taskId,
                      finishedAtMs: finished.finishedAtMs,
                    }
                  : call,
              );
            });
          },
        );
        if (disposed) {
          stopToolFinished();
          return;
        }
        unlistenToolFinished = stopToolFinished;

        const [info, mcp, hosts, infos, approvals, approvalLog] = await Promise.all([
          api.appInfo(),
          api.mcpStatus(),
          api.hostsSnapshot(),
          api.listHostInfos(),
          api.pendingApprovals(),
          api.approvalHistory(),
        ]);
        if (disposed) {
          return;
        }
        setAppInfo(info);
        setMcpStatus(mcp);
        setSnapshot(hosts);
        setHostInfos(infos);
        setPending((current) => {
          const merged = [...current];
          for (const item of approvals) {
            if (!merged.some((candidate) => candidate.id === item.id)) {
              merged.push(item);
            }
          }
          return merged;
        });
        setHistory((current) => {
          const known = new Set(current.map((item) => item.id));
          return [...current, ...approvalLog.filter((item) => !known.has(item.id))].slice(0, 100);
        });
      } catch (reason: unknown) {
        if (!disposed) {
          setError(reason instanceof Error ? reason.message : String(reason));
        }
      } finally {
        if (!disposed) {
          setLoading(false);
        }
      }
    };

    void initialize();
    return () => {
      disposed = true;
      unlistenRequest?.();
      unlistenResolved?.();
      unlistenToolStarted?.();
      unlistenToolFinished?.();
    };
  }, []);

  const refreshHosts = async () => {
    setLoading(true);
    setError(null);
    try {
      const [hosts, infos] = await Promise.all([api.hostsSnapshot(), api.listHostInfos()]);
      setSnapshot(hosts);
      setHostInfos(infos);
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setLoading(false);
    }
  };

  const refreshInfos = async () => {
    setHostInfos(await api.listHostInfos());
  };

  const saveHost = async (entry: HostEntry) => {
    const hosts = await api.saveHost(entry);
    setSnapshot(hosts);
    await refreshInfos();
  };

  const deleteHost = async (id: string) => {
    const hosts = await api.deleteHost(id);
    setSnapshot(hosts);
    await refreshInfos();
  };

  const connectHost = async (id: string) => {
    await api.connectHost(id);
    await refreshInfos();
  };

  const testHost = async (id: string) => {
    await api.testHost(id);
    await refreshInfos();
  };

  const disconnectHost = async (id: string) => {
    await api.disconnectHost(id);
    await refreshInfos();
  };

  const resolveApproval = async (id: string, approved: boolean) => {
    const resolved = await api.resolveApproval(id, approved);
    if (!resolved) {
      throw new Error("审批请求已超时或不存在。");
    }
    setPending((current) => current.filter((item) => item.id !== id));
    setHistory(await api.approvalHistory());
  };

  const rotateMcp = async () => {
    setMcpStatus(await api.rotateMcpToken());
  };

  const restartMcp = async () => {
    setMcpStatus(await api.restartMcp());
  };

  const pendingCount = pending.length;
  const mcpOnline = Boolean(mcpStatus?.endpoint);

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <div className="brand-mark">RA</div>
          <div>
            <div className="brand-name">Remote Agent</div>
            <div className="brand-version">v{appInfo?.version ?? "0.1.0"}</div>
          </div>
        </div>

        <nav className="nav" aria-label="主导航">
          {NAV_ITEMS.map((item) => (
            <button
              key={item.id}
              className={page === item.id ? "nav-item active" : "nav-item"}
              onClick={() => setPage(item.id)}
            >
              <span className="nav-icon">{item.icon}</span>
              <span className="nav-copy">
                <strong>{item.label}</strong>
                <small>{item.hint}</small>
              </span>
              {item.id === "approvals" && pendingCount > 0 ? (
                <span className="nav-badge">{pendingCount}</span>
              ) : null}
            </button>
          ))}
        </nav>

        <div className="sidebar-footer">
          <div className="mcp-indicator">
            <span className={mcpOnline ? "status-dot online" : "status-dot offline"} />
            <span>{mcpOnline ? "MCP 在线" : "MCP 离线"}</span>
          </div>
          <div className="muted small">
            {mcpStatus ? `${mcpStatus.permissionMode} · :${mcpStatus.port}` : "加载中…"}
          </div>
        </div>
      </aside>

      <div className="main-column">
        <header className="topbar">
          <div className="topbar-title">
            <span>Remote Agent</span>
            <span className="topbar-separator">/</span>
            <strong>{PAGE_TITLES[page]}</strong>
          </div>
          <div className="topbar-meta">
            <span className={mcpOnline ? "pill ok" : "pill warn"}>
              {mcpOnline ? "MCP ready" : "MCP unavailable"}
            </span>
            <span className="pill">{pendingCount} 待审批</span>
          </div>
        </header>

        <main className="content">
          {error ? (
            <div className="banner error-banner global-error">
              <span>{error}</span>
              <button className="button small" onClick={() => setError(null)}>
                关闭
              </button>
            </div>
          ) : null}

          {loading && !snapshot ? (
            <div className="loading-state">
              <div className="spinner" />
              <span>正在加载 Remote Core…</span>
            </div>
          ) : null}

          {page === "hosts" ? (
            <HostsPage
              snapshot={snapshot}
              infos={hostInfos}
              loading={loading}
              onRefresh={refreshHosts}
              onSave={saveHost}
              onDelete={deleteHost}
              onConnect={connectHost}
              onDisconnect={disconnectHost}
              onTest={testHost}
            />
          ) : null}

          {page === "tasks" ? <TasksPage hostInfos={hostInfos} /> : null}

          {page === "approvals" ? (
            <ApprovalsPage
              pending={pending}
              history={history}
              onResolve={resolveApproval}
            />
          ) : null}

          {page === "agent" ? (
            <AgentPage
              mcpStatus={mcpStatus}
              toolCalls={toolCalls}
              pending={pending}
              onRotate={rotateMcp}
              onRestart={restartMcp}
              onShowApprovals={() => setPage("approvals")}
            />
          ) : null}

          {page === "terminal" ? (
            <Suspense
              fallback={
                <div className="loading-state">
                  <div className="spinner" />
                  <span>加载终端组件…</span>
                </div>
              }
            >
              <TerminalPage hostInfos={hostInfos} />
            </Suspense>
          ) : null}
        </main>
      </div>
    </div>
  );
}

export default App;
