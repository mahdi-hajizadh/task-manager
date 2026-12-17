import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";

interface DiskEntry {
  name: string;
  path: string | null;
  bytes: number;
}

interface DiskReport {
  path: string;
  parent: string | null;
  skipped: number;
  entries: DiskEntry[];
}

const buttonClass = "glass-subtle rounded-xl px-3 py-1.5 text-xs font-medium disabled:opacity-50";

function formatBytes(bytes: number) {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let unit = 0;
  while (bytes >= 1024 && unit < units.length - 1) {
    bytes /= 1024;
    unit++;
  }
  return `${bytes.toLocaleString(undefined, { maximumFractionDigits: 1 })} ${units[unit]}`;
}

export function DiskUsage() {
  const [path, setPath] = useState("~");
  const [report, setReport] = useState<DiskReport>();
  const [busy, setBusy] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [message, setMessage] = useState("");

  async function scan(folder: string) {
    setPath(folder);
    setBusy(true);
    setMessage("");
    setReport(undefined);
    try {
      const result = await invoke<DiskReport>("analyze_disk", { path: folder });
      setReport(result);
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBusy(false);
      setCancelling(false);
    }
  }

  async function cancel() {
    setCancelling(true);
    try {
      await invoke("cancel_disk_analysis");
    } catch (error) {
      setMessage(String(error));
      setCancelling(false);
    }
  }

  return (
    <section className="mt-5 border-t border-current/10 pt-4 text-sm">
      <h3 className="font-semibold">Disk Usage</h3>
      <p className="mb-3 text-xs opacity-70">Measure allocated space for a folder. No files are modified.</p>
      <form className="flex flex-wrap gap-2" onSubmit={(event) => {
        event.preventDefault();
        if (!busy && path.trim()) void scan(path);
      }}>
        <input
          aria-label="Folder path"
          className="glass-subtle min-w-40 flex-1 rounded-xl px-3 py-1.5"
          value={path}
          onChange={(event) => setPath(event.target.value)}
          disabled={busy}
          placeholder="Absolute folder path or ~"
        />
        <button className={buttonClass} disabled={busy || !path.trim()}>Analyze</button>
        {busy && <button type="button" className={buttonClass} disabled={cancelling} onClick={cancel}>
          {cancelling ? "Cancelling…" : "Cancel"}
        </button>}
      </form>
      {busy && <p role="status" className="mt-2 text-xs">Scanning folder…</p>}
      {message && <p role="status" className="mt-2 text-xs">{message}</p>}
      {report && (
        <div className="mt-3">
          <div className="flex items-center gap-2">
            {report.parent !== null && <button className={buttonClass} onClick={() => void scan(report.parent!)}>Up</button>}
            <span className="break-all font-mono text-xs">{report.path}</span>
          </div>
          {report.skipped > 0 && <p className="my-2 text-xs opacity-70">
            Skipped {report.skipped} entries (links, other filesystems, or unreadable paths).
          </p>}
          {report.entries.length === 0 && <p className="mt-2 text-xs">No entries to display.</p>}
          <ul className="mt-2 divide-y divide-current/10">
            {report.entries.map((entry, index) => (
              <li key={index} className="flex items-baseline justify-between gap-4 py-1.5">
                {entry.path
                  ? <button className="break-all text-left underline" onClick={() => void scan(entry.path!)}>{entry.name}/</button>
                  : <span className="break-all">{entry.name}</span>}
                <span className="shrink-0 tabular-nums">{formatBytes(entry.bytes)}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  );
}
