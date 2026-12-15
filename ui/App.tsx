import React, { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import {
  Activity,
  ListTree,
  Thermometer,
  Info,
  Pause,
  Play,
  RefreshCw,
  PanelRightClose,
  Maximize2,
  Sun,
  Moon,
  Sparkles,
  ArrowDownToLine,
} from "lucide-react";
import {
  AppThemeMode,
  MainTab,
  SystemSnapshot,
  ViewMode,
  formatDuration,
} from "./types";
import { ControlCenterView } from "./components/ControlCenterView";
import { OverviewView } from "./components/OverviewView";
import { ProcessesView } from "./components/ProcessesView";
import { SensorsView } from "./components/SensorsView";
import { HardwareView } from "./components/HardwareView";

const TABS: { id: MainTab; label: string; icon: React.ReactNode }[] = [
  { id: "overview", label: "Performance", icon: <Activity className="w-3.5 h-3.5" /> },
  { id: "processes", label: "Processes", icon: <ListTree className="w-3.5 h-3.5" /> },
  { id: "sensors", label: "Temps & Fans", icon: <Thermometer className="w-3.5 h-3.5" /> },
  { id: "hardware", label: "Hardware", icon: <Info className="w-3.5 h-3.5" /> },
];

function loadSavedTheme(): AppThemeMode {
  try {
    const saved = localStorage.getItem("rtm-theme");
    if (saved === "midnight" || saved === "obsidian" || saved === "light") {
      return saved;
    }
  } catch {
    // Ignore storage errors
  }
  return "midnight";
}

export default function App() {
  const [snap, setSnap] = useState<SystemSnapshot | null>(null);
  const [viewMode, setViewMode] = useState<ViewMode>("full");
  const [activeTab, setActiveTab] = useState<MainTab>("overview");
  const [theme, setTheme] = useState<AppThemeMode>(loadSavedTheme);
  const [paused, setPaused] = useState(false);
  const [rateSecs, setRateSecs] = useState(2);
  const [selectedPid, setSelectedPid] = useState<number | null>(null);
  const [ipcNotice, setIpcNotice] = useState<string | null>(null);

  useEffect(() => {
    document.documentElement.classList.toggle("dark", theme !== "light");
    try {
      localStorage.setItem("rtm-theme", theme);
    } catch {
      // Ignore storage errors
    }
  }, [theme]);

  useEffect(() => {
    if (!ipcNotice) return;
    const t = setTimeout(() => setIpcNotice(null), 6000);
    return () => clearTimeout(t);
  }, [ipcNotice]);

  const reportIpcError = (err: unknown) => {
    const msg = typeof err === "string" ? err : err instanceof Error ? err.message : null;
    if (msg) setIpcNotice(msg);
  };

  useEffect(() => {
    let unlistenTelemetry: (() => void) | undefined;
    let unlistenViewMode: (() => void) | undefined;

    (async () => {
      try {
        const initMode = await invoke<string>("get_initial_mode");
        if (initMode === "control-center") {
          setViewMode("control-center");
        } else {
          getCurrentWindow().maximize().catch(() => {});
        }
      } catch {
        // Ignore if previewing outside Tauri
      }

      try {
        const initial = await invoke<SystemSnapshot>("get_snapshot");
        setSnap(initial);
      } catch {
        // Ignore outside Tauri
      }

      try {
        unlistenTelemetry = await listen<SystemSnapshot>("telemetry-update", (event) => {
          setSnap(event.payload);
        });
        unlistenViewMode = await listen<string>("set-view-mode", (event) => {
          setViewMode(event.payload === "control-center" ? "control-center" : "full");
        });
      } catch {
        // Ignore outside Tauri
      }
    })();

    return () => {
      unlistenTelemetry?.();
      unlistenViewMode?.();
    };
  }, []);

  const switchMode = async (mode: ViewMode) => {
    setViewMode(mode);
    try {
      const win = getCurrentWindow();
      if (mode === "control-center") {
        await win.unmaximize();
        await win.setSize(new LogicalSize(430, 720));
        await win.setTitle("Control Center");
      } else {
        await win.setTitle("System Task Manager");
        await win.maximize();
      }
    } catch {
      // Ignore outside Tauri
    }
  };

  const handleTogglePause = async () => {
    const next = !paused;
    setPaused(next);
    await invoke("set_paused", { paused: next }).catch(reportIpcError);
  };

  const handleRateChange = async (secs: number) => {
    setRateSecs(secs);
    await invoke("set_refresh_interval", { secs }).catch(reportIpcError);
  };

  const handleRefreshHw = () => {
    invoke("refresh_hardware").catch(reportIpcError);
  };

  const handleTerminate = (pid: number) => {
    invoke("terminate_process", { pid }).catch(reportIpcError);
  };

  const handleForceKill = (pid: number) => {
    invoke("kill_process", { pid }).catch(reportIpcError);
  };

  const handleSetManualPct = (
    hwmonPath: string,
    pwmIndex: number,
    pwmMax: number,
    pct: number
  ) => {
    invoke("set_fan_manual_pct_cmd", { hwmonPath, pwmIndex, pwmMax, pct }).catch(reportIpcError);
  };

  const handleSetMode = (hwmonPath: string, pwmIndex: number, mode: number) => {
    invoke("set_fan_mode_cmd", { hwmonPath, pwmIndex, mode }).catch(reportIpcError);
  };

  const handleSetProfileAndMode = (
    hwmonPath: string,
    pwmIndex: number,
    mode: number,
    profilePath: string | null,
    profile: string | null
  ) => {
    invoke("set_fan_profile_and_mode_cmd", {
      hwmonPath,
      pwmIndex,
      mode,
      profilePath,
      profile,
    }).catch(reportIpcError);
  };

  const handleSetProfileOnly = (path: string, profile: string) => {
    invoke("set_thermal_profile_cmd", { path, profile }).catch(reportIpcError);
  };

  const handleHideToTray = () => {
    invoke("hide_to_tray").catch(() => {
      win?.hide().catch(() => {});
    });
  };

  const handleQuit = () => {
    invoke("quit_app").catch(() => {
      win?.close().catch(() => {});
    });
  };

  const cycleTheme = () => {
    setTheme((prev) =>
      prev === "midnight" ? "obsidian" : prev === "obsidian" ? "light" : "midnight"
    );
  };

  const themeClass =
    theme === "midnight"
      ? "theme-midnight"
      : theme === "obsidian"
        ? "theme-obsidian"
        : "theme-light";

  const win = (() => {
    try {
      return getCurrentWindow();
    } catch {
      return null;
    }
  })();

  return (
    <div className={`h-screen w-screen flex flex-col overflow-hidden ${themeClass}`}>
      {/* Authentic macOS Traffic-Light Titlebar */}
      <header
        data-tauri-drag-region
        className="h-12 px-4 flex items-center justify-between gap-3 shrink-0 border-b border-slate-900/10 dark:border-white/[0.07]"
      >
        <div className="flex items-center gap-3">
          {/* macOS Traffic Lights */}
          <div className="flex items-center gap-2 group">
            <button
              title="Quit"
              onClick={handleQuit}
              className="w-3 h-3 rounded-full bg-[#ff5f57] hover:brightness-110 transition shadow-sm"
            />
            <button
              title="Minimize"
              onClick={() => win?.minimize().catch(() => {})}
              className="w-3 h-3 rounded-full bg-[#febc2e] hover:brightness-110 transition shadow-sm"
            />
            <button
              title={viewMode === "control-center" ? "Expand Full View" : "Toggle Maximize"}
              onClick={() =>
                viewMode === "control-center"
                  ? switchMode("full")
                  : win?.toggleMaximize().catch(() => {})
              }
              className="w-3 h-3 rounded-full bg-[#28c840] hover:brightness-110 transition shadow-sm"
            />
          </div>

          <div data-tauri-drag-region className="flex items-center gap-2">
            <span className="text-[13px] font-semibold tracking-tight">
              {viewMode === "control-center" ? "Control Center" : "System Monitor"}
            </span>
            {snap && (
              <span className="text-[10.5px] font-mono opacity-45 tabular-nums">
                {snap.last_updated}
              </span>
            )}
          </div>
        </div>

        {/* Center Segmented Tab Switcher (Full View only) */}
        {viewMode === "full" && (
          <nav className="flex items-center gap-1 p-1 rounded-xl glass-subtle">
            {TABS.map((t) => (
              <button
                key={t.id}
                onClick={() => setActiveTab(t.id)}
                className={`px-3 py-1 rounded-lg text-xs font-medium flex items-center gap-1.5 transition ${
                  activeTab === t.id
                    ? "bg-sky-500 text-white shadow-sm"
                    : "opacity-70 hover:opacity-100"
                }`}
              >
                {t.icon}
                <span>{t.label}</span>
              </button>
            ))}
          </nav>
        )}

        {/* Right Controls */}
        <div className="flex items-center gap-1.5">
          {viewMode === "full" && (
            <div className="flex items-center rounded-lg glass-subtle p-0.5 text-[11px]">
              {[1, 2, 5].map((s) => (
                <button
                  key={s}
                  onClick={() => handleRateChange(s)}
                  className={`px-2 py-0.5 rounded-md font-mono transition ${
                    rateSecs === s
                      ? "bg-slate-900/15 dark:bg-white/15 font-semibold"
                      : "opacity-55 hover:opacity-100"
                  }`}
                >
                  {s}s
                </button>
              ))}
            </div>
          )}

          <button
            onClick={handleTogglePause}
            title={paused ? "Resume Live Updates" : "Pause Live Updates"}
            className="p-1.5 rounded-lg glass-subtle hover:bg-slate-900/10 dark:hover:bg-white/10 transition"
          >
            {paused ? <Play className="w-3.5 h-3.5 text-emerald-500 dark:text-emerald-400" /> : <Pause className="w-3.5 h-3.5" />}
          </button>

          <button
            onClick={handleRefreshHw}
            title="Refresh Hardware Info"
            className="p-1.5 rounded-lg glass-subtle hover:bg-slate-900/10 dark:hover:bg-white/10 transition"
          >
            <RefreshCw className="w-3.5 h-3.5" />
          </button>

          <button
            onClick={cycleTheme}
            title={`Theme: ${theme}`}
            className="p-1.5 rounded-lg glass-subtle hover:bg-slate-900/10 dark:hover:bg-white/10 transition"
          >
            {theme === "light" ? (
              <Sun className="w-3.5 h-3.5 text-amber-500" />
            ) : theme === "obsidian" ? (
              <Sparkles className="w-3.5 h-3.5 text-sky-400" />
            ) : (
              <Moon className="w-3.5 h-3.5 text-indigo-300" />
            )}
          </button>

          <button
            onClick={handleHideToTray}
            title="Hide to System Tray"
            className="p-1.5 rounded-lg glass-subtle hover:bg-slate-900/10 dark:hover:bg-white/10 transition"
          >
            <ArrowDownToLine className="w-3.5 h-3.5" />
          </button>

          <button
            onClick={() =>
              switchMode(viewMode === "control-center" ? "full" : "control-center")
            }
            title={
              viewMode === "control-center"
                ? "Switch to Full Task Manager"
                : "Switch to macOS Control Center"
            }
            className="px-2.5 py-1 rounded-lg bg-sky-500/15 hover:bg-sky-500/25 text-sky-700 dark:text-sky-300 border border-sky-500/30 text-xs font-semibold flex items-center gap-1 transition"
          >
            {viewMode === "control-center" ? (
              <>
                <Maximize2 className="w-3 h-3" /> Full
              </>
            ) : (
              <>
                <PanelRightClose className="w-3 h-3" /> Control Center
              </>
            )}
          </button>
        </div>
      </header>

      {/* Main Content */}
      {!snap ? (
        <div className="flex-1 flex items-center justify-center text-sm opacity-60">
          Initializing Linux hardware telemetry...
        </div>
      ) : viewMode === "control-center" ? (
        <ControlCenterView
          snap={snap}
          onInspectProcess={(pid) => {
            setSelectedPid(pid);
            setActiveTab("processes");
            switchMode("full");
          }}
          onSetManualPct={handleSetManualPct}
          onSetMode={handleSetMode}
          onSetProfileAndMode={handleSetProfileAndMode}
          onSetProfileOnly={handleSetProfileOnly}
        />
      ) : (
        <>
          {activeTab === "overview" && <OverviewView snap={snap} />}
          {activeTab === "processes" && (
            <ProcessesView
              snap={snap}
              selectedPid={selectedPid}
              onSelectPid={setSelectedPid}
              onTerminate={handleTerminate}
              onForceKill={handleForceKill}
            />
          )}
          {activeTab === "sensors" && (
            <SensorsView
              snap={snap}
              onSetManualPct={handleSetManualPct}
              onSetMode={handleSetMode}
              onSetProfileAndMode={handleSetProfileAndMode}
              onSetProfileOnly={handleSetProfileOnly}
            />
          )}
          {activeTab === "hardware" && <HardwareView texts={snap.hardware_texts} />}
        </>
      )}

      {/* Sleek Status Footer */}
      {snap && (
        <footer className="h-8 px-4 border-t border-slate-900/10 dark:border-white/[0.06] flex items-center justify-between text-[11px] opacity-70 shrink-0">
          <div className="truncate max-w-[60%]">
            {ipcNotice ? (
              <span className="text-rose-600 dark:text-rose-400 font-medium">{ipcNotice}</span>
            ) : snap.last_action_msg ? (
              <span className="text-sky-600 dark:text-sky-400 font-medium">{snap.last_action_msg}</span>
            ) : (
              <span>
                {snap.gpus.length} GPU{snap.gpus.length === 1 ? "" : "s"} · {snap.sensors.length}{" "}
                sensors · {snap.fans.length} fan{snap.fans.length === 1 ? "" : "s"}
              </span>
            )}
          </div>
          <div className="font-mono tabular-nums flex items-center gap-3 shrink-0">
            <span>Procs: {snap.processes.length}</span>
            <span>Uptime: {formatDuration(snap.uptime_secs)}</span>
            {paused && <span className="text-amber-600 dark:text-amber-400 font-semibold">PAUSED</span>}
          </div>
        </footer>
      )}
    </div>
  );
}
