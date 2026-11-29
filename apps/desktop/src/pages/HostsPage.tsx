import { useState } from "react";
import { HostEditor } from "../components/HostEditor";
import { Modal } from "../components/Modal";
import { ConnectionBadge } from "../components/StatusBadge";
import type { HostEntry, HostInfo, HostsSnapshot } from "../types";

type Props = {
  snapshot: HostsSnapshot | null;
  infos: HostInfo[];
  loading: boolean;
  onRefresh: () => Promise<void>;
  onSave: (entry: HostEntry) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
  onConnect: (id: string) => Promise<void>;
  onDisconnect: (id: string) => Promise<void>;
  onTest: (id: string) => Promise<void>;
};

export function HostsPage({
  snapshot,
  infos,
  loading,
  onRefresh,
  onSave,
  onDelete,
  onConnect,
  onDisconnect,
  onTest,
}: Props) {
  const [editing, setEditing] = useState<HostEntry | null | "new">(null);
  const [deleting, setDeleting] = useState<HostEntry | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const infoById = new Map(infos.map((info) => [info.id, info]));

  const run = async (id: string, action: () => Promise<void>) => {
    setBusyId(id);
    setError(null);
    try {
      await action();
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusyId(null);
    }
  };

  const confirmRemove = async () => {
    if (!deleting) {
      return;
    }
    const entry = deleting;
    setDeleting(null);
    await run(entry.id, () => onDelete(entry.id));
  };

  const hosts = snapshot?.hosts ?? [];

  return (
    <section className="page hosts-page">
      <header className="page-header">
        <div>
          <p className="eyebrow">Remote Core · Host Manager</p>
          <h1>主机管理</h1>
          <p className="page-subtitle">
            Host 配置以本地 <code>hosts.json</code> 为唯一来源；保存后立即对 MCP 与 GUI 生效。
          </p>
        </div>
        <div className="page-actions">
          <button className="button" onClick={() => void onRefresh()} disabled={loading}>
            {loading ? "刷新中…" : "刷新状态"}
          </button>
          <button className="button primary" onClick={() => setEditing("new")}>
            添加主机
          </button>
        </div>
      </header>

      {snapshot?.error ? (
        <div className="banner error-banner">
          <div>
            <strong>hosts.json 无法使用</strong>
            <p>{snapshot.error}</p>
            <p className="mono muted">{snapshot.path}</p>
          </div>
          <button className="button" onClick={() => void onRefresh()}>
            重新加载
          </button>
        </div>
      ) : null}

      {error ? <p className="error inline-error">{error}</p> : null}

      <div className="card host-table-card">
        {hosts.length === 0 ? (
          <div className="empty-state">
            <div className="empty-mark">+</div>
            <h2>还没有配置主机</h2>
            <p className="muted">添加一个 SSH 主机，然后测试连接或交给外部 Agent 使用。</p>
            <button className="button primary" onClick={() => setEditing("new")}>
              添加第一台主机
            </button>
          </div>
        ) : (
          <table className="host-table">
            <thead>
              <tr>
                <th>主机</th>
                <th>地址</th>
                <th>认证</th>
                <th>状态</th>
                <th className="align-right">操作</th>
              </tr>
            </thead>
            <tbody>
              {hosts.map((entry) => {
                const info = infoById.get(entry.id);
                const status = info?.status ?? "disconnected";
                const busy = busyId === entry.id;
                const connected = status === "connected";
                return (
                  <tr key={entry.id}>
                    <td>
                      <div className="host-name">{entry.name ?? entry.id}</div>
                      <div className="muted mono">{entry.id}</div>
                    </td>
                    <td>
                      <div className="mono">
                        {entry.username}@{entry.hostname}
                      </div>
                      <div className="muted small">:{entry.port}</div>
                    </td>
                    <td>
                      <span className="tag readonly">
                        {entry.auth.type === "private_key" ? "私钥" : "密码环境变量"}
                      </span>
                      <div className="muted small truncate">
                        {entry.auth.type === "private_key"
                          ? entry.auth.path
                          : `$${entry.auth.var}`}
                      </div>
                    </td>
                    <td>
                      <ConnectionBadge status={status} />
                    </td>
                    <td>
                      <div className="row-actions">
                        <button
                          className="button small"
                          disabled={busy}
                          onClick={() => void run(entry.id, () => onTest(entry.id))}
                        >
                          测试
                        </button>
                        <button
                          className="button small"
                          disabled={busy || status === "connecting" || status === "reconnecting"}
                          onClick={() =>
                            void run(
                              entry.id,
                              connected
                                ? () => onDisconnect(entry.id)
                                : () => onConnect(entry.id),
                            )
                          }
                        >
                          {connected ? "断开" : "连接"}
                        </button>
                        <button
                          className="button small"
                          disabled={busy}
                          onClick={() => setEditing(entry)}
                        >
                          编辑
                        </button>
                        <button
                          className="button small danger"
                          disabled={busy}
                          onClick={() => setDeleting(entry)}
                        >
                          删除
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      <footer className="page-footnote">
        <span className="muted">配置文件：</span>
        <code>{snapshot?.path ?? "加载中…"}</code>
      </footer>

      {editing !== null ? (
        <HostEditor
          key={editing === "new" ? "new" : editing.id}
          entry={editing === "new" ? null : editing}
          onClose={() => setEditing(null)}
          onSave={onSave}
        />
      ) : null}

      {deleting ? (
        <Modal title="删除主机" onClose={() => setDeleting(null)}>
          <div className="confirm-body">
            <p>
              确定删除主机「<strong>{deleting.name ?? deleting.id}</strong>」？
            </p>
            <p className="muted">
              该主机的现有连接会被关闭，正在运行的任务可能失败。此操作会立即写入
              <code> hosts.json</code>。
            </p>
            <div className="modal-actions">
              <button className="button" onClick={() => setDeleting(null)}>
                取消
              </button>
              <button className="button danger" onClick={() => void confirmRemove()}>
                删除主机
              </button>
            </div>
          </div>
        </Modal>
      ) : null}
    </section>
  );
}
