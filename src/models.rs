use std::collections::VecDeque;
use std::time::Duration;

use eframe::egui::{self, Color32, Rounding, Visuals};

pub const HISTORY_LEN: usize = 60;

// ---------------------------------------------------------------------------
// Rolling history buffers for live charts
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct MetricHistory {
    pub cpu_pct: VecDeque<Option<f32>>,
    pub cpu_temp: VecDeque<Option<f32>>,
    pub gpu_pct: VecDeque<Option<f32>>,
    pub gpu_temp: VecDeque<Option<f32>>,
    pub gpu_vram_pct: VecDeque<Option<f32>>,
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
            gpu_pct: VecDeque::with_capacity(HISTORY_LEN),
            gpu_temp: VecDeque::with_capacity(HISTORY_LEN),
            gpu_vram_pct: VecDeque::with_capacity(HISTORY_LEN),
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
    fn push_capped(buf: &mut VecDeque<Option<f32>>, value: Option<f32>) {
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
        gpu_pct: Option<f32>,
        gpu_temp: Option<f32>,
        gpu_vram_pct: Option<f32>,
        ram_pct: f32,
        disk_busy_pct: f32,
        disk_read_mbs: f32,
        disk_write_mbs: f32,
        net_down_mbs: f32,
        net_up_mbs: f32,
    ) {
        Self::push_capped(&mut self.cpu_pct, Some(cpu_pct));
        Self::push_capped(&mut self.cpu_temp, cpu_temp);
        Self::push_capped(&mut self.gpu_pct, gpu_pct);
        Self::push_capped(&mut self.gpu_temp, gpu_temp);
        Self::push_capped(&mut self.gpu_vram_pct, gpu_vram_pct);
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

#[derive(Clone, Debug, Default)]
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
}

impl GpuMetrics {
    pub fn vram_pct(&self) -> Option<f32> {
        match (self.vram_used_mb, self.vram_total_mb) {
            (Some(used), Some(total)) if total > 0 => Some(used as f32 / total as f32 * 100.0),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorCategory {
    Cpu,
    Gpu,
    Storage,
    Motherboard,
    Other,
}

impl SensorCategory {
    pub fn label(self) -> &'static str {
        match self {
            SensorCategory::Cpu => "CPU",
            SensorCategory::Gpu => "GPU",
            SensorCategory::Storage => "Storage",
            SensorCategory::Motherboard => "Motherboard / Wi-Fi",
            SensorCategory::Other => "Other",
        }
    }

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

#[derive(Clone, Debug)]
pub struct SensorReading {
    pub label: String,
    pub chip: String,
    pub category: SensorCategory,
    pub temp_c: f32,
    pub max_c: Option<f32>,
    pub critical_c: Option<f32>,
}

#[derive(Clone, Debug)]
pub struct FanReading {
    pub chip: String,
    pub label: String,
    pub rpm: u32,
}

#[derive(Clone, Debug)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    /// CPU usage normalized across all logical cores (0–100%).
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

impl ProcessEntry {
    pub fn disk_io_bps(&self) -> f32 {
        self.disk_read_bps + self.disk_write_bps
    }
}

#[derive(Clone, Debug)]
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

#[derive(Clone, Debug)]
pub struct RamModule {
    pub slot: String,
    pub capacity: String,
    pub ram_type: String,
    pub speed: String,
    pub manufacturer: String,
    pub part_number: String,
}

#[derive(Clone, Debug)]
pub struct StorageDrive {
    pub device: String,
    pub model: String,
    pub drive_type: String,
    pub interface: String,
    pub capacity: String,
    pub temp_c: Option<f32>,
}

#[derive(Clone, Debug, Default)]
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

/// Complete snapshot produced by the background collector thread.
#[derive(Clone, Debug)]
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
            processes: Vec::new(),
            history: MetricHistory::default(),
            hardware_texts: HardwareTexts::default(),
            uptime_secs: 0,
            last_updated: "Starting...".to_string(),
            last_action_msg: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Collector commands (UI -> Background thread)
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum CollectorCommand {
    RefreshStaticHardware,
    TerminateProcess(u32),
    KillProcess(u32),
    SetInterval(Duration),
    SetPaused(bool),
    Shutdown,
}

// ---------------------------------------------------------------------------
// UI enums
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppTheme {
    Darkly,
    Flatly,
    Cyborg,
    Superhero,
    Cosmo,
    Solar,
}

impl AppTheme {
    pub const ALL: [AppTheme; 6] = [
        AppTheme::Darkly,
        AppTheme::Flatly,
        AppTheme::Cyborg,
        AppTheme::Superhero,
        AppTheme::Cosmo,
        AppTheme::Solar,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AppTheme::Darkly => "darkly",
            AppTheme::Flatly => "flatly",
            AppTheme::Cyborg => "cyborg",
            AppTheme::Superhero => "superhero",
            AppTheme::Cosmo => "cosmo",
            AppTheme::Solar => "solar",
        }
    }

    pub fn apply(self, ctx: &egui::Context) {
        let mut visuals = match self {
            AppTheme::Darkly => {
                let mut v = Visuals::dark();
                v.panel_fill = Color32::from_rgb(30, 32, 36);
                v.window_fill = Color32::from_rgb(30, 32, 36);
                v.extreme_bg_color = Color32::from_rgb(20, 22, 26);
                v.selection.bg_fill = Color32::from_rgb(55, 90, 127);
                v
            }
            AppTheme::Flatly => {
                let mut v = Visuals::light();
                v.panel_fill = Color32::from_rgb(248, 249, 250);
                v.window_fill = Color32::from_rgb(255, 255, 255);
                v.selection.bg_fill = Color32::from_rgb(44, 62, 80);
                v
            }
            AppTheme::Cyborg => {
                let mut v = Visuals::dark();
                v.panel_fill = Color32::from_rgb(8, 8, 10);
                v.window_fill = Color32::from_rgb(8, 8, 10);
                v.extreme_bg_color = Color32::from_rgb(0, 0, 0);
                v.selection.bg_fill = Color32::from_rgb(42, 159, 214);
                v
            }
            AppTheme::Superhero => {
                let mut v = Visuals::dark();
                v.panel_fill = Color32::from_rgb(15, 37, 55);
                v.window_fill = Color32::from_rgb(15, 37, 55);
                v.extreme_bg_color = Color32::from_rgb(11, 28, 42);
                v.selection.bg_fill = Color32::from_rgb(223, 105, 26);
                v
            }
            AppTheme::Cosmo => {
                let mut v = Visuals::light();
                v.panel_fill = Color32::from_rgb(255, 255, 255);
                v.window_fill = Color32::from_rgb(255, 255, 255);
                v.selection.bg_fill = Color32::from_rgb(39, 128, 227);
                v
            }
            AppTheme::Solar => {
                let mut v = Visuals::dark();
                v.panel_fill = Color32::from_rgb(0, 43, 54);
                v.window_fill = Color32::from_rgb(0, 43, 54);
                v.extreme_bg_color = Color32::from_rgb(7, 54, 66);
                v.selection.bg_fill = Color32::from_rgb(181, 137, 0);
                v
            }
        };
        visuals.widgets.inactive.rounding = Rounding::same(4.0);
        ctx.set_visuals(visuals);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainTab {
    Processes,
    Performance,
    Sensors,
    Hardware,
}

impl MainTab {
    pub const ALL: [MainTab; 4] = [
        MainTab::Processes,
        MainTab::Performance,
        MainTab::Sensors,
        MainTab::Hardware,
    ];

    pub fn title(self) -> &'static str {
        match self {
            MainTab::Processes => "Processes",
            MainTab::Performance => "Performance",
            MainTab::Sensors => "Temperatures & Fans",
            MainTab::Hardware => "Hardware Info",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareSubTab {
    Os,
    Cpu,
    Ram,
    Gpu,
    Disk,
    Network,
    Battery,
    Users,
}

impl HardwareSubTab {
    pub const ALL: [HardwareSubTab; 8] = [
        HardwareSubTab::Os,
        HardwareSubTab::Cpu,
        HardwareSubTab::Ram,
        HardwareSubTab::Gpu,
        HardwareSubTab::Disk,
        HardwareSubTab::Network,
        HardwareSubTab::Battery,
        HardwareSubTab::Users,
    ];

    pub fn title(self) -> &'static str {
        match self {
            HardwareSubTab::Os => "Operating System",
            HardwareSubTab::Cpu => "CPU",
            HardwareSubTab::Ram => "RAM",
            HardwareSubTab::Gpu => "GPU",
            HardwareSubTab::Disk => "Disk / ROM",
            HardwareSubTab::Network => "Network",
            HardwareSubTab::Battery => "Battery",
            HardwareSubTab::Users => "Users",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Pid,
    Name,
    Cpu,
    Memory,
    DiskIo,
    Status,
}

// ---------------------------------------------------------------------------
// Formatting & color helpers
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

pub fn format_rate_bps(bps: f32) -> String {
    let bps = bps.max(0.0);
    if bps >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB/s", bps / (1024.0 * 1024.0 * 1024.0))
    } else if bps >= 1024.0 * 1024.0 {
        format!("{:.2} MB/s", bps / (1024.0 * 1024.0))
    } else if bps >= 1024.0 {
        format!("{:.1} KB/s", bps / 1024.0)
    } else {
        format!("{bps:.0} B/s")
    }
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

pub fn format_duration(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if days > 0 {
        format!("{days}d {hours:02}:{mins:02}:{secs:02}")
    } else {
        format!("{hours:02}:{mins:02}:{secs:02}")
    }
}

pub fn usage_color(pct: f32) -> Color32 {
    if pct >= 85.0 {
        Color32::from_rgb(231, 76, 60)
    } else if pct >= 65.0 {
        Color32::from_rgb(243, 156, 18)
    } else {
        Color32::from_rgb(0, 188, 140)
    }
}

pub fn temp_color(temp_c: f32) -> Color32 {
    if temp_c >= 80.0 {
        Color32::from_rgb(231, 76, 60)
    } else if temp_c >= 65.0 {
        Color32::from_rgb(243, 156, 18)
    } else {
        Color32::from_rgb(0, 188, 140)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_history_caps_at_history_len() {
        let mut hist = MetricHistory::default();
        for i in 0..(HISTORY_LEN + 25) {
            hist.push_sample(
                i as f32,
                Some(45.0),
                None,
                None,
                None,
                50.0,
                10.0,
                1.5,
                0.5,
                2.0,
                0.2,
            );
        }
        assert_eq!(hist.cpu_pct.len(), HISTORY_LEN);
        assert_eq!(hist.gpu_pct.len(), HISTORY_LEN);
        assert_eq!(hist.cpu_pct.front(), Some(&Some(25.0)));
        assert_eq!(hist.gpu_pct.back(), Some(&None));
    }

    #[test]
    fn format_helpers_work() {
        assert_eq!(format_size(None, "B"), "N/A");
        assert_eq!(format_size(Some(512), "B"), "512.00 B");
        assert_eq!(format_size(Some(1024 * 1024), "B"), "1.00 MB");
        assert_eq!(format_duration(65), "00:01:05");
        assert_eq!(format_duration(90_061), "1d 01:01:01");
        assert_eq!(format_rate_bps(500.0), "500 B/s");
        assert_eq!(format_rate_bps(2048.0), "2.0 KB/s");
        assert_eq!(format_speed_mbs(0.5), "512.0 KB/s");
        assert_eq!(format_speed_mbs(12.34), "12.34 MB/s");
    }

    #[test]
    fn gpu_vram_pct_handles_zero() {
        let g = GpuMetrics {
            vram_used_mb: Some(1024),
            vram_total_mb: Some(4096),
            ..Default::default()
        };
        assert_eq!(g.vram_pct(), Some(25.0));

        let g_zero = GpuMetrics {
            vram_used_mb: Some(100),
            vram_total_mb: Some(0),
            ..Default::default()
        };
        assert_eq!(g_zero.vram_pct(), None);
    }
}
