import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../lib/api";
import { AgentRunBadge } from "../components/StatusBadge";
import { TaskComposer } from "../components/TaskComposer";
import type { AgentRun, HostInfo } from "../types";
import { agentLabel } from "../types";

type Props = {
  hostInfos: HostInfo[];
};

function formatTime(timestamp: number | null): string {
  return timestamp ? new Date(timestamp).toLocaleString() : "—";
}

function sortRuns(runs: AgentRun[]): AgentRun[] {
  return [...runs].sort((left, right) => right.createdAtMs - left.createdAtMs);
}

function upsertRun(runs: AgentRun[], run: AgentRun): AgentRun[] {
  const next = runs.some((item) => item.id === run.id)
    ? runs.map((item) => (item.id === run.id ? run : item))
    : [run, ...runs];
  return sortRuns(next);
}

function promptPreview(prompt: string): string {
  const oneLine = prompt.replace(/\s+/g, " ").trim();
  return oneLine.length > 160 ? `${oneLine.slice(0, 160)}…` : oneLine;
}

export function TasksPage({ hostInfos }: Props) {
  const [runs, setRuns] = useState<AgentRun[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [composerOpen, setComposerOpen] = useState(false);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const outputRef = useRef<HTMLPreElement>(null);

  const selected = runs.find((run) => run.id === selectedId) ?? null;

  const refreshRuns = async () => {
    setLoading(true);
    setError(null);
    try {
      const list = sortRuns(await api.listAgentRuns());
      setRuns(list);
      setSelectedId((current) =>
        current && list.some((run) => run.id === current)
          ? current
          : (list[0]?.id ?? null),
      );
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void refreshRuns();
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    const attach = async () => {
      const stop = await listen<AgentRun>("agent-run-update", (event) => {
        if (disposed) {
          return;
        }
        setRuns((current) => upsertRun(current, event.payload));
      });
      if (disposed) {
        stop();
        return;
      }
      unlisten = stop;
    };

    void attach();
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    const node = outputRef.current;
    if (node) {
      node.scrollTop = node.scrollHeight;
    }
  }, [selected?.id, selected?.output, selected?.status]);

  const cancel = async () => {
    if (!selected) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const run = await api.cancelAgentRun(selected.id);
      setRuns((current) => upsertRun(current, run));
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  };

  const submitted = (run: AgentRun) => {
    setComposerOpen(false);
    setRuns((current) => upsertRun(current, run));
    setSelectedId(run.id);
  };

  return (
    <section className="page tasks-page">
      <header className="page-header">
        <div>
          <p className="eyebrow">Claude Code / Codex · Remote MCP</p>
          <h1>Agent 任务</h1>
          <p className="page-subtitle">
            选择仅 SSH 或本机工作区模式并提交 prompt；右侧显示 Agent
            的输出，而不是底层工具返回值。
          </p>
        </div>
        <div className="page-actions">
          <button
            className="button"
            onClick={() => void refreshRuns()}
            disabled={loading}
          >
            {loading ? "刷新中…" : "刷新"}
          </button>
          <button className="button primary" onClick={() => setComposerOpen(true)}>
            新建任务
          </button>
        </div>
      </header>

      {error ? <p className="error inline-error">{error}</p> : null}

      <div className="task-layout">
        <section className="card task-list-card">
          <div className="section-heading task-list-heading">
            <h2>Prompt 运行</h2>
            <span className="muted small">{runs.length} 条 · 本次会话</span>
          </div>

          {runs.length === 0 && !loading ? (
            <div className="task-list-empty">
              <p className="muted empty-line">
                还没有 Agent 任务。新建一个 prompt，Agent 会调用 remote_agent MCP
                完成它。
              </p>
              <button className="button primary" onClick={() => setComposerOpen(true)}>
                新建第一个任务
              </button>
            </div>
          ) : (
            <div className="task-list">
              {runs.map((run) => (
                <button
                  key={run.id}
                  className={selectedId === run.id ? "task-row active" : "task-row"}
                  onClick={() => setSelectedId(run.id)}
                >
                  <div className="task-row-main">
                    <div className="task-row-top">
                      <span className="task-host">{agentLabel(run.provider)} · {run.id.slice(0, 8)}</span>
                      <AgentRunBadge status={run.status} />
                    </div>
                    <code className="task-command">{promptPreview(run.prompt)}</code>
                    <span className="muted small">{formatTime(run.createdAtMs)}</span>
                  </div>
                </button>
              ))}
            </div>
          )}
        </section>

        <section className="card task-detail-card">
          {!selected ? (
            <div className="task-detail-empty">
              <div className="empty-mark">✦</div>
              <h2>选择一个 Agent 任务</h2>
              <p className="muted">
                右侧会实时显示 Agent 的文本输出；工具调用和审批在 Agent 与审批页面查看。
              </p>
            </div>
          ) : (
            <>
              <header className="task-detail-head">
                <div className="agent-detail-title">
                  <div className="detail-kicker">
                    {agentLabel(selected.provider)} · {selected.id.slice(0, 8)}
                  </div>
                  <div className="agent-prompt">{selected.prompt}</div>
                  <p className="muted small">
                    {selected.executionMode === "native_full_access" ? "本机完全访问 + SSH · 无沙箱 · 已授权" : selected.executionMode === "native_workspace" ? "本机工作区 + SSH · 已授权本机工具" : "仅 SSH"}
                    <br />工作目录：{selected.workingDirectory}
                  </p>
                </div>
                <div className="detail-actions">
                  <AgentRunBadge status={selected.status} />
                  {selected.status === "running" ? (
                    <button
                      className="button danger small"
                      onClick={() => void cancel()}
                      disabled={busy}
                    >
                      {busy ? "停止中…" : "停止任务"}
                    </button>
                  ) : null}
                </div>
              </header>

              <dl className="detail-facts agent-facts">
                <div>
                  <dt>创建</dt>
                  <dd>{formatTime(selected.createdAtMs)}</dd>
                </div>
                <div>
                  <dt>结束</dt>
                  <dd>{formatTime(selected.finishedAtMs)}</dd>
                </div>
                <div>
                  <dt>输出</dt>
                  <dd>{selected.output.length.toLocaleString()} 字符</dd>
                </div>
              </dl>

              {selected.error ? (
                <div className="terminal-block error-block">
                  <span className="terminal-label">error</span>
                  <pre>{selected.error}</pre>
                </div>
              ) : null}

              <div className="terminal-block agent-output">
                <span className="terminal-label">{agentLabel(selected.provider)} 输出</span>
                {selected.output ? (
                  <pre ref={outputRef}>{selected.output}</pre>
                ) : (
                  <p className="agent-output-empty">
                    {selected.status === "running"
                      ? "Agent 正在推理或等待 MCP 工具/审批…"
                      : "(Agent 没有返回文本输出)"}
                  </p>
                )}
              </div>

              <p className="agent-tool-note">
                {selected.executionMode !== "remote_only" ? "本机原生工具不经过应用审批，也不出现在 MCP 时间线中。" : ""}
                MCP 工具调用结果不会直接显示在这里；如需审阅调用过程，请查看
                <strong> Agent </strong>页面的工具时间线和<strong>审批</strong>页面。
              </p>
            </>
          )}
        </section>
      </div>

      {composerOpen ? (
        <TaskComposer
          hostInfos={hostInfos}
          onClose={() => setComposerOpen(false)}
          onSubmitted={submitted}
        />
      ) : null}
    </section>
  );
}
