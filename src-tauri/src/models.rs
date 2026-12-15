use std::collections::VecDeque;
use std::time::Duration;

use serde::Serialize;

pub const HISTORY_LEN: usize = 60;

// ---------------------------------------------------------------------------
// Rolling history buffers for live charts
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct GpuHistory {
    pub usage_pct: VecDeque<Option<f32>>,
    pub temp_c: VecDeque<Option<f32>>,
    pub vram_pct: VecDeque<Option<f32>>,
    pub clock_mhz: VecDeque<Option<f32>>,
}

impl Default for GpuHistory {
    fn default() -> Self {
        Self {
            usage_pct: VecDeque::with_capacity(HISTORY_LEN),
            temp_c: VecDeque::with_capacity(HISTORY_LEN),
            vram_pct: VecDeque::with_capacity(HISTORY_LEN),
            clock_mhz: VecDeque::with_capacity(HISTORY_LEN),
        }
    }
}

impl GpuHistory {
    pub fn push(&mut self, gpu: &GpuMetrics) {
        MetricHistory::push_capped(&mut self.usage_pct, gpu.usage_pct);
        MetricHistory::push_capped(&mut self.temp_c, gpu.temp_c);
        MetricHistory::push_capped(&mut self.vram_pct, gpu.vram_pct());
        MetricHistory::push_capped(&mut self.clock_mhz, gpu.clock_mhz.map(|c| c as f32));
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MetricHistory {
    pub cpu_pct: VecDeque<Option<f32>>,
    pub cpu_temp: VecDeque<Option<f32>>,
    pub gpus: Vec<GpuHistory>,
    pub ram_pct: VecDeque<Option<f32>>,
    pub disk_busy_pct: VecDeque<Option<f32>>,
    pub disk_read_mbs: VecDeque<Option<f32>>,
    pub disk_write_mbs: VecDeque<Option<f32>>,
    pub net_down_mbs: VecDeque<Option<f32>>,
    pub net_up_mbs: VecDeque<Option<f32>>,
}

impl Default for MetricHistory {
    fn default() -> Self {
        Self {
            cpu_pct: VecDeque::with_capacity(HISTORY_LEN),
            cpu_temp: VecDeque::with_capacity(HISTORY_LEN),
            gpus: Vec::new(),
            ram_pct: VecDeque::with_capacity(HISTORY_LEN),
            disk_busy_pct: VecDeque::with_capacity(HISTORY_LEN),
            disk_read_mbs: VecDeque::with_capacity(HISTORY_LEN),
            disk_write_mbs: VecDeque::with_capacity(HISTORY_LEN),
            net_down_mbs: VecDeque::with_capacity(HISTORY_LEN),
            net_up_mbs: VecDeque::with_capacity(HISTORY_LEN),
        }
    }
}

impl MetricHistory {
    pub(crate) fn push_capped(buf: &mut VecDeque<Option<f32>>, value: Option<f32>) {
        if buf.len() >= HISTORY_LEN {
            buf.pop_front();
        }
        buf.push_back(value);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_sample(
        &mut self,
        cpu_pct: f32,
        cpu_temp: Option<f32>,
        gpus: &[GpuMetrics],
        ram_pct: f32,
        disk_busy_pct: f32,
        disk_read_mbs: f32,
        disk_write_mbs: f32,
        net_down_mbs: f32,
        net_up_mbs: f32,
    ) {
        Self::push_capped(&mut self.cpu_pct, Some(cpu_pct));
        Self::push_capped(&mut self.cpu_temp, cpu_temp);

        if self.gpus.len() < gpus.len() {
            self.gpus.resize_with(gpus.len(), GpuHistory::default);
        }
        for (hist, gpu) in self.gpus.iter_mut().zip(gpus.iter()) {
            hist.push(gpu);
        }

        Self::push_capped(&mut self.ram_pct, Some(ram_pct));
        Self::push_capped(&mut self.disk_busy_pct, Some(disk_busy_pct));
        Self::push_capped(&mut self.disk_read_mbs, Some(disk_read_mbs));
        Self::push_capped(&mut self.disk_write_mbs, Some(disk_write_mbs));
        Self::push_capped(&mut self.net_down_mbs, Some(net_down_mbs));
        Self::push_capped(&mut self.net_up_mbs, Some(net_up_mbs));
    }
}

// ---------------------------------------------------------------------------
// Hardware & live telemetry models
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize)]
pub struct GpuMetrics {
    pub name: String,
    pub vendor: String,
    pub usage_pct: Option<f32>,
    pub temp_c: Option<f32>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    pub fan_pct: Option<f32>,
    pub power_w: Option<f32>,
    pub clock_mhz: Option<u64>,
    pub max_clock_mhz: Option<u64>,
}

impl GpuMetrics {
    pub fn vram_pct(&self) -> Option<f32> {
        match (self.vram_used_mb, self.vram_total_mb) {
            (Some(used), Some(total)) if total > 0 => Some(used as f32 / total as f32 * 100.0),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum SensorCategory {
    Cpu,
    Gpu,
    Storage,
    Motherboard,
    Other,
}

impl SensorCategory {
    pub fn sort_rank(self) -> u8 {
        match self {
            SensorCategory::Cpu => 0,
            SensorCategory::Gpu => 1,
            SensorCategory::Storage => 2,
            SensorCategory::Motherboard => 3,
            SensorCategory::Other => 4,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SensorReading {
    pub label: String,
    pub chip: String,
    pub category: SensorCategory,
    pub temp_c: f32,
    pub max_c: Option<f32>,
    pub critical_c: Option<f32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FanReading {
    pub chip: String,
    pub label: String,
    pub rpm: u32,
    pub hwmon_path: String,
    pub pwm_index: Option<u32>,
    pub pwm_enable: Option<u8>,
    pub pwm_pct: Option<f32>,
    pub has_manual_pwm: bool,
    pub pwm_max: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct ThermalProfile {
    pub name: String,
    pub path: String,
    pub current: String,
    pub choices: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub cpu_pct: f32,
    pub memory_bytes: u64,
    pub disk_read_bps: f32,
    pub disk_write_bps: f32,
    pub total_disk_read: u64,
    pub total_disk_write: u64,
    pub status: String,
    pub exe_path: String,
    pub cmd_line: String,
    pub run_time_secs: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct BatteryHealth {
    pub charge_pct: Option<f64>,
    pub health_pct: Option<f64>,
    pub cycle_count: Option<u64>,
    pub power_w: Option<f64>,
    pub charge_limit_pct: Option<u64>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub status: String,
}

impl Default for BatteryHealth {
    fn default() -> Self {
        Self {
            charge_pct: None,
            health_pct: None,
            cycle_count: None,
            power_w: None,
            charge_limit_pct: None,
            manufacturer: None,
            model: None,
            status: "No battery detected".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RamModule {
    pub slot: String,
    pub capacity: String,
    pub ram_type: String,
    pub speed: String,
    pub manufacturer: String,
    pub part_number: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct StorageDrive {
    pub device: String,
    pub model: String,
    pub drive_type: String,
    pub interface: String,
    pub capacity: String,
    pub temp_c: Option<f32>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct HardwareTexts {
    pub os_text: String,
    pub cpu_text: String,
    pub ram_text: String,
    pub gpu_text: String,
    pub disk_text: String,
    pub network_text: String,
    pub battery_text: String,
    pub users_text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SystemSnapshot {
    pub cpu_model: String,
    pub cpu_usage_pct: f32,
    pub cpu_freq_mhz: u64,
    pub cpu_max_freq_mhz: u64,
    pub cpu_temp_c: Option<f32>,
    pub per_core_usage: Vec<f32>,

    pub gpus: Vec<GpuMetrics>,

    pub ram_used_bytes: u64,
    pub ram_total_bytes: u64,
    pub ram_pct: f32,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,

    pub root_disk_pct: f32,
    pub disk_busy_pct: f32,
    pub disk_read_mbs: f32,
    pub disk_write_mbs: f32,
    pub storage_temp_c: Option<f32>,

    pub net_down_mbs: f32,
    pub net_up_mbs: f32,

    pub battery: BatteryHealth,
    pub sensors: Vec<SensorReading>,
    pub fans: Vec<FanReading>,
    pub thermal_profiles: Vec<ThermalProfile>,
    pub processes: Vec<ProcessEntry>,
    pub history: MetricHistory,
    pub hardware_texts: HardwareTexts,

    pub uptime_secs: u64,
    pub last_updated: String,
    pub last_action_msg: Option<String>,
}

impl Default for SystemSnapshot {
    fn default() -> Self {
        Self {
            cpu_model: "Detecting...".to_string(),
            cpu_usage_pct: 0.0,
            cpu_freq_mhz: 0,
            cpu_max_freq_mhz: 0,
            cpu_temp_c: None,
            per_core_usage: Vec::new(),
            gpus: Vec::new(),
            ram_used_bytes: 0,
            ram_total_bytes: 0,
            ram_pct: 0.0,
            swap_used_bytes: 0,
            swap_total_bytes: 0,
            root_disk_pct: 0.0,
            disk_busy_pct: 0.0,
            disk_read_mbs: 0.0,
            disk_write_mbs: 0.0,
            storage_temp_c: None,
            net_down_mbs: 0.0,
            net_up_mbs: 0.0,
            battery: BatteryHealth::default(),
            sensors: Vec::new(),
            fans: Vec::new(),
            thermal_profiles: Vec::new(),
            processes: Vec::new(),
            history: MetricHistory::default(),
            hardware_texts: HardwareTexts::default(),
            uptime_secs: 0,
            last_updated: "Starting...".to_string(),
            last_action_msg: None,
        }
    }
}

#[derive(Debug)]
pub enum CollectorCommand {
    RefreshStaticHardware,
    TerminateProcess(u32),
    KillProcess(u32),
    SetFanMode {
        hwmon_path: String,
        pwm_index: u32,
        mode: u8,
    },
    SetFanProfileAndMode {
        hwmon_path: String,
        pwm_index: u32,
        mode: u8,
        profile_path: Option<String>,
        profile: Option<String>,
    },
    SetFanManualPct {
        hwmon_path: String,
        pwm_index: u32,
        pwm_max: u32,
        pct: f32,
    },
    SetThermalProfile {
        path: String,
        profile: String,
    },
    FanActionCompleted(String),
    SetInterval(Duration),
    SetPaused(bool),
    SetWindowHidden(bool),
}

// ---------------------------------------------------------------------------
// Formatting helpers (used by hardware text builders)
// ---------------------------------------------------------------------------

pub fn format_size(bytes_val: Option<u64>, suffix: &str) -> String {
    let Some(raw) = bytes_val else {
        return "N/A".to_string();
    };

    let factor = 1024.0_f64;
    let mut val = raw as f64;
    for unit in ["", "K", "M", "G", "T", "P"] {
        if val < factor {
            return format!("{val:.2} {unit}{suffix}");
        }
        val /= factor;
    }
    format!("{val:.2} P{suffix}")
}

pub fn format_speed_mbs(mbs: f32) -> String {
    let mbs = mbs.max(0.0);
    if mbs >= 1024.0 {
        format!("{:.2} GB/s", mbs / 1024.0)
    } else if mbs >= 1.0 {
        format!("{mbs:.2} MB/s")
    } else {
        format!("{:.1} KB/s", mbs * 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_history_tracks_multiple_gpus_and_caps() {
        let mut hist = MetricHistory::default();
        let gpus = vec![
            GpuMetrics {
                name: "RTX 4060".to_string(),
                vendor: "NVIDIA".to_string(),
                usage_pct: Some(42.0),
                temp_c: Some(55.0),
                vram_used_mb: Some(2048),
                vram_total_mb: Some(8192),
                clock_mhz: Some(1800),
                ..Default::default()
            },
            GpuMetrics {
                name: "Intel Iris Xe".to_string(),
                vendor: "Intel".to_string(),
                usage_pct: Some(15.0),
                clock_mhz: Some(450),
                max_clock_mhz: Some(1500),
                ..Default::default()
            },
        ];

        for i in 0..(HISTORY_LEN + 25) {
            hist.push_sample(
                i as f32,
                Some(45.0),
                &gpus,
                50.0,
                10.0,
                1.5,
                0.5,
                2.0,
                0.2,
            );
        }
        assert_eq!(hist.cpu_pct.len(), HISTORY_LEN);
        assert_eq!(hist.gpus.len(), 2);
        assert_eq!(hist.gpus[0].usage_pct.len(), HISTORY_LEN);
        assert_eq!(hist.gpus[1].usage_pct.back(), Some(&Some(15.0)));
        assert_eq!(hist.gpus[1].temp_c.back(), Some(&None));
        assert_eq!(hist.gpus[1].clock_mhz.back(), Some(&Some(450.0)));
    }

    #[test]
    fn format_helpers_work() {
        assert_eq!(format_size(None, "B"), "N/A");
        assert_eq!(format_size(Some(1024 * 1024), "B"), "1.00 MB");
        assert_eq!(format_speed_mbs(0.5), "512.0 KB/s");
        assert_eq!(format_speed_mbs(12.34), "12.34 MB/s");
    }
}
