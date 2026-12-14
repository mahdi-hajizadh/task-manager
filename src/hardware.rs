use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use serde_json::Value;
use sysinfo::{Components, System};

use crate::models::{
    BatteryHealth, FanReading, GpuMetrics, RamModule, SensorCategory, SensorReading, StorageDrive,
};

// ---------------------------------------------------------------------------
// Direct command execution & JSON helpers (no shell wrappers, no regex)
// ---------------------------------------------------------------------------

pub fn run_program(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !stdout.is_empty() {
            return Some(stdout);
        }
    }
    None
}

fn json_str(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn json_bool(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.trim().to_lowercase().as_str(), "1" | "true" | "yes"),
        _ => false,
    }
}

fn parse_opt_f32(raw: &str) -> Option<f32> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("N/A") || t.contains("Not Supported") {
        return None;
    }
    t.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn parse_opt_u64(raw: &str) -> Option<u64> {
    let t = raw.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("N/A") || t.contains("Not Supported") {
        return None;
    }
    t.parse::<f64>().ok().map(|v| v.max(0.0).round() as u64)
}

fn read_trimmed(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_sysfs_u64(dir: &Path, file_name: &str) -> Option<u64> {
    read_trimmed(&dir.join(file_name))?.parse::<u64>().ok()
}

fn read_sysfs_i64(dir: &Path, file_name: &str) -> Option<i64> {
    read_trimmed(&dir.join(file_name))?.parse::<i64>().ok()
}

// ---------------------------------------------------------------------------
// CPU model & frequencies
// ---------------------------------------------------------------------------

pub fn get_cpu_model(sys: &System) -> String {
    if let Ok(content) = fs::read_to_string("/proc/cpuinfo") {
        for line in content.lines() {
            if line.starts_with("model name") {
                if let Some((_, val)) = line.split_once(':') {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        return trimmed.to_string();
                    }
                }
            }
        }
    }

    if let Some(out) = run_program("lscpu", &[]) {
        for line in out.lines() {
            if line.to_ascii_lowercase().starts_with("model name") {
                if let Some((_, val)) = line.split_once(':') {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        return trimmed.to_string();
                    }
                }
            }
        }
    }

    if let Some(cpu) = sys.cpus().first() {
        let brand = cpu.brand().trim();
        if !brand.is_empty() {
            return brand.to_string();
        }
    }

    "Unknown CPU".to_string()
}

/// Returns `(average_mhz, max_mhz)` across all logical cores.
pub fn read_cpu_frequencies_mhz(sys: &System) -> (u64, u64) {
    let mut freqs: Vec<u64> = sys
        .cpus()
        .iter()
        .map(|c| c.frequency())
        .filter(|&f| f > 0)
        .collect();

    if freqs.is_empty() {
        let cpu_root = Path::new("/sys/devices/system/cpu");
        if let Ok(entries) = fs::read_dir(cpu_root) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("cpu")
                    && name.len() > 3
                    && name[3..].chars().all(|c| c.is_ascii_digit())
                {
                    if let Some(khz) =
                        read_sysfs_u64(&entry.path().join("cpufreq"), "scaling_cur_freq")
                    {
                        if khz > 0 {
                            freqs.push(khz / 1000);
                        }
                    }
                }
            }
        }
    }

    if freqs.is_empty() {
        return (0, 0);
    }

    let sum: u64 = freqs.iter().copied().sum();
    let max = freqs.iter().copied().max().unwrap_or(0);
    (sum / freqs.len() as u64, max)
}

// ---------------------------------------------------------------------------
// GPU discovery & live telemetry (NVIDIA + AMD + Intel + Hybrid)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct GpuDiscovery {
    /// Maps normalized PCI slot (e.g. "0000:01:00.0") -> GPU model name.
    pub pci_names: HashMap<String, String>,
    /// Ordered unique GPU names as fallback.
    pub ordered_names: Vec<String>,
}

