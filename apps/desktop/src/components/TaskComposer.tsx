import { useState, type FormEvent } from "react";
import { api } from "../lib/api";
import type { AgentRun, HostInfo } from "../types";
import { Modal } from "./Modal";

type Props = {
  hostInfos: HostInfo[];
  onClose: () => void;
  onSubmitted: (run: AgentRun) => void;
};

const MAX_PROMPT_BYTES = 32 * 1024;

export function TaskComposer({ hostInfos, onClose, onSubmitted }: Props) {
  const [prompt, setPrompt] = useState("");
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
      const run = await api.submitAgentPrompt(trimmed);
      onSubmitted(run);
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(false);
    }
  };

  const hostNames = hostInfos.map((host) => host.name || host.id).join("、");

  return (
    <Modal title="新建 Agent 任务" onClose={onClose}>
      <form className="host-form task-composer" onSubmit={(event) => void submit(event)}>
        <div className="form-grid">
          <label className="span-2">
            <span>给 Claude 的 Prompt</span>
            <textarea
              value={prompt}
              onChange={(event) => setPrompt(event.target.value)}
              placeholder={
                hostInfos.length > 0
                  ? `例如：使用 remote_agent 在 ${hostInfos[0].name || hostInfos[0].id} 上执行 uname -a，并用一句话总结系统信息。`
                  : "例如：调用 remote_agent 的 list_hosts，告诉我当前配置了哪些主机。"
              }
              rows={9}
              autoFocus
              spellCheck={false}
            />
          </label>
        </div>

        <p className="form-hint">
          Claude Code 会自行决定调用哪些 remote_agent MCP 工具，不需要在这里选择主机或命令。
          {hostNames ? ` 当前已配置主机：${hostNames}。` : ""}
        </p>
        <p className="form-hint">
          默认 Confirm 模式下，远程修改操作会出现在 <strong>审批</strong> 页面；允许后
          Claude 会继续执行。右侧任务详情显示 Claude 的文本输出，不显示原始工具结果。
        </p>

        {error ? <p className="error form-error">{error}</p> : null}

        <footer className="modal-actions">
          <button className="button" type="button" onClick={onClose} disabled={busy}>
            取消
          </button>
          <button className="button primary" type="submit" disabled={busy}>
            {busy ? "启动中…" : "提交给 Claude"}
          </button>
        </footer>
      </form>
    </Modal>
  );
}
