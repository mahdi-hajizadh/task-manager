import React, { useState } from "react";
import { Thermometer } from "lucide-react";
import { SensorCategory, SystemSnapshot, tempAccent } from "../types";
import { FanSlider } from "./FanSlider";

interface SensorsViewProps {
  snap: SystemSnapshot;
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

const CATEGORIES: { id: SensorCategory | "All"; label: string }[] = [
  { id: "All", label: "All" },
  { id: "Cpu", label: "CPU" },
  { id: "Gpu", label: "GPU" },
  { id: "Storage", label: "Storage" },
  { id: "Motherboard", label: "Motherboard / Wi-Fi" },
  { id: "Other", label: "Other" },
];

export const SensorsView: React.FC<SensorsViewProps> = ({
  snap,
  onSetManualPct,
  onSetMode,
  onSetProfileAndMode,
  onSetProfileOnly,
}) => {
  const [filter, setFilter] = useState<SensorCategory | "All">("All");

  const sensors = snap.sensors.filter((s) => filter === "All" || s.category === filter);

  return (
    <div className="flex-1 overflow-y-auto px-5 pb-6 pt-1 flex flex-col gap-4">
      {/* Fan Control Section */}
      <div className="flex flex-col gap-2.5">
        <h2 className="text-sm font-semibold tracking-tight opacity-85">
          Fan Speeds & Thermal Control
        </h2>
        {snap.fans.length > 0 ? (
          <div className="grid grid-cols-1 gap-3">
            {snap.fans.map((fan, idx) => (
              <FanSlider
                key={`${fan.hwmon_path}-${idx}`}
                fan={fan}
                profile={idx === 0 ? snap.thermal_profiles[0] : undefined}
                onSetManualPct={onSetManualPct}
                onSetMode={onSetMode}
                onSetProfileAndMode={onSetProfileAndMode}
                onSetProfileOnly={onSetProfileOnly}
              />
            ))}
          </div>
        ) : snap.thermal_profiles.length > 0 ? (
          <FanSlider
            profile={snap.thermal_profiles[0]}
            onSetManualPct={onSetManualPct}
            onSetMode={onSetMode}
            onSetProfileAndMode={onSetProfileAndMode}
            onSetProfileOnly={onSetProfileOnly}
          />
        ) : (
          <div className="glass-tile rounded-2xl p-4 text-xs opacity-60">
            No fan RPM or PWM controllers exposed via /sys/class/hwmon on this system.
          </div>
        )}
      </div>

      {/* Temperature Sensors Section */}
      <div className="flex flex-col gap-3">
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <h2 className="text-sm font-semibold tracking-tight opacity-85 flex items-center gap-1.5">
            <Thermometer className="w-4 h-4 text-rose-400" />
            Temperature Sensors
          </h2>

          <div className="flex items-center gap-1.5 flex-wrap">
            {CATEGORIES.map((cat) => (
              <button
                key={cat.id}
                onClick={() => setFilter(cat.id)}
                className={`px-2.5 py-1 rounded-xl text-xs font-medium transition ${
                  filter === cat.id
                    ? "bg-sky-500 text-white shadow-md shadow-sky-500/25"
                    : "glass-subtle opacity-70 hover:opacity-100"
                }`}
              >
                {cat.label}
              </button>
            ))}
          </div>
        </div>

        {sensors.length === 0 ? (
          <div className="glass-tile rounded-2xl p-4 text-xs opacity-60">
            No temperature sensors detected for this filter.
          </div>
        ) : (
          <div className="grid grid-cols-2 gap-2.5">
            {sensors.map((s, idx) => {
              const col = tempAccent(s.temp_c);
              const pct = Math.max(0, Math.min(100, (s.temp_c / 105) * 100));
              return (
                <div
                  key={`${s.chip}-${s.label}-${idx}`}
                  className="glass-tile rounded-2xl p-3 flex flex-col gap-1.5"
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="min-w-0">
                      <div className="text-xs font-semibold truncate">{s.label}</div>
                      <div className="flex items-center gap-1.5 text-[10px] opacity-55">
                        <span className="font-mono">{s.chip}</span>
                        <span>·</span>
                        <span>{s.category}</span>
                      </div>
                    </div>
                    <div
                      className="text-sm font-bold font-mono tabular-nums shrink-0"
                      style={{ color: col }}
                    >
                      {s.temp_c.toFixed(1)}°C
                    </div>
                  </div>
                  <div className="h-1.5 rounded-full bg-slate-900/10 dark:bg-white/10 overflow-hidden">
                    <div
                      className="h-full rounded-full transition-all duration-300"
                      style={{ width: `${pct}%`, backgroundColor: col }}
                    />
                  </div>
                  {(s.max_c !== null || s.critical_c !== null) && (
                    <div className="text-[10px] font-mono opacity-45 flex justify-between">
                      <span>Max: {s.max_c !== null ? `${s.max_c.toFixed(0)}°C` : "—"}</span>
                      <span>
                        Crit: {s.critical_c !== null ? `${s.critical_c.toFixed(0)}°C` : "—"}
                      </span>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
};
