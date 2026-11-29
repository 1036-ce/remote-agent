import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { api } from "../lib/api";
import type {
  HostInfo,
  TerminalEvent as TerminalEventPayload,
  TerminalEventKind,
} from "../types";

type Props = {
  hostInfos: HostInfo[];
};

type Tab = {
  key: number;
  hostId: string;
  hostName: string;
};

type PaneStatus = "connecting" | "connected" | "closed" | "error";

function TerminalPane({ hostId, active }: { hostId: string; active: boolean }) {
  const containerRef = useRef<HTMLDivElement>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const sessionRef = useRef<string | null>(null);
  const [status, setStatus] = useState<PaneStatus>("connecting");

  useEffect(() => {
    const container = containerRef.current;
    if (!container) {
      return;
    }

    const terminal = new Terminal({
      convertEol: false,
      cursorBlink: true,
      fontFamily:
        'ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, monospace',
      fontSize: 13,
      lineHeight: 1.3,
      scrollback: 5000,
      theme: {
        background: "#070c14",
        foreground: "#d8e4f5",
        cursor: "#6ea8ff",
        selectionBackground: "rgba(110, 168, 255, 0.3)",
        black: "#0a0f18",
        red: "#f97066",
        green: "#47cd89",
        yellow: "#fdb022",
        blue: "#6ea8ff",
        magenta: "#c084fc",
        cyan: "#67e8f9",
        white: "#e2e8f0",
        brightBlack: "#5f7088",
        brightRed: "#fda29b",
        brightGreen: "#75e0a7",
        brightYellow: "#fec84b",
        brightBlue: "#9ec5ff",
        brightMagenta: "#d8b4fe",
        brightCyan: "#a5f3fc",
        brightWhite: "#f8fafc",
      },
    });
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(container);
    terminalRef.current = terminal;
    fitRef.current = fit;
    requestAnimationFrame(() => {
      try {
        fit.fit();
      } catch {
        // The pane may still be hidden during initial layout.
      }
    });

    let disposed = false;
    let unlisten: (() => void) | undefined;
    let buffered: TerminalEventPayload[] = [];

    const writeKind = (event: TerminalEventKind) => {
      switch (event.type) {
        case "data":
        case "extended_data":
          terminal.write(new Uint8Array(event.data));
          break;
        case "exit_status":
          terminal.write(`\r\n\x1b[90m[process exited with code ${event.status}]\x1b[0m\r\n`);
          break;
        case "error":
          terminal.write(`\r\n\x1b[31m[terminal error: ${event.message}]\x1b[0m\r\n`);
          setStatus("error");
          break;
        case "closed":
          terminal.write("\r\n\x1b[90m[connection closed]\x1b[0m\r\n");
          setStatus("closed");
          break;
      }
    };

    const onData = terminal.onData((data) => {
      const sessionId = sessionRef.current;
      if (sessionId) {
        void api.ptyWrite(sessionId, data).catch((reason: unknown) => {
          writeKind({
            type: "error",
            message: reason instanceof Error ? reason.message : String(reason),
          });
        });
      }
    });

    const onResize = terminal.onResize(({ cols, rows }) => {
      const sessionId = sessionRef.current;
      if (sessionId) {
        void api.ptyResize(sessionId, cols, rows).catch(() => undefined);
      }
    });

    const resizeObserver = new ResizeObserver(() => {
      if (container.offsetWidth === 0 || container.offsetHeight === 0) {
        return;
      }
      try {
        fit.fit();
      } catch {
        // Ignore transient layout failures.
      }
    });
    resizeObserver.observe(container);

    const initialize = async () => {
      try {
        const stop = await listen<TerminalEventPayload>("pty-event", (event) => {
          if (disposed) {
            return;
          }
          const payload = event.payload;
          if (!sessionRef.current) {
            buffered.push(payload);
            return;
          }
          if (payload.sessionId === sessionRef.current) {
            writeKind(payload.event);
          }
        });
        if (disposed) {
          stop();
          return;
        }
        unlisten = stop;

        try {
          fit.fit();
        } catch {
          // Use xterm's current dimensions if the pane is hidden.
        }
        const sessionId = await api.openTerminal(
          hostId,
          terminal.cols || 80,
          terminal.rows || 24,
        );
        if (disposed) {
          void api.closeTerminal(sessionId);
          return;
        }
        sessionRef.current = sessionId;
        setStatus("connected");
        for (const payload of buffered) {
          if (payload.sessionId === sessionId) {
            writeKind(payload.event);
          }
        }
        buffered = [];
        terminal.focus();
      } catch (reason: unknown) {
        if (!disposed) {
          setStatus("error");
          writeKind({
            type: "error",
            message: reason instanceof Error ? reason.message : String(reason),
          });
        }
      }
    };

    void initialize();

    return () => {
      disposed = true;
      unlisten?.();
      onData.dispose();
      onResize.dispose();
      resizeObserver.disconnect();
      const sessionId = sessionRef.current;
      if (sessionId) {
        void api.closeTerminal(sessionId);
      }
      terminal.dispose();
    };
  }, [hostId]);

  useEffect(() => {
    if (!active) {
      return;
    }
    const frame = requestAnimationFrame(() => {
      try {
        fitRef.current?.fit();
      } catch {
        // Ignore fit errors while the pane is resizing.
      }
      terminalRef.current?.focus();
    });
    return () => cancelAnimationFrame(frame);
  }, [active]);

  return (
    <div className={active ? "terminal-pane active" : "terminal-pane"}>
      <div className="terminal-xterm" ref={containerRef} />
      <span className={`terminal-state state-${status}`}>
        {status === "connecting"
          ? "连接中"
          : status === "connected"
            ? "已连接"
            : status === "closed"
              ? "已关闭"
              : "错误"}
      </span>
    </div>
  );
}