pub fn discover_gpus() -> GpuDiscovery {
    let mut pci_names = HashMap::new();
    let mut ordered_names = Vec::new();
    let mut seen = HashSet::new();

    if let Some(out) = run_program("lspci", &["-D"]) {
        for line in out.lines() {
            let lower = line.to_ascii_lowercase();
            if !(lower.contains("vga")
                || lower.contains("3d controller")
                || lower.contains("display controller"))
            {
                continue;
            }
            if let Some((slot, rest)) = line.split_once(' ') {
                let name = rest
                    .split_once(':')
                    .map(|(_, rhs)| rhs.trim())
                    .unwrap_or_else(|| rest.trim())
                    .to_string();
                if !name.is_empty() {
                    pci_names.insert(slot.trim().to_ascii_lowercase(), name.clone());
                    if seen.insert(name.clone()) {
                        ordered_names.push(name);
                    }
                }
            }
        }
    }

    GpuDiscovery {
        pci_names,
        ordered_names,
    }
}

fn has_nvidia_smi() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        Command::new("nvidia-smi")
            .arg("-L")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

fn query_nvidia_smi() -> Vec<GpuMetrics> {
    if !has_nvidia_smi() {
        return Vec::new();
    }

    let Some(out) = run_program(
        "nvidia-smi",
        &[
            "--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,fan.speed,power.draw,clocks.current.graphics",
            "--format=csv,noheader,nounits",
        ],
    ) else {
        return Vec::new();
    };

    let mut gpus = Vec::new();
    for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() >= 5 {
            gpus.push(GpuMetrics {
                name: parts[0].trim().to_string(),
                vendor: "NVIDIA".to_string(),
                usage_pct: parse_opt_f32(parts[1]),
                temp_c: parse_opt_f32(parts[2]),
                vram_used_mb: parse_opt_u64(parts[3]),
                vram_total_mb: parse_opt_u64(parts[4]),
                fan_pct: parts.get(5).and_then(|s| parse_opt_f32(s)),
                power_w: parts.get(6).and_then(|s| parse_opt_f32(s)),
                clock_mhz: parts.get(7).and_then(|s| parse_opt_u64(s)),
            });
        }
    }
    gpus
}

fn parse_amd_dpm_clock_mhz(content: &str) -> Option<u64> {
    for line in content.lines() {
        if line.contains('*') {
            for token in line.split_whitespace() {
                let clean = token.trim_end_matches(|c: char| !c.is_ascii_digit());
                if let Ok(mhz) = clean.parse::<u64>() {
                    if mhz >= 50 {
                        return Some(mhz);
                    }
                }
            }
        }
    }
    None
}

fn read_pci_slot_from_uevent(dev_dir: &Path) -> Option<String> {
    let content = fs::read_to_string(dev_dir.join("uevent")).ok()?;
    for line in content.lines() {
        if let Some(slot) = line.strip_prefix("PCI_SLOT_NAME=") {
            let trimmed = slot.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_ascii_lowercase());
            }
        }
    }
    None
}

fn vendor_label_from_id(vendor_hex: &str) -> &'static str {
    match vendor_hex.trim().to_ascii_lowercase().as_str() {
        "0x10de" => "NVIDIA",
        "0x1002" => "AMD",
        "0x8086" => "Intel",
        _ => "GPU",
    }
}

