import React from "react";
import {
  SystemSnapshot,
  formatBytes,
  formatSpeedMbs,
  usageAccent,
  tempAccent,
} from "../types";
import { RingGauge } from "./RingGauge";
import { SparkChart } from "./SparkChart";

interface OverviewViewProps {
  snap: SystemSnapshot;
}

const GPU_COLORS = ["#a78bfa", "#38bdf8", "#f59e0b"];

export const OverviewView: React.FC<OverviewViewProps> = ({ snap }) => {
  const diskPeak =
    Math.max(
      10,
      ...[...snap.history.disk_read_mbs, ...snap.history.disk_write_mbs].filter(
        (v): v is number => v !== null
      )
    ) * 1.2;

  const netPeak =
    Math.max(
      2,
      ...[...snap.history.net_down_mbs, ...snap.history.net_up_mbs].filter(
        (v): v is number => v !== null
      )
    ) * 1.2;

  return (
    <div className="flex-1 overflow-y-auto px-5 pb-6 pt-1 flex flex-col gap-4">
      {/* Hero Summary Strip */}
      <div
        className="grid gap-3"
        style={{
          gridTemplateColumns: `repeat(${Math.min(7, 4 + Math.max(1, snap.gpus.length))}, minmax(0, 1fr))`,
        }}
      >
        <div className="glass-tile rounded-2xl p-3 flex flex-col items-center text-center gap-1.5">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-emerald-400">
            CPU
          </span>
          <RingGauge
            value={snap.cpu_usage_pct}
            label={`${snap.cpu_usage_pct.toFixed(0)}%`}
            sublabel={snap.cpu_temp_c !== null ? `${snap.cpu_temp_c.toFixed(0)}°C` : undefined}
            color={usageAccent(snap.cpu_usage_pct)}
            size={64}
          />
          <span className="text-[10.5px] font-mono opacity-60 tabular-nums">
            {snap.cpu_freq_mhz > 0 ? `${snap.cpu_freq_mhz} MHz` : "—"}
          </span>
        </div>

        {snap.gpus.map((gpu, idx) => {
          const pct =
            gpu.usage_pct ??
            (gpu.clock_mhz && gpu.max_clock_mhz ? (gpu.clock_mhz / gpu.max_clock_mhz) * 100 : 0);
          const col =
            gpu.usage_pct !== null
              ? usageAccent(gpu.usage_pct)
              : gpu.temp_c !== null
                ? tempAccent(gpu.temp_c)
                : GPU_COLORS[idx % GPU_COLORS.length];
          return (
            <div
              key={`${gpu.vendor}-${idx}`}
              className="glass-tile rounded-2xl p-3 flex flex-col items-center text-center gap-1.5"
            >
              <span
                className="text-[11px] font-semibold uppercase tracking-wider truncate max-w-full"
                style={{ color: GPU_COLORS[idx % GPU_COLORS.length] }}
              >
                GPU {idx + 1} · {gpu.vendor}
              </span>
              <RingGauge
                value={pct}
                label={gpu.usage_pct !== null ? `${gpu.usage_pct.toFixed(0)}%` : "N/A"}
                sublabel={
                  gpu.temp_c !== null
                    ? `${gpu.temp_c.toFixed(0)}°C`
                    : gpu.clock_mhz !== null
                      ? `${gpu.clock_mhz}M`
                      : undefined
                }
                color={col}
                size={64}
              />
              <span className="text-[10.5px] font-mono opacity-60 truncate max-w-full">
                {gpu.vram_used_mb !== null && gpu.vram_total_mb !== null
                  ? `${gpu.vram_used_mb}/${gpu.vram_total_mb} MB`
                  : gpu.max_clock_mhz
                    ? `Max ${gpu.max_clock_mhz} MHz`
                    : gpu.vendor}
              </span>
            </div>
          );
        })}

        <div className="glass-tile rounded-2xl p-3 flex flex-col items-center text-center gap-1.5">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-sky-400">
            RAM
          </span>
          <RingGauge
            value={snap.ram_pct}
            label={`${snap.ram_pct.toFixed(0)}%`}
            color={usageAccent(snap.ram_pct)}
            size={64}
          />
          <span className="text-[10.5px] font-mono opacity-60 tabular-nums">
            {formatBytes(snap.ram_used_bytes)} / {formatBytes(snap.ram_total_bytes)}
          </span>
        </div>

        <div className="glass-tile rounded-2xl p-3 flex flex-col items-center text-center gap-1.5">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-amber-400">
            Storage
          </span>
          <RingGauge
            value={snap.root_disk_pct}
            label={`${snap.root_disk_pct.toFixed(0)}%`}
            sublabel={snap.storage_temp_c !== null ? `${snap.storage_temp_c.toFixed(0)}°C` : undefined}
            color={usageAccent(Math.max(snap.root_disk_pct, snap.disk_busy_pct))}
            size={64}
          />
          <span className="text-[10.5px] font-mono opacity-60 tabular-nums">
            Busy {snap.disk_busy_pct.toFixed(0)}%
          </span>
        </div>

        <div className="glass-tile rounded-2xl p-3 flex flex-col items-center text-center gap-1.5">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-teal-400">
            {snap.battery.charge_pct !== null ? "Battery" : "Network"}
          </span>
          <RingGauge
            value={
              snap.battery.charge_pct ??
              Math.min(100, (snap.net_down_mbs + snap.net_up_mbs) * 2)
            }
            label={
              snap.battery.charge_pct !== null
                ? `${snap.battery.charge_pct.toFixed(0)}%`
                : formatSpeedMbs(snap.net_down_mbs + snap.net_up_mbs)
            }
            sublabel={snap.battery.power_w ? `${snap.battery.power_w.toFixed(1)}W` : undefined}
            color={
              snap.battery.charge_pct !== null && snap.battery.charge_pct <= 20
                ? "#fb7185"
                : "#34d399"
            }
            size={64}
          />
          <span className="text-[10.5px] font-mono opacity-60 truncate max-w-full">
            {snap.battery.charge_pct !== null
              ? snap.battery.status
              : `↓${formatSpeedMbs(snap.net_down_mbs)}`}
          </span>
        </div>
      </div>

      {/* Row 1: CPU Usage & CPU Temperature */}
      <div className="grid grid-cols-2 gap-3.5">
        <SparkChart
          title="CPU Utilization"
          subtitle={
            snap.cpu_freq_mhz > 0
              ? `${snap.cpu_model} · ${snap.cpu_freq_mhz} / ${snap.cpu_max_freq_mhz} MHz`
              : snap.cpu_model
          }
          series={[{ name: "CPU", data: snap.history.cpu_pct, color: "#34d399" }]}
          maxVal={100}
          unit="%"
        />
        <SparkChart
          title="CPU Package Temperature"
          subtitle="Direct Linux hwmon thermal sensor"
          series={[{ name: "Temp", data: snap.history.cpu_temp, color: "#fb7185" }]}
          maxVal={105}
          unit="°C"
        />
      </div>

      {/* Dedicated Graph Rows for EVERY GPU (NVIDIA + Intel/AMD) */}
      {snap.gpus.map((gpu, idx) => {
        const hist = snap.history.gpus[idx];
        if (!hist) return null;
        const accent = GPU_COLORS[idx % GPU_COLORS.length];
        const hasVram = gpu.vram_total_mb !== null;
        const hasTemp =
          gpu.temp_c !== null || hist.temp_c.some((v) => v !== null);
        const maxClock = gpu.max_clock_mhz ?? 1500;
        const metaParts = [
          gpu.clock_mhz !== null ? `${gpu.clock_mhz} MHz` : null,
          gpu.power_w !== null ? `${gpu.power_w.toFixed(1)} W` : null,
          gpu.fan_pct !== null ? `Fan ${gpu.fan_pct.toFixed(0)}%` : null,
        ].filter(Boolean);

        return (
          <div key={`gpu-row-${idx}`} className="grid grid-cols-2 gap-3.5">
            <SparkChart
              title={`GPU ${idx + 1} · ${gpu.vendor} Utilization${hasVram ? " & VRAM" : ""}`}
              subtitle={gpu.name}
              series={
                hasVram
                  ? [
                      { name: "GPU", data: hist.usage_pct, color: accent },
                      { name: "VRAM", data: hist.vram_pct, color: "#38bdf8" },
                    ]
                  : [{ name: "GPU", data: hist.usage_pct, color: accent }]
              }
              maxVal={100}
              unit="%"
            />
            {hasTemp ? (
              <SparkChart
                title={`GPU ${idx + 1} · ${gpu.vendor} Temperature`}
                subtitle={metaParts.length > 0 ? metaParts.join(" · ") : gpu.name}
                series={[{ name: "Temp", data: hist.temp_c, color: "#f59e0b" }]}
                maxVal={105}
                unit="°C"
              />
            ) : (
              <SparkChart
                title={`GPU ${idx + 1} · ${gpu.vendor} Core Clock`}
                subtitle={`Max Boost ${maxClock} MHz`}
                series={[{ name: "Clock", data: hist.clock_mhz, color: "#38bdf8" }]}
                maxVal={Math.max(300, maxClock)}
                unit=" MHz"
              />
            )}
          </div>
        );
      })}

      {/* RAM & Disk I/O */}
      <div className="grid grid-cols-2 gap-3.5">
        <SparkChart
          title="Memory & Swap"
          subtitle={`RAM: ${formatBytes(snap.ram_used_bytes)} / ${formatBytes(snap.ram_total_bytes)} · Swap: ${formatBytes(snap.swap_used_bytes)}`}
          series={[{ name: "RAM", data: snap.history.ram_pct, color: "#38bdf8" }]}
          maxVal={100}
          unit="%"
        />
        <SparkChart
          title="Storage / ROM Throughput"
          subtitle={
            snap.storage_temp_c !== null
              ? `Live /proc/diskstats · Drive Temp ${snap.storage_temp_c.toFixed(0)}°C`
              : "Live /proc/diskstats"
          }
          series={[
            { name: "Read", data: snap.history.disk_read_mbs, color: "#34d399" },
            { name: "Write", data: snap.history.disk_write_mbs, color: "#f59e0b" },
          ]}
          maxVal={diskPeak}
          unit=" MB/s"
        />
      </div>

      {/* Disk Busy % & Network */}
      <div className="grid grid-cols-2 gap-3.5">
        <SparkChart
          title="Storage / ROM Active Time"
          subtitle={`Root partition ${snap.root_disk_pct.toFixed(1)}% used`}
          series={[{ name: "Busy", data: snap.history.disk_busy_pct, color: "#fbbf24" }]}
          maxVal={100}
          unit="%"
          height={108}
        />
        <SparkChart
          title="Network Throughput"
          subtitle={`↓ ${formatSpeedMbs(snap.net_down_mbs)} · ↑ ${formatSpeedMbs(snap.net_up_mbs)}`}
          series={[
            { name: "Down", data: snap.history.net_down_mbs, color: "#2dd4bf" },
            { name: "Up", data: snap.history.net_up_mbs, color: "#fb7185" },
          ]}
          maxVal={netPeak}
          unit=" MB/s"
          height={108}
        />
      </div>

      {/* Per-Core CPU Bars */}
      {snap.per_core_usage.length > 0 && (
        <div className="glass-tile rounded-2xl p-4 flex flex-col gap-2.5">
          <div className="flex items-center justify-between">
            <span className="text-[13px] font-semibold">Per-Core CPU Utilization</span>
            <span className="text-[11px] opacity-55">
              {snap.per_core_usage.length} logical threads
            </span>
          </div>
          <div className="grid grid-cols-4 gap-2.5">
            {snap.per_core_usage.map((pct, i) => {
              const col = usageAccent(pct);
              return (
                <div key={i} className="glass-subtle rounded-xl px-2.5 py-2 flex flex-col gap-1">
                  <div className="flex items-center justify-between text-[11px]">
                    <span className="opacity-65">Core {i}</span>
                    <span className="font-mono font-semibold tabular-nums" style={{ color: col }}>
                      {pct.toFixed(1)}%
                    </span>
                  </div>
                  <div className="h-1.5 rounded-full bg-slate-900/10 dark:bg-white/10 overflow-hidden">
                    <div
                      className="h-full rounded-full transition-all duration-300"
                      style={{ width: `${Math.min(100, pct)}%`, backgroundColor: col }}
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
};
