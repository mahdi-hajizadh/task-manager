export interface GpuHistory {
  usage_pct: (number | null)[];
  temp_c: (number | null)[];
  vram_pct: (number | null)[];
  clock_mhz: (number | null)[];
}

export interface MetricHistory {
  cpu_pct: (number | null)[];
  cpu_temp: (number | null)[];
  gpus: GpuHistory[];
  ram_pct: (number | null)[];
  disk_busy_pct: (number | null)[];
  disk_read_mbs: (number | null)[];
  disk_write_mbs: (number | null)[];
  net_down_mbs: (number | null)[];
  net_up_mbs: (number | null)[];
}

export interface GpuMetrics {
  name: string;
  vendor: string;
  usage_pct: number | null;
  temp_c: number | null;
  vram_used_mb: number | null;
  vram_total_mb: number | null;
  fan_pct: number | null;
  power_w: number | null;
  clock_mhz: number | null;
  max_clock_mhz: number | null;
}

export type SensorCategory = "Cpu" | "Gpu" | "Storage" | "Motherboard" | "Other";

export interface SensorReading {
  label: string;
  chip: string;
  category: SensorCategory;
  temp_c: number;
  max_c: number | null;
  critical_c: number | null;
}

export interface FanReading {
  chip: string;
  label: string;
  rpm: number;
  hwmon_path: string;
  pwm_index: number | null;
  pwm_enable: number | null;
  pwm_pct: number | null;
  has_manual_pwm: boolean;
  pwm_max: number;
}

export interface ThermalProfile {
  name: string;
  path: string;
  current: string;
  choices: string[];
}

export interface ProcessEntry {
  pid: number;
  name: string;
  cpu_pct: number;
  memory_bytes: number;
  disk_read_bps: number;
  disk_write_bps: number;
  total_disk_read: number;
  total_disk_write: number;
  status: string;
  exe_path: string;
  cmd_line: string;
  run_time_secs: number;
}

export interface BatteryHealth {
  charge_pct: number | null;
  health_pct: number | null;
  cycle_count: number | null;
  power_w: number | null;
  charge_limit_pct: number | null;
  manufacturer: string | null;
  model: string | null;
  status: string;
}

export interface HardwareTexts {
  os_text: string;
  cpu_text: string;
  ram_text: string;
  gpu_text: string;
  disk_text: string;
  network_text: string;
  battery_text: string;
  users_text: string;
}

export interface SystemSnapshot {
  cpu_model: string;
  cpu_usage_pct: number;
  cpu_freq_mhz: number;
  cpu_max_freq_mhz: number;
  cpu_temp_c: number | null;
  per_core_usage: number[];
  gpus: GpuMetrics[];
  ram_used_bytes: number;
  ram_total_bytes: number;
  ram_pct: number;
  swap_used_bytes: number;
  swap_total_bytes: number;
  root_disk_pct: number;
  disk_busy_pct: number;
  disk_read_mbs: number;
  disk_write_mbs: number;
  storage_temp_c: number | null;
  net_down_mbs: number;
  net_up_mbs: number;
  battery: BatteryHealth;
  sensors: SensorReading[];
  fans: FanReading[];
  thermal_profiles: ThermalProfile[];
  processes: ProcessEntry[];
  history: MetricHistory;
  hardware_texts: HardwareTexts;
  uptime_secs: number;
  last_updated: string;
  last_action_msg: string | null;
}

export type AppThemeMode = "midnight" | "obsidian" | "light";
export type ViewMode = "control-center" | "full";
export type MainTab = "overview" | "processes" | "sensors" | "hardware";

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let val = bytes;
  let i = 0;
  while (val >= 1024 && i < units.length - 1) {
    val /= 1024;
    i++;
  }
  return `${val >= 100 || i === 0 ? val.toFixed(0) : val.toFixed(1)} ${units[i]}`;
}

export function formatRateBps(bps: number): string {
  if (!Number.isFinite(bps) || bps <= 1) return "0 B/s";
  if (bps >= 1024 * 1024 * 1024) return `${(bps / (1024 * 1024 * 1024)).toFixed(2)} GB/s`;
  if (bps >= 1024 * 1024) return `${(bps / (1024 * 1024)).toFixed(2)} MB/s`;
  if (bps >= 1024) return `${(bps / 1024).toFixed(1)} KB/s`;
  return `${bps.toFixed(0)} B/s`;
}

export function formatSpeedMbs(mbs: number): string {
  if (!Number.isFinite(mbs) || mbs <= 0) return "0 KB/s";
  if (mbs >= 1024) return `${(mbs / 1024).toFixed(2)} GB/s`;
  if (mbs >= 1) return `${mbs.toFixed(2)} MB/s`;
  return `${(mbs * 1024).toFixed(0)} KB/s`;
}

export function formatDuration(secs: number): string {
  const days = Math.floor(secs / 86400);
  const hours = Math.floor((secs % 86400) / 3600);
  const mins = Math.floor((secs % 3600) / 60);
  const s = Math.floor(secs % 60);
  const pad = (n: number) => String(n).padStart(2, "0");
  return days > 0 ? `${days}d ${pad(hours)}:${pad(mins)}:${pad(s)}` : `${pad(hours)}:${pad(mins)}:${pad(s)}`;
}

export function usageAccent(pct: number): string {
  if (pct >= 85) return "#fb7185";
  if (pct >= 65) return "#fbbf24";
  return "#34d399";
}

export function tempAccent(tempC: number): string {
  if (tempC >= 80) return "#fb7185";
  if (tempC >= 65) return "#fbbf24";
  return "#34d399";
}

export function orderedChoices(choices: string[]): string[] {
  const rank: Record<string, number> = {
    "low-power": 0,
    quiet: 1,
    cool: 2,
    balanced: 3,
    "balanced-performance": 4,
    performance: 5,
  };
  return [...choices].sort((a, b) => (rank[a] ?? 6) - (rank[b] ?? 6));
}

export function stepDisplayLabel(step: string): string {
  switch (step) {
    case "quiet":
      return "Quiet";
    case "low-power":
      return "Low Power";
    case "balanced":
      return "Balanced";
    case "performance":
      return "Performance";
    case "full":
      return "Full 100%";
    case "auto":
      return "Auto";
    default:
      return step;
  }
}

export function stepAccentColor(step: string): string {
  if (step === "full") return "#fb7185";
  if (step === "performance") return "#f59e0b";
  if (step === "balanced") return "#38bdf8";
  return "#34d399";
}