fn read_linux_drm_gpus(discovery: &GpuDiscovery, skip_nvidia: bool) -> Vec<GpuMetrics> {
    let mut gpus = Vec::new();
    let drm_root = Path::new("/sys/class/drm");
    let Ok(entries) = fs::read_dir(drm_root) else {
        return gpus;
    };

    let mut cards: Vec<(u32, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let suffix = name.strip_prefix("card")?;
            if suffix.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let card_num = suffix.parse::<u32>().ok()?;
            Some((card_num, e.path()))
        })
        .collect();
    cards.sort_by_key(|(num, _)| *num);

    for (idx, (_card_num, card_path)) in cards.into_iter().enumerate() {
        let dev = card_path.join("device");
        if !dev.exists() {
            continue;
        }

        let vendor_id = read_trimmed(&dev.join("vendor")).unwrap_or_default();
        let vendor = vendor_label_from_id(&vendor_id);
        if skip_nvidia && vendor == "NVIDIA" {
            continue;
        }

        let usage_pct = read_trimmed(&dev.join("gpu_busy_percent"))
            .and_then(|s| s.parse::<f32>().ok())
            .map(|v| v.clamp(0.0, 100.0));

        let vram_used_mb = read_sysfs_u64(&dev, "mem_info_vram_used").map(|b| b / (1024 * 1024));
        let vram_total_mb =
            read_sysfs_u64(&dev, "mem_info_vram_total").map(|b| b / (1024 * 1024));

        let mut temp_c = None;
        let mut fan_pct = None;
        let mut power_w = None;
        let mut clock_mhz = None;

        if let Ok(hwmons) = fs::read_dir(dev.join("hwmon")) {
            for hm in hwmons.flatten() {
                let hp = hm.path();
                if temp_c.is_none() {
                    if let Some(mc) = read_sysfs_i64(&hp, "temp1_input") {
                        let t = mc as f32 / 1000.0;
                        if (-50.0..200.0).contains(&t) {
                            temp_c = Some(t);
                        }
                    }
                }
                if fan_pct.is_none() {
                    if let Some(pwm) = read_sysfs_u64(&hp, "pwm1") {
                        let max_pwm = read_sysfs_u64(&hp, "pwm1_max").unwrap_or(255).max(1);
                        fan_pct = Some(((pwm as f32 / max_pwm as f32) * 100.0).clamp(0.0, 100.0));
                    }
                }
                if power_w.is_none() {
                    if let Some(uw) = read_sysfs_u64(&hp, "power1_average")
                        .or_else(|| read_sysfs_u64(&hp, "power1_input"))
                    {
                        power_w = Some(uw as f32 / 1_000_000.0);
                    }
                }
                if clock_mhz.is_none() {
                    if let Some(hz) = read_sysfs_u64(&hp, "freq1_input") {
                        if hz >= 1_000_000 {
                            clock_mhz = Some(hz / 1_000_000);
                        }
                    }
                }
            }
        }

        // AMD DPM SCLK fallback
        if clock_mhz.is_none() {
            if let Ok(dpm) = fs::read_to_string(dev.join("pp_dpm_sclk")) {
                clock_mhz = parse_amd_dpm_clock_mhz(&dpm);
            }
        }
        // Intel i915 / xe frequency paths
        if clock_mhz.is_none() {
            clock_mhz = read_sysfs_u64(&card_path, "gt_cur_freq_mhz")
                .or_else(|| read_sysfs_u64(&card_path, "gt_act_freq_mhz"))
                .or_else(|| read_sysfs_u64(&dev.join("tile0/gt0/freq0"), "act_freq"))
                .or_else(|| read_sysfs_u64(&dev.join("tile0/gt0/freq0"), "cur_freq"));
        }

        let name = read_pci_slot_from_uevent(&dev)
            .and_then(|slot| discovery.pci_names.get(&slot).cloned())
            .or_else(|| discovery.ordered_names.get(idx).cloned())
            .unwrap_or_else(|| format!("{vendor} GPU {}", idx + 1));

        // Include card if we have any live telemetry OR a known GPU vendor
        if usage_pct.is_some()
            || temp_c.is_some()
            || vram_total_mb.is_some()
            || clock_mhz.is_some()
            || vendor != "GPU"
        {
            gpus.push(GpuMetrics {
                name,
                vendor: vendor.to_string(),
                usage_pct,
                temp_c,
                vram_used_mb,
                vram_total_mb,
                fan_pct,
                power_w,
                clock_mhz,
            });
        }
    }

    gpus
}

pub fn collect_gpu_metrics(discovery: &GpuDiscovery) -> Vec<GpuMetrics> {
    let mut gpus = query_nvidia_smi();
    let has_nvidia = !gpus.is_empty();

    let drm_gpus = read_linux_drm_gpus(discovery, has_nvidia);
    gpus.extend(drm_gpus);

    if !gpus.is_empty() {
        return gpus;
    }

    if !discovery.ordered_names.is_empty() {
        return discovery
            .ordered_names
            .iter()
            .map(|name| GpuMetrics {
                name: name.clone(),
                vendor: "GPU".to_string(),
                ..Default::default()
            })
            .collect();
    }

    vec![GpuMetrics {
        name: "No GPU detected".to_string(),
        vendor: "GPU".to_string(),
        ..Default::default()
    }]
}

// ---------------------------------------------------------------------------
// Temperature sensors & Fan speeds (direct Linux hwmon + fallbacks)
// ---------------------------------------------------------------------------

