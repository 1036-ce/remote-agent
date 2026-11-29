import { useState } from "react";
import type { ApprovalRecord, PendingApproval } from "../types";

type Props = {
  pending: PendingApproval[];
  history: ApprovalRecord[];
  onResolve: (id: string, approved: boolean) => Promise<void>;
};

const DECISION_LABELS: Record<ApprovalRecord["decision"], string> = {
  allowed: "已允许",
  denied: "已拒绝",
  expired: "已过期",
  withdrawn: "已撤回",
};

function formatTime(timestamp: number): string {
  return new Date(timestamp).toLocaleString();
}

export function ApprovalsPage({ pending, history, onResolve }: Props) {
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const resolve = async (id: string, approved: boolean) => {
    setBusyId(id);
    setError(null);
    try {
      await onResolve(id, approved);
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <section className="page approvals-page">
      <header className="page-header">
        <div>
          <p className="eyebrow">Permission Gateway</p>
          <h1>审批</h1>
          <p className="page-subtitle">
            Agent 的修改操作会在这里等待确认；未处理请求 5 分钟后自动拒绝。历史记录仅保存在当前进程内。
          </p>
        </div>
        <div className="count-chip">
          <strong>{pending.length}</strong>
          <span>待处理</span>
        </div>
      </header>

      {error ? <p className="error inline-error">{error}</p> : null}

      <section className="card">
        <div className="section-heading">
          <h2>待处理请求</h2>
          <span className="muted small">按到达顺序</span>
        </div>
        {pending.length === 0 ? (
          <p className="muted empty-line">当前没有待审批操作。</p>
        ) : (
          <div className="approval-list">
            {pending.map((item) => (
              <article className="approval-card" key={item.id}>
                <div className="approval-card-head">
                  <div>
                    <div className="approval-tool">{item.request.tool}</div>
                    <p className="approval-summary">{item.request.summary}</p>
                  </div>
                  <span className="tag attention">需要确认</span>
                </div>
                <dl className="approval-meta">
                  <div>
                    <dt>主机</dt>
                    <dd>{item.request.hostId ?? "不适用"}</dd>
                  </div>
                  <div>
                    <dt>类型</dt>
                    <dd>{item.request.readOnly ? "只读" : "修改"}</dd>
                  </div>
                  <div>
                    <dt>到达时间</dt>
                    <dd>{formatTime(item.createdAtMs)}</dd>
                  </div>
                  {item.request.localPaths.length > 0 ? (
                    <div className="span-2">
                      <dt>本地路径</dt>
                      <dd className="mono">{item.request.localPaths.join(", ")}</dd>
                    </div>
                  ) : null}
                  {item.request.remotePaths.length > 0 ? (
                    <div className="span-2">
                      <dt>远程路径</dt>
                      <dd className="mono">{item.request.remotePaths.join(", ")}</dd>
                    </div>
                  ) : null}
                </dl>
                <div className="row-actions end">
                  <button
                    className="button danger"
                    disabled={busyId === item.id}
                    onClick={() => void resolve(item.id, false)}
                  >
                    拒绝
                  </button>
                  <button
                    className="button primary"
                    disabled={busyId === item.id}
                    onClick={() => void resolve(item.id, true)}
                  >
                    {busyId === item.id ? "处理中…" : "允许"}
                  </button>
                </div>
              </article>
            ))}
          </div>
        )}
      </section>

      <section className="card">
        <div className="section-heading">
          <h2>审批历史</h2>
          <span className="muted small">当前进程内最近 100 条</span>
        </div>
        {history.length === 0 ? (
          <p className="muted empty-line">还没有审批记录。</p>
        ) : (
          <div className="table-wrap">
            <table className="data-table">
              <thead>
                <tr>
                  <th>时间</th>
                  <th>工具</th>
                  <th>主机</th>
                  <th>摘要</th>
                  <th>结果</th>
                </tr>
              </thead>
              <tbody>
                {history.map((record) => (
                  <tr key={`${record.id}-${record.resolvedAtMs}`}>
                    <td className="nowrap muted small">{formatTime(record.resolvedAtMs)}</td>
                    <td className="mono">{record.request.tool}</td>
                    <td>{record.request.hostId ?? "—"}</td>
                    <td className="summary-cell">{record.request.summary}</td>
                    <td>
                      <span className={`decision decision-${record.decision}`}>
                        {DECISION_LABELS[record.decision]}
                      </span>
                      {record.reason ? (
                        <div className="muted small">{record.reason}</div>
                      ) : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </section>
  );
}