export function TerminalPage({ hostInfos }: Props) {
  const [selectedHost, setSelectedHost] = useState("");
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [activeKey, setActiveKey] = useState<number | null>(null);
  const nextKey = useRef(1);

  useEffect(() => {
    if (hostInfos.length === 0) {
      setSelectedHost("");
      return;
    }
    if (!hostInfos.some((host) => host.id === selectedHost)) {
      setSelectedHost(hostInfos[0].id);
    }
  }, [hostInfos, selectedHost]);

  const openTab = () => {
    const host = hostInfos.find((candidate) => candidate.id === selectedHost);
    if (!host) {
      return;
    }
    const key = nextKey.current;
    nextKey.current += 1;
    setTabs((current) => [
      ...current,
      { key, hostId: host.id, hostName: host.name },
    ]);
    setActiveKey(key);
  };

  const closeTab = (key: number) => {
    const index = tabs.findIndex((tab) => tab.key === key);
    const next = tabs.filter((tab) => tab.key !== key);
    setTabs(next);
    if (activeKey === key) {
      const fallback = next[Math.max(0, index - 1)] ?? next[0] ?? null;
      setActiveKey(fallback?.key ?? null);
    }
  };

  return (
    <section className="page terminal-page">
      <header className="page-header">
        <div>
          <p className="eyebrow">Interactive PTY · xterm.js</p>
          <h1>终端</h1>
          <p className="page-subtitle">
            通过共享 SSH 连接打开交互式 Shell；每个 Tab 使用独立 PTY Channel，关闭 Tab 会结束对应会话。
          </p>
        </div>
        <div className="page-actions">
          <label className="inline-field">
            <span>主机</span>
            <select
              value={selectedHost}
              onChange={(event) => setSelectedHost(event.target.value)}
              disabled={hostInfos.length === 0}
            >
              {hostInfos.length === 0 ? <option value="">没有主机</option> : null}
              {hostInfos.map((host) => (
                <option key={host.id} value={host.id}>
                  {host.name}
                </option>
              ))}
            </select>
          </label>
          <button
            className="button primary"
            onClick={openTab}
            disabled={hostInfos.length === 0}
          >
            打开终端
          </button>
        </div>
      </header>

      <div className="terminal-workspace card">
        {tabs.length === 0 ? (
          <div className="task-detail-empty terminal-empty">
            <div className="empty-mark">&gt;_</div>
            <h2>没有打开的终端</h2>
            <p className="muted">
              选择主机并点击“打开终端”。终端需要该主机的 SSH 配置可用。
            </p>
            <button
              className="button primary"
              onClick={openTab}
              disabled={hostInfos.length === 0}
            >
              打开第一个终端
            </button>
          </div>
        ) : (
          <>
            <div className="terminal-tabs" role="tablist">
              {tabs.map((tab) => (
                <button
                  key={tab.key}
                  role="tab"
                  aria-selected={activeKey === tab.key}
                  className={
                    activeKey === tab.key ? "terminal-tab active" : "terminal-tab"
                  }
                  onClick={() => setActiveKey(tab.key)}
                >
                  <span>{tab.hostName}</span>
                  <span
                    className="terminal-tab-close"
                    role="button"
                    tabIndex={0}
                    aria-label="关闭终端"
                    onClick={(event) => {
                      event.stopPropagation();
                      closeTab(tab.key);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" || event.key === " ") {
                        event.stopPropagation();
                        closeTab(tab.key);
                      }
                    }}
                  >
                    ×
                  </span>
                </button>
              ))}
            </div>
            <div className="terminal-panes">
              {tabs.map((tab) => (
                <TerminalPane
                  key={tab.key}
                  hostId={tab.hostId}
                  active={activeKey === tab.key}
                />
              ))}
            </div>
          </>
        )}
      </div>
    </section>
  );
}