pub fn classify_sensor(chip: &str, label: &str) -> SensorCategory {
    let combined = format!("{} {}", chip.to_ascii_lowercase(), label.to_ascii_lowercase());
    if combined.contains("cpu")
        || combined.contains("core")
        || combined.contains("tctl")
        || combined.contains("tdie")
        || combined.contains("tccd")
        || combined.contains("package")
        || combined.contains("k10temp")
        || combined.contains("coretemp")
        || combined.contains("zenpower")
        || combined.contains("x86_pkg_temp")
    {
        SensorCategory::Cpu
    } else if combined.contains("gpu")
        || combined.contains("nvidia")
        || combined.contains("amdgpu")
        || combined.contains("radeon")
        || combined.contains("nouveau")
        || combined.contains("edge")
        || combined.contains("junction")
        || combined.contains("mem") && combined.contains("amdgpu")
    {
        SensorCategory::Gpu
    } else if combined.contains("nvme")
        || combined.contains("ssd")
        || combined.contains("hdd")
        || combined.contains("drivetemp")
        || combined.contains("composite")
        || combined.contains("disk")
    {
        SensorCategory::Storage
    } else if combined.contains("acpitz")
        || combined.contains("motherboard")
        || combined.contains("pch")
        || combined.contains("vrm")
        || combined.contains("systin")
        || combined.contains("board")
        || combined.contains("chipset")
        || combined.contains("iwlwifi")
        || combined.contains("mt7921")
        || combined.contains("asus")
        || combined.contains("thinkpad")
        || combined.contains("dell")
        || combined.contains("nct")
        || combined.contains("it87")
    {
        SensorCategory::Motherboard
    } else {
        SensorCategory::Other
    }
}

fn read_hwmon_sensors_and_fans() -> (Vec<SensorReading>, Vec<FanReading>) {
    let mut sensors = Vec::new();
    let mut fans = Vec::new();

    let hwmon_root = Path::new("/sys/class/hwmon");
    let Ok(entries) = fs::read_dir(hwmon_root) else {
        return (sensors, fans);
    };

    let mut hwmon_dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    hwmon_dirs.sort();

    for dir in hwmon_dirs {
        let chip = read_trimmed(&dir.join("name")).unwrap_or_else(|| {
            dir.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "hwmon".to_string())
        });

        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };

        let mut temp_indices: Vec<u32> = Vec::new();
        let mut fan_indices: Vec<u32> = Vec::new();

        for file in files.flatten() {
            let fname = file.file_name().to_string_lossy().to_string();
            if let Some(rest) = fname.strip_prefix("temp").and_then(|s| s.strip_suffix("_input")) {
                if let Ok(idx) = rest.parse::<u32>() {
                    temp_indices.push(idx);
                }
            } else if let Some(rest) = fname
                .strip_prefix("fan")
                .and_then(|s| s.strip_suffix("_input"))
            {
                if let Ok(idx) = rest.parse::<u32>() {
                    fan_indices.push(idx);
                }
            }
        }

        temp_indices.sort_unstable();
        fan_indices.sort_unstable();

        for idx in temp_indices {
            if let Some(mc) = read_sysfs_i64(&dir, &format!("temp{idx}_input")) {
                let temp_c = mc as f32 / 1000.0;
                if temp_c.is_finite() && temp_c > -50.0 && temp_c < 200.0 {
                    let label = read_trimmed(&dir.join(format!("temp{idx}_label")))
                        .unwrap_or_else(|| format!("Temp {idx}"));
                    let max_c = read_sysfs_i64(&dir, &format!("temp{idx}_max"))
                        .map(|v| v as f32 / 1000.0)
                        .filter(|&v| v > 0.0 && v < 200.0);
                    let critical_c = read_sysfs_i64(&dir, &format!("temp{idx}_crit"))
                        .map(|v| v as f32 / 1000.0)
                        .filter(|&v| v > 0.0 && v < 200.0);
                    let category = classify_sensor(&chip, &label);
                    sensors.push(SensorReading {
                        label,
                        chip: chip.clone(),
                        category,
                        temp_c,
                        max_c,
                        critical_c,
                    });
                }
            }
        }

        for idx in fan_indices {
            if let Some(rpm) = read_sysfs_u64(&dir, &format!("fan{idx}_input")) {
                let label = read_trimmed(&dir.join(format!("fan{idx}_label")))
                    .unwrap_or_else(|| format!("Fan {idx}"));
                fans.push(FanReading {
                    chip: chip.clone(),
                    label,
                    rpm: rpm.min(u32::MAX as u64) as u32,
                });
            }
        }
    }

    (sensors, fans)
}

