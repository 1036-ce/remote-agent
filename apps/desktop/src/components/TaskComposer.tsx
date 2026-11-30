import { useState, type FormEvent } from "react";
import { api } from "../lib/api";
import { agentLabel, type AgentProvider, type AgentRun, type HostInfo } from "../types";
import { Modal } from "./Modal";
import { open } from "@tauri-apps/plugin-dialog";
import type { ExecutionMode } from "../types";

type Props = {
  hostInfos: HostInfo[];
  onClose: () => void;
  onSubmitted: (run: AgentRun) => void;
};

const MAX_PROMPT_BYTES = 32 * 1024;

export function TaskComposer({ hostInfos, onClose, onSubmitted }: Props) {
  const [prompt, setPrompt] = useState("");
  const [provider, setProvider] = useState<AgentProvider>("claude");
  const [executionMode, setExecutionMode] = useState<ExecutionMode>("remote_only");
  const [workingDirectory, setWorkingDirectory] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);

    const trimmed = prompt.trim();
    if (!trimmed) {
      setError("prompt 不能为空。");
      return;
    }
    if (new TextEncoder().encode(trimmed).length > MAX_PROMPT_BYTES) {
      setError("prompt 超过 32 KiB。");
      return;
    }

    setBusy(true);
    try {
      if (executionMode !== "remote_only" && !workingDirectory.trim()) {
        throw new Error("请选择本机工作目录。");
      }
      const run = await api.submitAgentPrompt(trimmed, provider, executionMode,
        executionMode !== "remote_only" ? workingDirectory : undefined);
      onSubmitted(run);
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  };

  const hostNames = hostInfos.map((host) => host.name || host.id).join("、");
  const chooseDirectory = async () => {
    try {
      const path = await open({ directory: true, multiple: false, title: "选择本机工作目录" });
      if (typeof path === "string") setWorkingDirectory(path);
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  };

  return (
    <Modal title="新建 Agent 任务" onClose={onClose}>
      <form className="host-form task-composer" onSubmit={(event) => void submit(event)}>
        <div className="form-grid">
          <label className="span-2">
            <span>Agent</span>
            <select value={provider} onChange={(event) => {
              setProvider(event.target.value as AgentProvider);
              if (executionMode === "native_full_access") setExecutionMode("native_workspace");
            }} disabled={busy}>
              <option value="claude">Claude Code</option>
              <option value="codex">Codex</option>
            </select>
          </label>
          <label className="span-2">
            <span>任务模式</span>
            <select value={executionMode} onChange={(event) => setExecutionMode(event.target.value as ExecutionMode)} disabled={busy}>
              <option value="remote_only">仅 SSH</option>
              <option value="native_workspace">本机工作区 + SSH</option>
              {provider === "codex" ? <option value="native_full_access">本机完全访问 + SSH（无沙箱）</option> : null}
            </select>
          </label>
          {executionMode !== "remote_only" ? (
            <div className="span-2">
              <label>
                <span>本机工作目录</span>
                <input value={workingDirectory} onChange={(event) => setWorkingDirectory(event.target.value)} disabled={busy} placeholder="输入绝对路径或选择目录" />
              </label>
              <button className="button small" type="button" disabled={busy} onClick={() => void chooseDirectory()}>选择目录</button>
            </div>
          ) : null}
          <label className="span-2">
            <span>给 {agentLabel(provider)} 的 Prompt</span>
            <textarea
              value={prompt}
              onChange={(event) => setPrompt(event.target.value)}
              placeholder={
                hostInfos.length > 0
                  ? `例如：使用 remote_agent 在 ${hostInfos[0].name || hostInfos[0].id} 上执行 uname -a，并用一句话总结系统信息。`
                  : "例如：调用 remote_agent 的 list_hosts，告诉我当前配置了哪些主机。"
              }
              rows={executionMode !== "remote_only" ? 4 : 7}
              autoFocus
              spellCheck={false}
            />
          </label>
        </div>

        <p className="form-hint">
          {agentLabel(provider)} 会根据任务使用{executionMode !== "remote_only" ? "本机原生工具或 remote_agent MCP 工具。" : " remote_agent MCP 工具。"}
          {hostNames ? ` 当前已配置主机：${hostNames}。` : ""}
        </p>

        {executionMode !== "remote_only" ? <p className="form-hint">
          提交即授权本任务读取本机、编辑文件及执行命令。本机工具不进入审批页或 MCP 时间线。
          {executionMode === "native_full_access"
            ? " Codex 不使用沙箱，以当前用户权限直接执行且不逐次审批；可访问工作目录之外的文件和网络。工作目录仅决定命令从哪里执行。"
            : provider === "claude" ? " Claude Bash 的访问范围不限于工作目录。" : " Codex 使用工作区写入沙箱，越权操作直接失败。"}
        </p> : null}
        <p className="form-hint">
          默认 Confirm 模式下，远程修改操作会出现在 <strong>审批</strong> 页面；允许后
          Agent 会继续执行。右侧任务详情显示 Agent 的文本输出，不显示原始工具结果。
        </p>

        {error ? <p className="error form-error">{error}</p> : null}

        <footer className="modal-actions">
          <button className="button" type="button" onClick={onClose} disabled={busy}>
            取消
          </button>
          <button className="button primary" type="submit" disabled={busy}>
            {busy ? "启动中…" : executionMode === "native_full_access" ? "授权完全访问并启动" : executionMode === "native_workspace" ? "授权本机工具并启动" : `提交给 ${agentLabel(provider)}`}
          </button>
        </footer>
      </form>
    </Modal>
  );
}
