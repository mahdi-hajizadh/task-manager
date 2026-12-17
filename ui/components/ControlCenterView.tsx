import React from "react";
import { Cpu, HardDrive, BatteryCharging, Wifi, Monitor, Activity } from "lucide-react";
import {
  SystemSnapshot,
  formatBytes,
  formatSpeedMbs,
  usageAccent,
  tempAccent,
} from "../types";
import { RingGauge } from "./RingGauge";
import { FanSlider } from "./FanSlider";

interface ControlCenterViewProps {
  snap: SystemSnapshot;
  onInspectProcess: (pid: number) => void;
  onSetManualPct: (hwmonPath: string, pwmIndex: number, pwmMax: number, pct: number) => void;
  onSetMode: (hwmonPath: string, pwmIndex: number, mode: number) => void;
  onSetProfileAndMode: (
    hwmonPath: string,
    pwmIndex: number,
    mode: number,
    profilePath: string | null,
    profile: string | null
  ) => void;
  onSetProfileOnly: (path: string, profile: string) => void;
}

export const ControlCenterView: React.FC<ControlCenterViewProps> = ({
  snap,
  onInspectProcess,
  onSetManualPct,
  onSetMode,
  onSetProfileAndMode,
  onSetProfileOnly,
}) => {
  const topProcs = [...snap.processes]
    .sort((a, b) => b.cpu_pct - a.cpu_pct)
    .slice(0, 5);

  const cpuAccent = usageAccent(snap.cpu_usage_pct);
  const ramAccent = usageAccent(snap.ram_pct);
  const diskAccent = usageAccent(Math.max(snap.root_disk_pct, snap.disk_busy_pct));

  return (
    <div className="flex-1 overflow-y-auto px-3.5 pb-4 pt-1 flex flex-col gap-3">
      {/* Row 1: CPU & RAM Ring Tiles */}
      <div className="grid grid-cols-2 gap-3">
        <div className="glass-tile rounded-2xl p-3 flex items-center gap-3">
          <RingGauge
            value={snap.cpu_usage_pct}
            label={`${snap.cpu_usage_pct.toFixed(0)}%`}
            sublabel={snap.cpu_temp_c !== null ? `${snap.cpu_temp_c.toFixed(0)}°C` : undefined}
            color={cpuAccent}
            size={60}
            strokeWidth={5.5}
          />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5 text-xs font-semibold opacity-75">
              <Cpu className="w-3.5 h-3.5 text-emerald-400" />
              <span>CPU</span>
            </div>
            <div className="text-[11px] font-mono tabular-nums opacity-85 mt-0.5">
              {snap.cpu_freq_mhz > 0 ? `${snap.cpu_freq_mhz} MHz` : "Active"}
            </div>
            <div className="text-[10px] opacity-55 truncate mt-0.5">
              {snap.cpu_model}
            </div>
          </div>
        </div>

        <div className="glass-tile rounded-2xl p-3 flex items-center gap-3">
          <RingGauge
            value={snap.ram_pct}
            label={`${snap.ram_pct.toFixed(0)}%`}
            color={ramAccent}
            size={60}
            strokeWidth={5.5}
          />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5 text-xs font-semibold opacity-75">
              <Activity className="w-3.5 h-3.5 text-sky-400" />
              <span>Memory</span>
            </div>
            <div className="text-[11px] font-mono tabular-nums opacity-90 mt-0.5">
              {formatBytes(snap.ram_used_bytes)}
            </div>
            <div className="text-[10px] opacity-55 tabular-nums mt-0.5">
              of {formatBytes(snap.ram_total_bytes)}
            </div>
          </div>
        </div>
      </div>

      {/* Row 2: Dedicated Ring Tiles for BOTH GPUs */}
      {snap.gpus.length > 0 && (
        <div
          className="grid gap-3"
          style={{
            gridTemplateColumns:
              snap.gpus.length >= 2 ? "repeat(2, minmax(0, 1fr))" : "minmax(0, 1fr)",
          }}
        >
          {snap.gpus.map((gpu, idx) => {
            const pct =
              gpu.usage_pct ??
              (gpu.clock_mhz && gpu.max_clock_mhz
                ? (gpu.clock_mhz / gpu.max_clock_mhz) * 100
                : 0);
            const accent =
              gpu.usage_pct !== null
                ? usageAccent(gpu.usage_pct)
                : gpu.temp_c !== null
                  ? tempAccent(gpu.temp_c)
                  : idx === 0
                    ? "#a78bfa"
                    : "#38bdf8";
            const ringLabel =
              gpu.usage_pct !== null
                ? `${gpu.usage_pct.toFixed(0)}%`
                : gpu.clock_mhz !== null
                  ? `${gpu.clock_mhz}`
                  : "N/A";
            const ringSub =
              gpu.temp_c !== null
                ? `${gpu.temp_c.toFixed(0)}°C`
                : gpu.clock_mhz !== null
                  ? "MHz"
                  : undefined;
            const detail =
              gpu.vram_used_mb !== null && gpu.vram_total_mb !== null
                ? `${gpu.vram_used_mb}/${gpu.vram_total_mb} MB`
                : gpu.clock_mhz !== null && gpu.max_clock_mhz !== null
                  ? `${gpu.clock_mhz}/${gpu.max_clock_mhz} MHz`
                  : gpu.power_w !== null
                    ? `${gpu.power_w.toFixed(1)} W`
                    : "Integrated";

            return (
              <div key={`${gpu.vendor}-${idx}`} className="glass-tile rounded-2xl p-3 flex items-center gap-2.5">
                <RingGauge
                  value={pct}
                  label={ringLabel}
                  sublabel={ringSub}
                  color={accent}
                  size={58}
                  strokeWidth={5.5}
                />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1 text-[11.5px] font-semibold opacity-80">
                    <Monitor
                      className="w-3.5 h-3.5 shrink-0"
                      style={{ color: idx === 0 ? "#a78bfa" : "#38bdf8" }}
                    />
                    <span className="truncate">
                      GPU {idx + 1} · {gpu.vendor}
                    </span>
                  </div>
                  <div className="text-[10.5px] font-mono tabular-nums opacity-85 mt-0.5 truncate">
                    {detail}
                  </div>
                  <div className="text-[9.5px] opacity-50 truncate mt-0.5">{gpu.name}</div>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Row 3: Storage / ROM & Battery + Network */}
      <div className="grid grid-cols-2 gap-3">
        <div className="glass-tile rounded-2xl p-3 flex flex-col gap-1.5">
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1.5 text-xs font-semibold opacity-75">
              <HardDrive className="w-3.5 h-3.5 text-amber-400" />
              Storage
            </span>
            <span className="text-xs font-bold font-mono tabular-nums" style={{ color: diskAccent }}>
              {snap.disk_busy_pct.toFixed(0)}% Busy
            </span>
          </div>
          <div className="text-[10.5px] font-mono opacity-80 tabular-nums">
            R: {formatSpeedMbs(snap.disk_read_mbs)} · W: {formatSpeedMbs(snap.disk_write_mbs)}
          </div>
          <div className="flex items-center justify-between text-[10px] opacity-55">
            <span>Disk {snap.root_disk_pct.toFixed(0)}% full</span>
            {snap.storage_temp_c !== null && <span>{snap.storage_temp_c.toFixed(0)}°C</span>}
          </div>
          <div className="h-1.5 rounded-full bg-slate-900/10 dark:bg-white/10 overflow-hidden mt-0.5">
            <div
              className="h-full rounded-full transition-all duration-300"
              style={{
                width: `${Math.min(100, snap.root_disk_pct)}%`,
                backgroundColor: diskAccent,
              }}
            />
          </div>
        </div>

        <div className="glass-tile rounded-2xl p-3 flex flex-col gap-1.5">
          <div className="flex items-center justify-between">
            <span className="flex items-center gap-1.5 text-xs font-semibold opacity-75">
              {snap.battery.charge_pct !== null ? (
                <>
                  <BatteryCharging className="w-3.5 h-3.5 text-emerald-400" />
                  Battery
                </>
              ) : (
                <>
                  <Wifi className="w-3.5 h-3.5 text-sky-400" />
                  Network
                </>
              )}
            </span>
            <span className="text-xs font-bold font-mono tabular-nums text-emerald-400">
              {snap.battery.charge_pct !== null
                ? `${snap.battery.charge_pct.toFixed(0)}%`
                : formatSpeedMbs(snap.net_down_mbs + snap.net_up_mbs)}
            </span>
          </div>
          <div className="text-[10.5px] font-mono opacity-80 tabular-nums truncate">
            ↓ {formatSpeedMbs(snap.net_down_mbs)} · ↑ {formatSpeedMbs(snap.net_up_mbs)}
          </div>
          <div className="text-[10px] opacity-55 truncate">
            {snap.battery.charge_pct !== null
              ? `${snap.battery.status}${snap.battery.power_w ? ` · ${snap.battery.power_w.toFixed(1)}W` : ""}`
              : "Live throughput"}
          </div>
          <div className="h-1.5 rounded-full bg-slate-900/10 dark:bg-white/10 overflow-hidden mt-0.5">
            <div
              className="h-full rounded-full bg-emerald-400 transition-all duration-300"
              style={{
                width: `${Math.min(
                  100,
                  snap.battery.charge_pct ?? (snap.net_down_mbs + snap.net_up_mbs) * 2
                )}%`,
              }}
            />
          </div>
        </div>
      </div>

      {/* Row 4: macOS Thick Pill Fan Speed Slider */}
      <FanSlider
        fan={snap.fans[0]}
        profile={snap.thermal_profiles[0]}
        compact
        onSetManualPct={onSetManualPct}
        onSetMode={onSetMode}
        onSetProfileAndMode={onSetProfileAndMode}
        onSetProfileOnly={onSetProfileOnly}
      />

      {/* Row 5: Top 5 Active Processes */}
      <div className="glass-tile rounded-2xl p-3 flex flex-col gap-1.5">
        <div className="flex items-center justify-between">
          <span className="text-xs font-semibold opacity-80">Top Processes</span>
          <span className="text-[10.5px] opacity-50 tabular-nums">
            {snap.processes.length} active
          </span>
        </div>
        <div className="flex flex-col divide-y divide-slate-900/[0.06] dark:divide-white/[0.06]">
          {topProcs.map((p) => (
            <button
              key={p.pid}
              onClick={() => onInspectProcess(p.pid)}
              className="py-1.5 px-1.5 -mx-1.5 rounded-lg flex items-center justify-between gap-2 text-left hover:bg-slate-900/[0.05] dark:hover:bg-white/[0.07] transition"
            >
              <span className="text-xs truncate flex-1 font-medium">{p.name}</span>
              <span className="text-[11px] font-mono tabular-nums opacity-60">
                {formatBytes(p.memory_bytes)}
              </span>
              <span
                className="text-[11px] font-mono font-semibold tabular-nums w-12 text-right"
                style={{ color: usageAccent(p.cpu_pct * 2) }}
              >
                {p.cpu_pct.toFixed(1)}%
              </span>
            </button>
          ))}
        </div>
      </div>
    </div>
  );
};