pub fn collect_sensors_and_fans(
    components: &Components,
    gpus: &[GpuMetrics],
) -> (Vec<SensorReading>, Vec<FanReading>) {
    let (mut sensors, mut fans) = read_hwmon_sensors_and_fans();
    let mut seen_keys: HashSet<String> = sensors
        .iter()
        .map(|s| format!("{}:{}", s.chip.to_ascii_lowercase(), s.label.to_ascii_lowercase()))
        .collect();

    // Fallback: merge sysinfo Components if hwmon returned nothing (e.g. restricted container/VM)
    if sensors.is_empty() {
        for comp in components {
            if let Some(temp_c) = comp.temperature() {
                if temp_c.is_finite() && temp_c > -50.0 && temp_c < 200.0 {
                    let label = comp.label().to_string();
                    let chip = label
                        .split_whitespace()
                        .next()
                        .unwrap_or("sysinfo")
                        .to_string();
                    let key = format!(
                        "{}:{}",
                        chip.to_ascii_lowercase(),
                        label.to_ascii_lowercase()
                    );
                    if seen_keys.insert(key) {
                        let category = classify_sensor(&chip, &label);
                        sensors.push(SensorReading {
                            label,
                            chip,
                            category,
                            temp_c,
                            max_c: comp.max(),
                            critical_c: comp.critical(),
                        });
                    }
                }
            }
        }
    }

    // Merge NVIDIA/GPU temperatures if not already present from hwmon (NVIDIA proprietary driver does not expose hwmon)
    for (idx, gpu) in gpus.iter().enumerate() {
        if let Some(t) = gpu.temp_c {
            let chip = gpu.vendor.clone();
            let label = format!("GPU {}: {}", idx + 1, gpu.name);
            let already_has_gpu_hwmon = gpu.vendor != "NVIDIA"
                && sensors.iter().any(|s| s.category == SensorCategory::Gpu);
            let key = format!(
                "{}:{}",
                chip.to_ascii_lowercase(),
                label.to_ascii_lowercase()
            );
            if !already_has_gpu_hwmon && seen_keys.insert(key) {
                sensors.push(SensorReading {
                    label,
                    chip,
                    category: SensorCategory::Gpu,
                    temp_c: t,
                    max_c: None,
                    critical_c: Some(95.0),
                });
            }
        }
    }

    sensors.sort_by(|a, b| {
        a.category
            .sort_rank()
            .cmp(&b.category.sort_rank())
            .then_with(|| a.chip.cmp(&b.chip))
            .then_with(|| a.label.cmp(&b.label))
    });

    fans.sort_by(|a, b| a.chip.cmp(&b.chip).then_with(|| a.label.cmp(&b.label)));

    (sensors, fans)
}

pub fn summarize_category_temp(sensors: &[SensorReading], cat: SensorCategory) -> Option<f32> {
    let preferred = sensors.iter().find(|s| {
        s.category == cat && {
            let l = s.label.to_ascii_lowercase();
            l.contains("package")
                || l.contains("tctl")
                || l.contains("tdie")
                || l.contains("composite")
                || l.contains("edge")
        }
    });
    if let Some(p) = preferred {
        return Some(p.temp_c);
    }

    sensors
        .iter()
        .filter(|s| s.category == cat)
        .map(|s| s.temp_c)
        .reduce(f32::max)
}

// ---------------------------------------------------------------------------
// Live Disk I/O & Busy % from /proc/diskstats
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct DiskStatsSnapshot {
    /// device name -> (sectors_read, sectors_written, io_ticks_ms)
    pub devices: HashMap<String, (u64, u64, u64)>,
}

fn whole_block_devices() -> HashSet<String> {
    let mut set = HashSet::new();
    if let Ok(entries) = fs::read_dir("/sys/block") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("loop")
                || name.starts_with("ram")
                || name.starts_with("zram")
                || name.starts_with("dm-")
                || name.starts_with("sr")
            {
                continue;
            }
            set.insert(name);
        }
    }
    set
}

