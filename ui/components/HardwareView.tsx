import React, { useState } from "react";
import { Copy, Check } from "lucide-react";
import { HardwareTexts } from "../types";
import { DiskUsage } from "./DiskUsage";

type SubTab = keyof HardwareTexts;

const SUBTABS: { id: SubTab; label: string }[] = [
  { id: "os_text", label: "OS" },
  { id: "cpu_text", label: "CPU" },
  { id: "ram_text", label: "RAM" },
  { id: "gpu_text", label: "GPU" },
  { id: "disk_text", label: "Disk / ROM" },
  { id: "network_text", label: "Network" },
  { id: "battery_text", label: "Battery" },
  { id: "users_text", label: "Users" },
];

interface HardwareViewProps {
  texts: HardwareTexts;
}

export const HardwareView: React.FC<HardwareViewProps> = ({ texts }) => {
  const [sub, setSub] = useState<SubTab>("os_text");
  const [copied, setCopied] = useState(false);

  const content = texts[sub] || "Collecting hardware details...";

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(content);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Clipboard unavailable
    }
  };

  return (
    <div className="flex-1 flex flex-col min-h-0 px-5 pb-5 pt-1 gap-3">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-1.5 flex-wrap">
          {SUBTABS.map((t) => (
            <button
              key={t.id}
              onClick={() => setSub(t.id)}
              className={`px-3 py-1.5 rounded-xl text-xs font-medium transition ${
                sub === t.id
                  ? "bg-sky-500 text-white shadow-md shadow-sky-500/25"
                  : "glass-subtle opacity-70 hover:opacity-100"
              }`}
            >
              {t.label}
            </button>
          ))}
        </div>

        <button
          onClick={handleCopy}
          className="px-3 py-1.5 rounded-xl text-xs font-medium glass-subtle hover:bg-slate-900/10 dark:hover:bg-white/10 transition flex items-center gap-1.5"
        >
          {copied ? (
            <>
              <Check className="w-3.5 h-3.5 text-emerald-400" /> Copied
            </>
          ) : (
            <>
              <Copy className="w-3.5 h-3.5" /> Copy Report
            </>
          )}
        </button>
      </div>

      <div className="glass-tile rounded-2xl flex-1 min-h-0 overflow-y-auto p-4">
        <pre className="font-mono text-xs leading-relaxed whitespace-pre-wrap select-text opacity-90">
          {content}
        </pre>
        {sub === "disk_text" && <DiskUsage />}
      </div>
    </div>
  );
};
