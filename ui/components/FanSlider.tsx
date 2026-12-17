import React, { useEffect, useState } from "react";
import { Fan, Check, Sparkles } from "lucide-react";
import {
  FanReading,
  ThermalProfile,
  orderedChoices,
  stepAccentColor,
  stepDisplayLabel,
} from "../types";

interface FanSliderProps {
  fan?: FanReading;
  profile?: ThermalProfile;
  compact?: boolean;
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

export const FanSlider: React.FC<FanSliderProps> = ({
  fan,
  profile,
  compact = false,
  onSetManualPct,
  onSetMode,
  onSetProfileAndMode,
  onSetProfileOnly,
}) => {
  const hasManualPwm = Boolean(fan?.has_manual_pwm && fan.pwm_index !== null);
  const steps: { id: string; mode: number; profile: string | null }[] = [];

  if (profile && profile.choices.length > 0) {
    for (const ch of orderedChoices(profile.choices)) {
      steps.push({ id: ch, mode: 2, profile: ch });
    }
  } else if (fan?.pwm_index !== null && fan?.pwm_index !== undefined) {
    steps.push({ id: "auto", mode: 2, profile: null });
  }
  if (fan?.pwm_index !== null && fan?.pwm_index !== undefined) {
    steps.push({ id: "full", mode: 0, profile: null });
  }

  const maxStep = Math.max(0, steps.length - 1);
  const hwStep = (() => {
    if (fan?.pwm_enable === 0) return maxStep;
    if (profile) {
      const idx = steps.findIndex((s) => s.profile === profile.current);
      if (idx >= 0) return idx;
    }
    return 0;
  })();

  const [selectedStep, setSelectedStep] = useState<number>(hwStep);
  const [lastHwStep, setLastHwStep] = useState<number>(hwStep);
  const hwManualPct = fan?.pwm_pct !== null && fan?.pwm_pct !== undefined ? Math.round(fan.pwm_pct) : null;
  const [manualPct, setManualPct] = useState<number>(hwManualPct ?? 50);
  const [lastHwManualPct, setLastHwManualPct] = useState<number | null>(hwManualPct);

  useEffect(() => {
    if (hwStep !== lastHwStep) {
      setSelectedStep(hwStep);
      setLastHwStep(hwStep);
    }
  }, [hwStep, lastHwStep]);

  useEffect(() => {
    if (hwManualPct !== null && hwManualPct !== lastHwManualPct) {
      setManualPct(hwManualPct);
      setLastHwManualPct(hwManualPct);
    }
  }, [hwManualPct, lastHwManualPct]);

  if (!fan && !profile) return null;

  const isReadOnly = !hasManualPwm && steps.length === 0;
  const currentStep = steps[Math.min(selectedStep, maxStep)] ?? {
    id: "auto",
    mode: 2,
    profile: null,
  };
  const accent = isReadOnly
    ? "#38bdf8"
    : hasManualPwm
      ? manualPct >= 85
        ? "#fb7185"
        : manualPct >= 60
          ? "#f59e0b"
          : "#38bdf8"
      : stepAccentColor(currentStep.id);

  const rpmSpinSpeed =
    fan && fan.rpm > 0 ? Math.max(0.28, 2.2 - (fan.rpm / 6000) * 1.9) : 0;

  return (
    <div className="glass-tile rounded-2xl p-3.5 flex flex-col gap-2.5">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <div
            className="w-7 h-7 rounded-xl flex items-center justify-center"
            style={{ backgroundColor: `${accent}22`, color: accent }}
          >
            <Fan
              className="w-4 h-4"
              style={
                rpmSpinSpeed > 0
                  ? { animation: `spin ${rpmSpinSpeed.toFixed(2)}s linear infinite` }
                  : undefined
              }
            />
          </div>
          <div>
            <div className="text-[13px] font-semibold leading-tight">
              {fan ? `${fan.label} · ${fan.chip}` : `Fan Control (${profile?.name})`}
            </div>
            <div className="text-[10.5px] opacity-55">
              {isReadOnly
                ? "RPM Sensor Only (Firmware Controlled)"
                : hasManualPwm
                  ? "Direct PWM 0–100% Control"
                  : "Firmware Thermal Curve & Full Speed"}
            </div>
          </div>
        </div>

        <div className="text-right">
          {fan && (
            <div className="text-sm font-bold font-mono tabular-nums" style={{ color: accent }}>
              {fan.rpm} <span className="text-[10px] font-normal opacity-65">RPM</span>
            </div>
          )}
          <div className="text-[10px] opacity-60">
            {isReadOnly ? (
              <span>Read-only</span>
            ) : (
              <>
                Active:{" "}
                <span className="font-semibold">
                  {hasManualPwm
                    ? fan?.pwm_enable === 0
                      ? "Full 100%"
                      : fan?.pwm_enable === 1
                        ? `Manual ${hwManualPct ?? manualPct}%`
                        : "Auto"
                    : stepDisplayLabel(steps[hwStep]?.id ?? "auto")}
                </span>
              </>
            )}
          </div>
        </div>
      </div>

      {isReadOnly ? null : hasManualPwm && fan && fan.pwm_index !== null ? (
        <div className="flex flex-col gap-2">
          <div className="flex items-center gap-2.5">
            <input
              type="range"
              min={0}
              max={100}
              step={1}
              value={manualPct}
              onChange={(e) => setManualPct(Number(e.target.value))}
              className="apple-slider flex-1"
              style={{ "--slider-fill": accent } as React.CSSProperties}
            />
            <span className="w-11 text-right font-mono text-xs font-semibold tabular-nums">
              {manualPct}%
            </span>
          </div>
          <div className="flex items-center gap-2">
            <button
              onClick={() =>
                onSetManualPct(fan.hwmon_path, fan.pwm_index!, fan.pwm_max, manualPct)
              }
              className="px-3 py-1.5 rounded-xl text-xs font-semibold bg-sky-500 hover:bg-sky-400 text-white transition flex items-center gap-1"
            >
              <Check className="w-3.5 h-3.5" /> Apply {manualPct}%
            </button>
            <button
              onClick={() => onSetMode(fan.hwmon_path, fan.pwm_index!, 2)}
              className="px-3 py-1.5 rounded-xl text-xs font-medium glass-subtle hover:bg-slate-900/10 dark:hover:bg-white/10 transition"
            >
              Auto
            </button>
            <button
              onClick={() => onSetMode(fan.hwmon_path, fan.pwm_index!, 0)}
              className="px-3 py-1.5 rounded-xl text-xs font-medium glass-subtle hover:bg-rose-500/20 text-rose-600 dark:text-rose-400 transition"
            >
              Full 100%
            </button>
          </div>
        </div>
      ) : (
        <div className="flex flex-col gap-2">
          <div className="flex items-center gap-2.5">
            <input
              type="range"
              min={0}
              max={maxStep}
              step={1}
              value={Math.min(selectedStep, maxStep)}
              onChange={(e) => setSelectedStep(Number(e.target.value))}
              className="apple-slider flex-1"
              style={{ "--slider-fill": accent } as React.CSSProperties}
            />
            <button
              disabled={selectedStep === hwStep}
              onClick={() => {
                if (fan && fan.pwm_index !== null) {
                  onSetProfileAndMode(
                    fan.hwmon_path,
                    fan.pwm_index,
                    currentStep.mode,
                    currentStep.profile ? profile?.path ?? null : null,
                    currentStep.profile
                  );
                } else if (profile && currentStep.profile) {
                  onSetProfileOnly(profile.path, currentStep.profile);
                }
              }}
              className={`px-3 py-1.5 rounded-xl text-xs font-semibold transition shrink-0 flex items-center gap-1 ${
                selectedStep !== hwStep
                  ? "bg-sky-500 hover:bg-sky-400 text-white shadow-lg shadow-sky-500/25"
                  : "glass-subtle opacity-45 cursor-not-allowed"
              }`}
            >
              <Sparkles className="w-3 h-3" /> Apply
            </button>
          </div>

          {/* Clickable macOS segmented step pills */}
          <div className="grid gap-1.5" style={{ gridTemplateColumns: `repeat(${steps.length}, minmax(0, 1fr))` }}>
            {steps.map((s, idx) => {
              const isSelected = idx === selectedStep;
              const isActiveHw = idx === hwStep;
              const col = stepAccentColor(s.id);
              return (
                <button
                  key={s.id}
                  onClick={() => setSelectedStep(idx)}
                  className={`py-1 px-1.5 rounded-lg text-[10.5px] font-medium transition truncate border ${
                    isSelected
                      ? "font-semibold"
                      : "glass-subtle opacity-70 hover:opacity-100 border-transparent"
                  }`}
                  style={
                    isSelected
                      ? { backgroundColor: `${col}30`, borderColor: `${col}88`, color: col }
                      : undefined
                  }
                >
                  {isActiveHw ? "● " : ""}
                  {stepDisplayLabel(s.id)}
                </button>
              );
            })}
          </div>

          {!compact && (
            <div className="text-[10.5px] opacity-50 leading-relaxed">
              Changes apply via Linux Polkit (<span className="font-mono">pkexec</span>). On ASUS Vivobook EC firmware, the slider maps to the 4 real hardware speed levels.
            </div>
          )}
        </div>
      )}
    </div>
  );
};