pub fn parse_diskstats_str(
    content: &str,
    allowed_devices: Option<&HashSet<String>>,
) -> DiskStatsSnapshot {
    let mut devices = HashMap::new();
    for line in content.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 13 {
            continue;
        }
        let dev_name = cols[2];
        if let Some(allowed) = allowed_devices {
            if !allowed.contains(dev_name) {
                continue;
            }
        }
        let sectors_read = cols[5].parse::<u64>().unwrap_or(0);
        let sectors_written = cols[9].parse::<u64>().unwrap_or(0);
        let io_ms = cols[12].parse::<u64>().unwrap_or(0);
        devices.insert(dev_name.to_string(), (sectors_read, sectors_written, io_ms));
    }
    DiskStatsSnapshot { devices }
}

pub fn read_proc_diskstats() -> DiskStatsSnapshot {
    let Ok(content) = fs::read_to_string("/proc/diskstats") else {
        return DiskStatsSnapshot::default();
    };
    let allowed = whole_block_devices();
    if allowed.is_empty() {
        parse_diskstats_str(&content, None)
    } else {
        parse_diskstats_str(&content, Some(&allowed))
    }
}

/// Computes `(read_mbs, write_mbs, max_device_busy_pct)` between two `/proc/diskstats` samples.
pub fn compute_disk_io(
    prev: &DiskStatsSnapshot,
    curr: &DiskStatsSnapshot,
    dt_secs: f32,
) -> (f32, f32, f32) {
    let dt = dt_secs.max(0.1);
    let mut delta_read_sectors: u64 = 0;
    let mut delta_write_sectors: u64 = 0;
    let mut max_busy_pct: f32 = 0.0;

    for (dev, &(r_now, w_now, io_now)) in &curr.devices {
        if let Some(&(r_prev, w_prev, io_prev)) = prev.devices.get(dev) {
            delta_read_sectors = delta_read_sectors.saturating_add(r_now.saturating_sub(r_prev));
            delta_write_sectors = delta_write_sectors.saturating_add(w_now.saturating_sub(w_prev));
            let delta_io_ms = io_now.saturating_sub(io_prev) as f32;
            let busy = (delta_io_ms / (dt * 1000.0) * 100.0).clamp(0.0, 100.0);
            if busy > max_busy_pct {
                max_busy_pct = busy;
            }
        }
    }

    // Linux /proc/diskstats reports 512-byte sectors.
    let read_mbs = (delta_read_sectors as f32 * 512.0 / (1024.0 * 1024.0)) / dt;
    let write_mbs = (delta_write_sectors as f32 * 512.0 / (1024.0 * 1024.0)) / dt;
    (read_mbs, write_mbs, max_busy_pct)
}

// ---------------------------------------------------------------------------
// Battery health & power (/sys/class/power_supply)
// ---------------------------------------------------------------------------

pub fn get_battery_health() -> BatteryHealth {
    let base = Path::new("/sys/class/power_supply");
    let Ok(entries) = fs::read_dir(base) else {
        return BatteryHealth::default();
    };

    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort();

    for bat_path in dirs {
        let is_battery = read_trimmed(&bat_path.join("type"))
            .map(|t| t.eq_ignore_ascii_case("Battery"))
            .unwrap_or_else(|| {
                bat_path
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with("BAT"))
                    .unwrap_or(false)
            });

        if !is_battery {
            continue;
        }

        let charge_pct = read_sysfs_u64(&bat_path, "capacity").map(|c| c as f64);

        let status = match read_trimmed(&bat_path.join("status")).as_deref() {
            Some("Full") => "Full (AC)".to_string(),
            Some("Charging") => "Charging".to_string(),
            Some("Discharging") => "On battery".to_string(),
            Some("Not charging") => "Plugged in (not charging)".to_string(),
            Some(other) => other.to_string(),
            None => "Unknown".to_string(),
        };

        let full = read_sysfs_u64(&bat_path, "charge_full")
            .or_else(|| read_sysfs_u64(&bat_path, "energy_full"));
        let design = read_sysfs_u64(&bat_path, "charge_full_design")
            .or_else(|| read_sysfs_u64(&bat_path, "energy_full_design"));

        let health_pct = match (full, design) {
            (Some(f), Some(d)) if d > 0 => Some(((f as f64 / d as f64) * 1000.0).round() / 10.0),
            _ => None,
        };

        let cycle_count = read_sysfs_u64(&bat_path, "cycle_count");

        let power_w = read_sysfs_i64(&bat_path, "power_now")
            .map(|uw| uw.unsigned_abs() as f64 / 1_000_000.0)
            .or_else(|| {
                let ua = read_sysfs_i64(&bat_path, "current_now")?.unsigned_abs();
                let uv = read_sysfs_i64(&bat_path, "voltage_now")?.unsigned_abs();
                Some((ua as f64 * uv as f64) / 1_000_000_000_000.0)
            });

        let charge_limit_pct = read_sysfs_u64(&bat_path, "charge_control_end_threshold")
            .or_else(|| read_sysfs_u64(&bat_path, "charge_stop_threshold"));

        let manufacturer = read_trimmed(&bat_path.join("manufacturer"));
        let model = read_trimmed(&bat_path.join("model_name"));

        return BatteryHealth {
            charge_pct,
            health_pct,
            cycle_count,
            power_w,
            charge_limit_pct,
            manufacturer,
            model,
            status,
        };
    }

    BatteryHealth::default()
}

