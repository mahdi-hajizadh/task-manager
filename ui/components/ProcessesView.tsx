import React, { useMemo, useState } from "react";
import { Search, X, ArrowUpDown, Skull, OctagonX } from "lucide-react";
import {
  ProcessEntry,
  SystemSnapshot,
  formatBytes,
  formatDuration,
  formatRateBps,
  usageAccent,
} from "../types";

type SortCol = "pid" | "name" | "cpu" | "memory" | "disk" | "status";

interface ProcessesViewProps {
  snap: SystemSnapshot;
  selectedPid: number | null;
  onSelectPid: (pid: number | null) => void;
  onTerminate: (pid: number) => void;
  onForceKill: (pid: number) => void;
}

export const ProcessesView: React.FC<ProcessesViewProps> = ({
  snap,
  selectedPid,
  onSelectPid,
  onTerminate,
  onForceKill,
}) => {
  const [query, setQuery] = useState("");
  const [sortCol, setSortCol] = useState<SortCol>("cpu");
  const [sortDesc, setSortDesc] = useState(true);
  const [confirmAction, setConfirmAction] = useState<{
    pid: number;
    kind: "term" | "kill";
  } | null>(null);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = snap.processes.filter((p) => {
      if (!q) return true;
      return (
        p.name.toLowerCase().includes(q) ||
        String(p.pid).includes(q) ||
        p.status.toLowerCase().includes(q)
      );
    });
    list.sort((a, b) => {
      let ord = 0;
      switch (sortCol) {
        case "pid":
          ord = a.pid - b.pid;
          break;
        case "name":
          ord = a.name.toLowerCase().localeCompare(b.name.toLowerCase());
          break;
        case "cpu":
          ord = a.cpu_pct - b.cpu_pct;
          break;
        case "memory":
          ord = a.memory_bytes - b.memory_bytes;
          break;
        case "disk":
          ord = a.disk_read_bps + a.disk_write_bps - (b.disk_read_bps + b.disk_write_bps);
          break;
        case "status":
          ord = a.status.localeCompare(b.status);
          break;
      }
      return sortDesc ? -ord : ord;
    });
    return list;
  }, [snap.processes, query, sortCol, sortDesc]);

  const toggleSort = (col: SortCol) => {
    if (sortCol === col) {
      setSortDesc((d) => !d);
    } else {
      setSortCol(col);
      setSortDesc(true);
    }
  };

  const selectedProc: ProcessEntry | undefined =
    selectedPid !== null ? snap.processes.find((p) => p.pid === selectedPid) : undefined;

  return (
    <div className="flex-1 flex flex-col min-h-0 px-5 pb-4 pt-1 gap-3">
      {/* Search Bar */}
      <div className="flex items-center justify-between gap-3">
        <div className="relative flex-1 max-w-sm">
          <Search className="w-3.5 h-3.5 opacity-45 absolute left-3 top-1/2 -translate-y-1/2" />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Filter by name, PID, or status..."
            className="w-full glass-tile rounded-xl pl-8 pr-8 py-1.5 text-xs outline-none focus:border-sky-400/60 transition"
          />
          {query && (
            <button
              onClick={() => setQuery("")}
              className="absolute right-2.5 top-1/2 -translate-y-1/2 opacity-55 hover:opacity-100"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          )}
        </div>
        <div className="text-xs opacity-55 tabular-nums">
          Showing {Math.min(400, filtered.length)} of {filtered.length} (Total:{" "}
          {snap.processes.length})
        </div>
      </div>

      {/* Table */}
      <div className="glass-tile rounded-2xl flex-1 min-h-0 overflow-hidden flex flex-col">
        <div className="overflow-y-auto flex-1">
          <table className="w-full text-left border-collapse">
            <thead className="sticky top-0 z-10 bg-slate-100/95 dark:bg-slate-900/90 backdrop-blur-md text-[11px] uppercase tracking-wider opacity-85 border-b border-slate-900/10 dark:border-white/10">
              <tr>
                {(
                  [
                    ["pid", "PID", "w-20"],
                    ["name", "Process Name", ""],
                    ["cpu", "CPU %", "w-24 text-right"],
                    ["memory", "Memory", "w-28 text-right"],
                    ["disk", "Disk I/O", "w-28 text-right"],
                    ["status", "Status", "w-24 text-right"],
                  ] as [SortCol, string, string][]
                ).map(([col, label, cls]) => (
                  <th key={col} className={`py-2.5 px-3 font-semibold ${cls}`}>
                    <button
                      onClick={() => toggleSort(col)}
                      className={`inline-flex items-center gap-1 hover:text-sky-400 transition ${
                        sortCol === col ? "text-sky-400" : ""
                      }`}
                    >
                      {label}
                      <ArrowUpDown className="w-3 h-3 opacity-60" />
                    </button>
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-900/[0.06] dark:divide-white/[0.045] text-xs">
              {filtered.slice(0, 400).map((p) => {
                const isSelected = p.pid === selectedPid;
                const ioRate = p.disk_read_bps + p.disk_write_bps;
                return (
                  <tr
                    key={p.pid}
                    onClick={() => {
                      onSelectPid(p.pid);
                      setConfirmAction(null);
                    }}
                    className={`cursor-pointer transition-colors ${
                      isSelected
                        ? "bg-sky-500/20"
                        : "hover:bg-slate-900/[0.04] dark:hover:bg-white/[0.05]"
                    }`}
                  >
                    <td className="py-1.5 px-3 font-mono text-[11.5px] opacity-70 tabular-nums">
                      {p.pid}
                    </td>
                    <td className="py-1.5 px-3 font-medium truncate max-w-[280px]">{p.name}</td>
                    <td
                      className="py-1.5 px-3 font-mono text-right font-semibold tabular-nums"
                      style={{
                        color: p.cpu_pct >= 15 ? usageAccent(p.cpu_pct * 1.4) : undefined,
                      }}
                    >
                      {p.cpu_pct.toFixed(1)}%
                    </td>
                    <td className="py-1.5 px-3 font-mono text-right tabular-nums opacity-85">
                      {formatBytes(p.memory_bytes)}
                    </td>
                    <td className="py-1.5 px-3 font-mono text-right tabular-nums opacity-70">
                      {formatRateBps(ioRate)}
                    </td>
                    <td className="py-1.5 px-3 text-right text-[11px] opacity-60">{p.status}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>

      {/* Selected Process Inspector Bar */}
      <div className="glass-tile rounded-2xl px-4 py-3 flex flex-col gap-1.5">
        {selectedProc ? (
          <>
            <div className="flex items-center justify-between gap-3 flex-wrap">
              <div className="flex items-center gap-2.5 min-w-0">
                <span className="text-sm font-semibold truncate">{selectedProc.name}</span>
                <span className="px-2 py-0.5 rounded-md glass-subtle font-mono text-[11px] opacity-80">
                  PID {selectedProc.pid}
                </span>
                <span className="text-xs opacity-65 font-mono tabular-nums">
                  CPU {selectedProc.cpu_pct.toFixed(1)}% · RAM {formatBytes(selectedProc.memory_bytes)} · Uptime{" "}
                  {formatDuration(selectedProc.run_time_secs)}
                </span>
              </div>

              <div className="flex items-center gap-2">
                {confirmAction && confirmAction.pid === selectedProc.pid ? (
                  <>
                    <button
                      onClick={() => setConfirmAction(null)}
                      className="px-3 py-1 rounded-xl text-xs glass-subtle hover:bg-slate-900/10 dark:hover:bg-white/10 transition"
                    >
                      Cancel
                    </button>
                    <button
                      onClick={() => {
                        if (confirmAction.kind === "term") onTerminate(selectedProc.pid);
                        else onForceKill(selectedProc.pid);
                        setConfirmAction(null);
                        onSelectPid(null);
                      }}
                      className={`px-3 py-1 rounded-xl text-xs font-semibold text-white transition ${
                        confirmAction.kind === "term"
                          ? "bg-amber-600 hover:bg-amber-500"
                          : "bg-rose-600 hover:bg-rose-500"
                      }`}
                    >
                      Confirm {confirmAction.kind === "term" ? "SIGTERM" : "SIGKILL"}
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      onClick={() => setConfirmAction({ pid: selectedProc.pid, kind: "term" })}
                      className="px-3 py-1 rounded-xl text-xs font-semibold bg-amber-500/15 hover:bg-amber-500/25 text-amber-700 dark:text-amber-300 border border-amber-500/30 transition flex items-center gap-1"
                    >
                      <OctagonX className="w-3.5 h-3.5" /> End Task
                    </button>
                    <button
                      onClick={() => setConfirmAction({ pid: selectedProc.pid, kind: "kill" })}
                      className="px-3 py-1 rounded-xl text-xs font-semibold bg-rose-500/15 hover:bg-rose-500/25 text-rose-700 dark:text-rose-300 border border-rose-500/30 transition flex items-center gap-1"
                    >
                      <Skull className="w-3.5 h-3.5" /> Force Kill
                    </button>
                  </>
                )}
              </div>
            </div>
            <div className="text-[11px] font-mono opacity-60 truncate">
              Exe: {selectedProc.exe_path} · Total Disk R: {formatBytes(selectedProc.total_disk_read)} / W:{" "}
              {formatBytes(selectedProc.total_disk_write)}
            </div>
            {selectedProc.cmd_line && (
              <div className="text-[10.5px] opacity-45 truncate">
                Cmd: {selectedProc.cmd_line}
              </div>
            )}
          </>
        ) : (
          <div className="text-xs opacity-55">
            Select any process row to inspect executable details, terminate (SIGTERM), or force kill (SIGKILL).
          </div>
        )}
      </div>
    </div>
  );
};
