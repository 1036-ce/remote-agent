import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { AuthSpec, HostEntry } from "../types";
import { Modal } from "./Modal";

type Props = {
  entry: HostEntry | null;
  onClose: () => void;
  onSave: (entry: HostEntry) => Promise<void>;
};

type AuthType = AuthSpec["type"];

function blankEntry(): HostEntry {
  return {
    id: "",
    name: null,
    hostname: "",
    port: 22,
    username: "",
    auth: { type: "private_key", path: "" },
    host_key: { type: "known_hosts", path: null },
    connect_timeout_secs: 15,
    keepalive_secs: 30,
    keepalive_max: 3,
    inactivity_timeout_secs: null,
  };
}

function optionalNumber(value: string): number | null {
  const trimmed = value.trim();
  if (trimmed.length === 0) {
    return null;
  }
  return Number(trimmed);
}

export function HostEditor({ entry, onClose, onSave }: Props) {
  const initial = entry ?? blankEntry();
  const [form, setForm] = useState<HostEntry>(initial);
  const [authType, setAuthType] = useState<AuthType>(initial.auth.type);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const editing = entry !== null;

  const update = <K extends keyof HostEntry>(key: K, value: HostEntry[K]) => {
    setForm((current) => ({ ...current, [key]: value }));
  };

  const chooseFile = async (title: string, apply: (path: string) => void) => {
    setError(null);
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        title,
      });
      if (typeof selected === "string") {
        apply(selected);
      }
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  };

  const switchAuth = (type: AuthType) => {
    setAuthType(type);
    setForm((current) => ({
      ...current,
      auth:
        type === "private_key"
          ? { type: "private_key", path: "", passphrase_env: null }
          : { type: "password_env", var: "" },
    }));
  };

  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setError(null);

    const id = form.id.trim();
    const hostname = form.hostname.trim();
    const username = form.username.trim();
    if (!id || !hostname || !username) {
      setError("ID、主机名和用户名不能为空。");
      return;
    }
    if (!Number.isInteger(form.port) || form.port < 1 || form.port > 65535) {
      setError("端口必须是 1–65535 的整数。");
      return;
    }
    if (form.auth.type === "private_key" && !form.auth.path.trim()) {
      setError("私钥路径不能为空。");
      return;
    }
    if (form.auth.type === "password_env" && !form.auth.var.trim()) {
      setError("密码环境变量名不能为空。");
      return;
    }

    const normalized: HostEntry = {
      ...form,
      id,
      name: form.name?.trim() ? form.name.trim() : null,
      hostname,
      username,
      auth:
        form.auth.type === "private_key"
          ? {
              type: "private_key",
              path: form.auth.path.trim(),
              passphrase_env: form.auth.passphrase_env?.trim() || null,
            }
          : { type: "password_env", var: form.auth.var.trim() },
      host_key: {
        type: "known_hosts",
        path: form.host_key.path?.trim() || null,
      },
      connect_timeout_secs: optionalNumber(String(form.connect_timeout_secs ?? "")),
      keepalive_secs: optionalNumber(String(form.keepalive_secs ?? "")),
      keepalive_max: optionalNumber(String(form.keepalive_max ?? "")),
      inactivity_timeout_secs: optionalNumber(
        String(form.inactivity_timeout_secs ?? ""),
      ),
    };

    setSaving(true);
    try {
      await onSave(normalized);
      onClose();
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal title={editing ? `编辑主机 ${initial.id}` : "添加主机"} onClose={onClose}>
      <form className="host-form" onSubmit={(event) => void submit(event)}>
        <div className="form-grid">
          <label>
            <span>主机 ID</span>
            <input
              value={form.id}
              disabled={editing}
              placeholder="vps-01"
              onChange={(event) => update("id", event.target.value)}
              autoFocus={!editing}
            />
          </label>
          <label>
            <span>显示名称</span>
            <input
              value={form.name ?? ""}
              placeholder="可选，默认使用 ID"
              onChange={(event) => update("name", event.target.value)}
            />
          </label>
          <label className="span-2">
            <span>主机名 / IP</span>
            <input
              value={form.hostname}
              placeholder="203.0.113.10"
              onChange={(event) => update("hostname", event.target.value)}
            />
          </label>
          <label>
            <span>端口</span>
            <input
              type="number"
              min={1}
              max={65535}
              value={form.port}
              onChange={(event) => update("port", Number(event.target.value))}
            />
          </label>
          <label>
            <span>用户名</span>
            <input
              value={form.username}
              placeholder="deploy"
              onChange={(event) => update("username", event.target.value)}
            />
          </label>

          <label className="span-2">
            <span>认证方式</span>
            <select
              value={authType}
              onChange={(event) => switchAuth(event.target.value as AuthType)}
            >
              <option value="private_key">私钥</option>
              <option value="password_env">密码环境变量</option>
            </select>
          </label>

          {form.auth.type === "private_key" ? (
            <>
              <label className="span-2">
                <span>私钥路径</span>
                <div className="input-with-action">
                  <input
                    value={form.auth.path}
                    placeholder="~/.ssh/id_ed25519"
                    onChange={(event) =>
                      setForm((current) => {
                        if (current.auth.type !== "private_key") {
                          return current;
                        }
                        return {
                          ...current,
                          auth: { ...current.auth, path: event.target.value },
                        };
                      })
                    }
                  />
                  <button
                    className="button small"
                    type="button"
                    onClick={() =>
                      void chooseFile("选择 SSH 私钥", (path) =>
                        setForm((current) =>
                          current.auth.type === "private_key"
                            ? {
                                ...current,
                                auth: { ...current.auth, path },
                              }
                            : current,
                        ),
                      )
                    }
                  >
                    浏览…
                  </button>
                </div>
              </label>
              <label className="span-2">
                <span>私钥口令环境变量（可选）</span>
                <input
                  value={form.auth.passphrase_env ?? ""}
                  placeholder="例如 REMOTE_AGENT_KEY_PASSPHRASE"
                  onChange={(event) =>
                    setForm((current) => {
                      if (current.auth.type !== "private_key") {
                        return current;
                      }
                      return {
                        ...current,
                        auth: {
                          ...current.auth,
                          passphrase_env: event.target.value,
                        },
                      };
                    })
                  }
                />
              </label>
            </>
          ) : (
            <label className="span-2">
              <span>密码环境变量</span>
              <input
                value={form.auth.var}
                placeholder="例如 REMOTE_AGENT_SSH_PASSWORD"
                onChange={(event) =>
                  setForm((current) => ({
                    ...current,
                    auth: { type: "password_env", var: event.target.value },
                  }))
                }
              />
            </label>
          )}

          <label className="span-2">
            <span>known_hosts 路径（可选）</span>
            <div className="input-with-action">
              <input
                value={form.host_key.path ?? ""}
                placeholder="默认 ~/.ssh/known_hosts"
                onChange={(event) =>
                  update("host_key", {
                    type: "known_hosts",
                    path: event.target.value,
                  })
                }
              />
              <button
                className="button small"
                type="button"
                onClick={() =>
                  void chooseFile("选择 known_hosts", (path) =>
                    update("host_key", {
                      type: "known_hosts",
                      path,
                    }),
                  )
                }
              >
                浏览…
              </button>
            </div>
          </label>

          <label>
            <span>连接超时（秒）</span>
            <input
              type="number"
              min={1}
              value={form.connect_timeout_secs ?? ""}
              placeholder="15"
              onChange={(event) =>
                update("connect_timeout_secs", optionalNumber(event.target.value))
              }
            />
          </label>
          <label>
            <span>Keepalive（秒）</span>
            <input
              type="number"
              min={1}
              value={form.keepalive_secs ?? ""}
              placeholder="30"
              onChange={(event) =>
                update("keepalive_secs", optionalNumber(event.target.value))
              }
            />
          </label>
          <label>
            <span>Keepalive 最大失败次数</span>
            <input
              type="number"
              min={1}
              value={form.keepalive_max ?? ""}
              placeholder="3"
              onChange={(event) =>
                update("keepalive_max", optionalNumber(event.target.value))
              }
            />
          </label>
          <label>
            <span>空闲超时（秒，可选）</span>
            <input
              type="number"
              min={1}
              value={form.inactivity_timeout_secs ?? ""}
              placeholder="不设置"
              onChange={(event) =>
                update("inactivity_timeout_secs", optionalNumber(event.target.value))
              }
            />
          </label>
        </div>

        {error ? <p className="error form-error">{error}</p> : null}

        <footer className="modal-actions">
          <button className="button" type="button" onClick={onClose} disabled={saving}>
            取消
          </button>
          <button className="button primary" type="submit" disabled={saving}>
            {saving ? "保存中…" : "保存主机"}
          </button>
        </footer>
      </form>
    </Modal>
  );
}