// ---------------------------------------------------------------------------
// Physical RAM modules (dmidecode without regex)
// ---------------------------------------------------------------------------

pub fn parse_dmidecode_memory(out: &str) -> Vec<RamModule> {
    let mut details = Vec::new();

    for block in out.split("\n\n") {
        if !block.contains("Memory Device") {
            continue;
        }
        let mut slot = String::new();
        let mut capacity = String::new();
        let mut ram_type = String::new();
        let mut speed = String::new();
        let mut configured_speed = String::new();
        let mut manufacturer = String::new();
        let mut part_number = String::new();

        for line in block.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim();
                let val = v.trim();
                if val.is_empty() {
                    continue;
                }
                match key {
                    "Locator" => slot = val.to_string(),
                    "Size" => capacity = val.to_string(),
                    "Type" => ram_type = val.to_string(),
                    "Speed" => speed = val.to_string(),
                    "Configured Memory Speed" => configured_speed = val.to_string(),
                    "Manufacturer" => manufacturer = val.to_string(),
                    "Part Number" => part_number = val.to_string(),
                    _ => {}
                }
            }
        }

        if capacity.is_empty() || capacity.eq_ignore_ascii_case("No Module Installed") {
            continue;
        }

        let effective_speed = if !configured_speed.is_empty()
            && !configured_speed.eq_ignore_ascii_case("Unknown")
        {
            configured_speed
        } else if !speed.is_empty() {
            speed
        } else {
            "N/A".to_string()
        };

        details.push(RamModule {
            slot: if slot.is_empty() {
                "Unknown".to_string()
            } else {
                slot
            },
            capacity,
            ram_type: if ram_type.is_empty() {
                "Unknown".to_string()
            } else {
                ram_type
            },
            speed: effective_speed,
            manufacturer: if manufacturer.is_empty() {
                "Unknown".to_string()
            } else {
                manufacturer
            },
            part_number: if part_number.is_empty() {
                "Unknown".to_string()
            } else {
                part_number
            },
        });
    }

    details
}

pub fn get_ram_details() -> Vec<RamModule> {
    let Some(out) = run_program("dmidecode", &["--type", "memory"]) else {
        return Vec::new();
    };
    parse_dmidecode_memory(&out)
}

// ---------------------------------------------------------------------------
// Physical storage drives (lsblk filtered to real disks)
// ---------------------------------------------------------------------------

pub fn get_storage_details() -> Vec<StorageDrive> {
    let mut drives = Vec::new();

    let Some(out) = run_program(
        "lsblk",
        &["-d", "-o", "NAME,MODEL,SIZE,ROTA,TRAN,TYPE", "--json"],
    ) else {
        return drives;
    };

    let Ok(parsed) = serde_json::from_str::<Value>(&out) else {
        return drives;
    };

    let Some(arr) = parsed.get("blockdevices").and_then(Value::as_array) else {
        return drives;
    };

    for item in arr {
        let dev_type = json_str(item.get("type")).unwrap_or_default();
        if !dev_type.eq_ignore_ascii_case("disk") {
            continue;
        }

        let name = json_str(item.get("name")).unwrap_or_else(|| "unknown".to_string());
        if name.starts_with("zram") || name.starts_with("loop") {
            continue;
        }

        let rota = json_bool(item.get("rota"));
        let tran_raw = json_str(item.get("tran")).unwrap_or_else(|| "Unknown".to_string());
        let drive_type = if tran_raw.eq_ignore_ascii_case("nvme") {
            "NVMe SSD".to_string()
        } else if rota {
            "HDD".to_string()
        } else {
            "SSD".to_string()
        };

        drives.push(StorageDrive {
            device: format!("/dev/{name}"),
            model: json_str(item.get("model")).unwrap_or_else(|| "Unknown".to_string()),
            drive_type,
            interface: tran_raw.to_ascii_uppercase(),
            capacity: json_str(item.get("size")).unwrap_or_else(|| "Unknown".to_string()),
            temp_c: None,
        });
    }

    drives
}

/// Attaches matching storage temperature readings from hwmon onto drives when possible.
pub fn attach_drive_temps(drives: &mut [StorageDrive], sensors: &[SensorReading]) {
    let storage_temps: Vec<f32> = sensors
        .iter()
        .filter(|s| {
            s.category == SensorCategory::Storage && {
                let l = s.label.to_ascii_lowercase();
                l.contains("composite") || !l.contains("sensor ")
            }
        })
        .map(|s| s.temp_c)
        .collect();

    for (idx, drive) in drives.iter_mut().enumerate() {
        drive.temp_c = storage_temps.get(idx).copied();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_sensor_detects_categories() {
        assert_eq!(classify_sensor("coretemp", "Package id 0"), SensorCategory::Cpu);
        assert_eq!(classify_sensor("k10temp", "Tctl"), SensorCategory::Cpu);
        assert_eq!(classify_sensor("amdgpu", "edge"), SensorCategory::Gpu);
        assert_eq!(classify_sensor("nvme", "Composite"), SensorCategory::Storage);
        assert_eq!(classify_sensor("iwlwifi_1", "Temp 1"), SensorCategory::Motherboard);
        assert_eq!(classify_sensor("mystery", "foo"), SensorCategory::Other);
    }

    #[test]
    fn parse_and_compute_diskstats() {
        let sample1 = "\
 259       0 nvme0n1 100 0 2000 50 50 0 1000 20 0 500 70
 259       1 nvme0n1p1 80 0 1500 40 40 0 800 10 0 400 50
   7       0 loop0 10 0 20 1 0 0 0 0 0 1 1
";
        let sample2 = "\
 259       0 nvme0n1 200 0 6096 100 100 0 3048 40 0 1000 140
 259       1 nvme0n1p1 180 0 5000 80 80 0 2500 30 0 800 100
   7       0 loop0 10 0 20 1 0 0 0 0 0 1 1
";
        let mut allowed = HashSet::new();
        allowed.insert("nvme0n1".to_string());

        let d1 = parse_diskstats_str(sample1, Some(&allowed));
        let d2 = parse_diskstats_str(sample2, Some(&allowed));
        assert_eq!(d1.devices.len(), 1);

        let (read_mbs, write_mbs, busy_pct) = compute_disk_io(&d1, &d2, 1.0);
        // 4096 sectors * 512B = 2.0 MB/s read; 2048 sectors * 512B = 1.0 MB/s write; 500ms/1000ms = 50% busy
        assert!((read_mbs - 2.0).abs() < 0.01);
        assert!((write_mbs - 1.0).abs() < 0.01);
        assert!((busy_pct - 50.0).abs() < 0.01);
    }

    #[test]
    fn parse_dmidecode_skips_empty_slots() {
        let text = "\
Handle 0x0010, DMI type 17
Memory Device
\tSize: No Module Installed
\tLocator: DIMM_A1

Handle 0x0011, DMI type 17
Memory Device
\tSize: 16 GB
\tLocator: DIMM_A2
\tType: DDR5
\tSpeed: 5600 MT/s
\tConfigured Memory Speed: 5200 MT/s
\tManufacturer: Crucial
\tPart Number: CT16G56C46S5
";
        let mods = parse_dmidecode_memory(text);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].slot, "DIMM_A2");
        assert_eq!(mods[0].capacity, "16 GB");
        assert_eq!(mods[0].ram_type, "DDR5");
        assert_eq!(mods[0].speed, "5200 MT/s");
        assert_eq!(mods[0].manufacturer, "Crucial");
    }

    #[test]
    fn parse_amd_clock_line() {
        let dpm = "0: 500Mhz\n1: 1850Mhz *\n2: 2400Mhz\n";
        assert_eq!(parse_amd_dpm_clock_mhz(dpm), Some(1850));
    }
}
