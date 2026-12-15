use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use sysinfo::{Components, System};

use crate::models::{
    BatteryHealth, FanReading, GpuMetrics, RamModule, SensorCategory, SensorReading, StorageDrive,
    ThermalProfile,
};

// ---------------------------------------------------------------------------
// Direct command execution & JSON helpers (no shell wrappers, no regex)
// ---------------------------------------------------------------------------

const DEFAULT_CMD_TIMEOUT: Duration = Duration::from_secs(4);

pub fn run_program(program: &str, args: &[&str]) -> Option<String> {
    run_program_with_timeout(program, args, DEFAULT_CMD_TIMEOUT)
}

pub fn run_program_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdout_pipe = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().unwrap_or_default();
                if status.success() {
                    let stdout = String::from_utf8_lossy(&bytes).trim().to_string();
                    if !stdout.is_empty() {
                        return Some(stdout);
                    }
                }
                return None;
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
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

/// Tracks previous DRM RC6 residency counters for live Intel iGPU utilization %.
#[derive(Clone, Debug, Default)]
pub struct GpuRuntimeState {
    pub prev_rc6_ms: HashMap<String, u64>,
}

impl GpuRuntimeState {
    pub fn new() -> Self {
        let mut state = Self::default();
        state.seed_rc6_baselines();
        state
    }

    pub fn seed_rc6_baselines(&mut self) {
        let drm_root = Path::new("/sys/class/drm");
        let Ok(entries) = fs::read_dir(drm_root) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(suffix) = name.strip_prefix("card") else {
                continue;
            };
            if suffix.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if let Some(rc6) = read_intel_rc6_ms(&entry.path()) {
                self.prev_rc6_ms.insert(name, rc6);
            }
        }
    }
}

fn read_intel_rc6_ms(card_path: &Path) -> Option<u64> {
    read_sysfs_u64(&card_path.join("gt/gt0"), "rc6_residency_ms")
        .or_else(|| read_sysfs_u64(&card_path.join("power"), "rc6_residency_ms"))
}

pub fn compute_rc6_usage_pct(prev_rc6_ms: u64, curr_rc6_ms: u64, dt_secs: f32) -> f32 {
    let dt_ms = (dt_secs * 1000.0).max(1.0);
    let idle_ms = curr_rc6_ms.saturating_sub(prev_rc6_ms) as f32;
    ((1.0 - (idle_ms / dt_ms)) * 100.0).clamp(0.0, 100.0)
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
        run_program_with_timeout("nvidia-smi", &["-L"], Duration::from_secs(3)).is_some()
    })
}

fn query_nvidia_smi() -> Vec<GpuMetrics> {
    if !has_nvidia_smi() {
        return Vec::new();
    }

    let Some(out) = run_program(
        "nvidia-smi",
        &[
            "--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,fan.speed,power.draw,clocks.current.graphics,clocks.max.graphics",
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
                max_clock_mhz: parts.get(8).and_then(|s| parse_opt_u64(s)),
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

fn read_linux_drm_gpus(
    discovery: &GpuDiscovery,
    skip_nvidia: bool,
    runtime: &mut GpuRuntimeState,
    dt_secs: f32,
) -> Vec<GpuMetrics> {
    let mut gpus = Vec::new();
    let drm_root = Path::new("/sys/class/drm");
    let Ok(entries) = fs::read_dir(drm_root) else {
        return gpus;
    };

    let mut cards: Vec<(u32, String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let suffix = name.strip_prefix("card")?;
            if suffix.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let card_num = suffix.parse::<u32>().ok()?;
            Some((card_num, name, e.path()))
        })
        .collect();
    cards.sort_by_key(|(num, _, _)| *num);

    for (idx, (_card_num, card_name, card_path)) in cards.into_iter().enumerate() {
        let dev = card_path.join("device");
        if !dev.exists() {
            continue;
        }

        let vendor_id = read_trimmed(&dev.join("vendor")).unwrap_or_default();
        let vendor = vendor_label_from_id(&vendor_id);
        if skip_nvidia && vendor == "NVIDIA" {
            continue;
        }

        let mut usage_pct = read_trimmed(&dev.join("gpu_busy_percent"))
            .and_then(|s| s.parse::<f32>().ok())
            .map(|v| v.clamp(0.0, 100.0));

        // Intel i915 live utilization via RC6 sleep residency delta (no root needed)
        if usage_pct.is_none() {
            if let Some(curr_rc6) = read_intel_rc6_ms(&card_path) {
                if let Some(prev_rc6) = runtime.prev_rc6_ms.insert(card_name.clone(), curr_rc6) {
                    usage_pct = Some(compute_rc6_usage_pct(prev_rc6, curr_rc6, dt_secs));
                }
            }
        }

        let vram_used_mb = read_sysfs_u64(&dev, "mem_info_vram_used").map(|b| b / (1024 * 1024));
        let vram_total_mb =
            read_sysfs_u64(&dev, "mem_info_vram_total").map(|b| b / (1024 * 1024));

        let mut temp_c = None;
        let mut fan_pct = None;
        let mut power_w = None;
        let mut clock_mhz = None;
        let mut max_clock_mhz = None;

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

        // Intel i915 / xe frequency paths (skip transient 0 MHz RC6 idle readings when cur/rps is active)
        if clock_mhz.is_none() {
            let candidates = [
                read_sysfs_u64(&card_path, "gt_act_freq_mhz"),
                read_sysfs_u64(&card_path.join("gt/gt0"), "rps_act_freq_mhz"),
                read_sysfs_u64(&card_path, "gt_cur_freq_mhz"),
                read_sysfs_u64(&card_path.join("gt/gt0"), "rps_cur_freq_mhz"),
                read_sysfs_u64(&dev.join("tile0/gt0/freq0"), "act_freq"),
                read_sysfs_u64(&dev.join("tile0/gt0/freq0"), "cur_freq"),
            ];
            clock_mhz = candidates
                .into_iter()
                .flatten()
                .find(|&v| v > 0)
                .or_else(|| read_sysfs_u64(&card_path, "gt_act_freq_mhz"));
        }
        if max_clock_mhz.is_none() {
            max_clock_mhz = read_sysfs_u64(&card_path, "gt_RP0_freq_mhz")
                .or_else(|| read_sysfs_u64(&card_path, "gt_max_freq_mhz"))
                .or_else(|| read_sysfs_u64(&card_path.join("gt/gt0"), "rps_RP0_freq_mhz"))
                .or_else(|| read_sysfs_u64(&dev.join("tile0/gt0/freq0"), "max_freq"));
        }

        let name = read_pci_slot_from_uevent(&dev)
            .and_then(|slot| discovery.pci_names.get(&slot).cloned())
            .or_else(|| discovery.ordered_names.get(idx).cloned())
            .unwrap_or_else(|| format!("{vendor} GPU {}", idx + 1));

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
                max_clock_mhz,
            });
        }
    }

    gpus
}

pub fn collect_gpu_metrics(
    discovery: &GpuDiscovery,
    runtime: &mut GpuRuntimeState,
    dt_secs: f32,
) -> Vec<GpuMetrics> {
    let mut gpus = query_nvidia_smi();
    let has_nvidia = !gpus.is_empty();

    let drm_gpus = read_linux_drm_gpus(discovery, has_nvidia, runtime, dt_secs);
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
// Temperature sensors, Fan speeds & PWM control metadata (direct Linux hwmon)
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
        || (combined.contains("mem") && combined.contains("amdgpu"))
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
        let hwmon_path = dir.to_string_lossy().into_owned();

        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };

        let mut temp_indices: Vec<u32> = Vec::new();
        let mut fan_channel_indices: BTreeSet<u32> = BTreeSet::new();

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
                    fan_channel_indices.insert(idx);
                }
            } else if let Some(rest) = fname
                .strip_prefix("pwm")
                .and_then(|s| s.strip_suffix("_enable"))
            {
                if let Ok(idx) = rest.parse::<u32>() {
                    fan_channel_indices.insert(idx);
                }
            } else if let Some(rest) = fname.strip_prefix("pwm") {
                if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(idx) = rest.parse::<u32>() {
                        fan_channel_indices.insert(idx);
                    }
                }
            }
        }

        temp_indices.sort_unstable();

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

        for idx in fan_channel_indices {
            let rpm_opt = read_sysfs_u64(&dir, &format!("fan{idx}_input"));
            let pwm_file = dir.join(format!("pwm{idx}"));
            let pwm_enable_file = dir.join(format!("pwm{idx}_enable"));

            let has_manual_pwm = pwm_file.exists();
            let pwm_enable = read_sysfs_u64(&dir, &format!("pwm{idx}_enable"))
                .and_then(|v| u8::try_from(v).ok());
            let pwm_max = read_sysfs_u64(&dir, &format!("pwm{idx}_max"))
                .filter(|&v| v > 0)
                .unwrap_or(255)
                .min(u32::MAX as u64) as u32;
            let pwm_pct = read_sysfs_u64(&dir, &format!("pwm{idx}"))
                .map(|raw| ((raw as f32 / pwm_max as f32) * 100.0).clamp(0.0, 100.0));

            let has_control = has_manual_pwm || pwm_enable_file.exists();
            if rpm_opt.is_none() && !has_control {
                continue;
            }

            let label = read_trimmed(&dir.join(format!("fan{idx}_label")))
                .unwrap_or_else(|| format!("Fan {idx}"));

            fans.push(FanReading {
                chip: chip.clone(),
                label,
                rpm: rpm_opt.unwrap_or(0).min(u32::MAX as u64) as u32,
                hwmon_path: hwmon_path.clone(),
                pwm_index: if has_control { Some(idx) } else { None },
                pwm_enable,
                pwm_pct,
                has_manual_pwm,
                pwm_max,
            });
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

    // Merge NVIDIA/GPU temperatures if not already present from hwmon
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
// Thermal / Fan Profiles & Privileged Sysfs Fan Control (Polkit / pkexec)
// ---------------------------------------------------------------------------

pub fn read_thermal_profiles() -> Vec<ThermalProfile> {
    let mut profiles = Vec::new();

    // 1. Modern Linux kernel class interface (/sys/class/platform-profile/platform-profile-*)
    let class_root = Path::new("/sys/class/platform-profile");
    if let Ok(entries) = fs::read_dir(class_root) {
        let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let profile_path = dir.join("profile");
            let choices_path = dir.join("choices");
            if let (Some(current), Some(raw_choices)) =
                (read_trimmed(&profile_path), read_trimmed(&choices_path))
            {
                let choices: Vec<String> = raw_choices
                    .split_whitespace()
                    .map(|s| s.to_string())
                    .collect();
                if !choices.is_empty() {
                    let name = read_trimmed(&dir.join("name")).unwrap_or_else(|| {
                        dir.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "platform-profile".to_string())
                    });
                    profiles.push(ThermalProfile {
                        name,
                        path: profile_path.to_string_lossy().into_owned(),
                        current,
                        choices,
                    });
                }
            }
        }
    }

    // 2. Fallback: legacy /sys/firmware/acpi/platform_profile
    if profiles.is_empty() {
        let profile_path = Path::new("/sys/firmware/acpi/platform_profile");
        let choices_path = Path::new("/sys/firmware/acpi/platform_profile_choices");
        if let (Some(current), Some(raw_choices)) =
            (read_trimmed(profile_path), read_trimmed(choices_path))
        {
            let choices: Vec<String> = raw_choices
                .split_whitespace()
                .map(|s| s.to_string())
                .collect();
            if !choices.is_empty() {
                profiles.push(ThermalProfile {
                    name: "ACPI Platform".to_string(),
                    path: profile_path.to_string_lossy().into_owned(),
                    current,
                    choices,
                });
            }
        }
    }

    profiles
}

fn is_safe_sysfs_segment(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_valid_pwm_filename(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("pwm") else {
        return false;
    };
    let digits = rest.strip_suffix("_enable").unwrap_or(rest);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_allowed_sysfs_path(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }

    // 1. /sys/class/hwmon/hwmon<N>/pwm<M>[_enable]
    if let Ok(rel) = path.strip_prefix("/sys/class/hwmon") {
        let parts: Vec<&str> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(os) => os.to_str(),
                _ => None,
            })
            .collect();
        if parts.len() == 2 {
            let valid_hwmon = parts[0]
                .strip_prefix("hwmon")
                .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
            return valid_hwmon && is_valid_pwm_filename(parts[1]);
        }
        return false;
    }

    // 2. /sys/class/platform-profile/<name>/profile
    if let Ok(rel) = path.strip_prefix("/sys/class/platform-profile") {
        let parts: Vec<&str> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(os) => os.to_str(),
                _ => None,
            })
            .collect();
        return parts.len() == 2 && is_safe_sysfs_segment(parts[0]) && parts[1] == "profile";
    }

    // 3. /sys/firmware/acpi/platform_profile
    path == Path::new("/sys/firmware/acpi/platform_profile")
}

fn format_pkexec_error(code: Option<i32>, stderr_bytes: &[u8]) -> String {
    let raw = String::from_utf8_lossy(stderr_bytes);
    let lower = raw.to_ascii_lowercase();
    if code == Some(126) || lower.contains("request dismissed") || lower.contains("not authorized") {
        return "Authentication cancelled".to_string();
    }
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if first_line.is_empty() {
        return "Authentication cancelled or failed".to_string();
    }
    let clean = first_line
        .strip_prefix("Error executing command as another user:")
        .map(str::trim)
        .unwrap_or(first_line);
    format!("Fan control failed: {clean}")
}

fn write_sysfs_values(writes: &[(&Path, &str)]) -> Result<(), String> {
    if writes.is_empty() {
        return Ok(());
    }
    for (p, _) in writes {
        if !is_allowed_sysfs_path(p) {
            return Err(format!("Blocked invalid sysfs path: {}", p.display()));
        }
        if let Ok(canon) = fs::canonicalize(p) {
            if !canon.starts_with("/sys/") || !canon.is_file() {
                return Err(format!(
                    "Blocked sysfs symlink outside /sys/: {}",
                    p.display()
                ));
            }
        }
    }

    // Try direct write first (works if running as root or with custom udev rules).
    let mut need_elevated = false;
    for (p, val) in writes {
        match fs::write(p, val) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                need_elevated = true;
                break;
            }
            Err(e) => {
                return Err(format!("Failed to write {}: {e}", p.display()));
            }
        }
    }

    if !need_elevated {
        return Ok(());
    }

    // Escalate cleanly via Linux Polkit (`pkexec`) with validated positional arguments.
    if writes.len() == 1 {
        let (path, val) = writes[0];
        let path_str = path.to_string_lossy().into_owned();
        let mut child = Command::new("pkexec")
            .args(["/usr/bin/tee", &path_str])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to launch pkexec: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(val.as_bytes());
        }

        let output = child
            .wait_with_output()
            .map_err(|e| format!("pkexec wait failed: {e}"))?;

        if output.status.success() {
            Ok(())
        } else {
            Err(format_pkexec_error(output.status.code(), &output.stderr))
        }
    } else if writes.len() == 2 {
        let p0 = writes[0].0.to_string_lossy().into_owned();
        let v0 = writes[0].1;
        let p1 = writes[1].0.to_string_lossy().into_owned();
        let v1 = writes[1].1;

        let output = Command::new("pkexec")
            .args([
                "/bin/sh",
                "-c",
                "printf '%s' \"$1\" > \"$2\" && printf '%s' \"$3\" > \"$4\"",
                "_",
                v0,
                &p0,
                v1,
                &p1,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Failed to launch pkexec: {e}"))?;

        if output.status.success() {
            Ok(())
        } else {
            Err(format_pkexec_error(output.status.code(), &output.stderr))
        }
    } else {
        Err("Unsupported batch sysfs write count".to_string())
    }
}

pub fn set_fan_mode(hwmon_path: &str, pwm_index: u32, mode: u8) -> Result<String, String> {
    if mode > 2 {
        return Err(format!("Unsupported fan PWM mode: {mode}"));
    }
    let enable_path = Path::new(hwmon_path).join(format!("pwm{pwm_index}_enable"));
    let mode_str = mode.to_string();
    write_sysfs_values(&[(&enable_path, &mode_str)])?;

    let label = match mode {
        0 => "Full Speed (100%)",
        1 => "Manual",
        2 => "Auto",
        _ => "Updated",
    };
    Ok(format!("Fan pwm{pwm_index} set to {label}"))
}

pub fn set_fan_manual_pct(
    hwmon_path: &str,
    pwm_index: u32,
    pwm_max: u32,
    pct: f32,
) -> Result<String, String> {
    let clamped_pct = pct.clamp(0.0, 100.0);
    let max_val = pwm_max.max(1);
    let raw = ((clamped_pct / 100.0) * max_val as f32).round() as u32;
    let raw_clamped = raw.min(max_val);

    let enable_path = Path::new(hwmon_path).join(format!("pwm{pwm_index}_enable"));
    let pwm_path = Path::new(hwmon_path).join(format!("pwm{pwm_index}"));
    let raw_str = raw_clamped.to_string();

    if enable_path.exists() {
        write_sysfs_values(&[(&enable_path, "1"), (&pwm_path, &raw_str)])?;
    } else {
        write_sysfs_values(&[(&pwm_path, &raw_str)])?;
    }

    Ok(format!(
        "Fan pwm{pwm_index} set to Manual {clamped_pct:.0}% (PWM {raw_clamped}/{max_val})"
    ))
}

pub fn set_thermal_profile(path: &str, profile: &str) -> Result<String, String> {
    let profile_path = Path::new(path);
    if !is_allowed_sysfs_path(profile_path) {
        return Err("Invalid thermal profile path".to_string());
    }

    let choices_path = if profile_path
        .file_name()
        .map(|f| f == "platform_profile")
        .unwrap_or(false)
    {
        profile_path.with_file_name("platform_profile_choices")
    } else {
        profile_path.with_file_name("choices")
    };

    let valid_choices: Vec<String> = read_trimmed(&choices_path)
        .unwrap_or_default()
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();

    if !valid_choices.iter().any(|c| c == profile) {
        return Err(format!("Unsupported thermal profile: {profile}"));
    }

    write_sysfs_values(&[(profile_path, profile)])?;
    Ok(format!("Thermal / fan profile set to '{profile}'"))
}

pub fn set_fan_profile_and_mode(
    hwmon_path: &str,
    pwm_index: u32,
    mode: u8,
    profile_path: Option<&str>,
    profile: Option<&str>,
) -> Result<String, String> {
    if mode > 2 {
        return Err(format!("Unsupported fan PWM mode: {mode}"));
    }

    let enable_path = Path::new(hwmon_path).join(format!("pwm{pwm_index}_enable"));
    let mode_str = mode.to_string();

    if let (Some(p_path_str), Some(prof)) = (profile_path, profile) {
        let p_path = Path::new(p_path_str);
        if !is_allowed_sysfs_path(p_path) {
            return Err("Invalid thermal profile path".to_string());
        }
        let choices_path = if p_path
            .file_name()
            .map(|f| f == "platform_profile")
            .unwrap_or(false)
        {
            p_path.with_file_name("platform_profile_choices")
        } else {
            p_path.with_file_name("choices")
        };
        let valid_choices: Vec<String> = read_trimmed(&choices_path)
            .unwrap_or_default()
            .split_whitespace()
            .map(|s| s.to_string())
            .collect();
        if !valid_choices.iter().any(|c| c == prof) {
            return Err(format!("Unsupported thermal profile: {prof}"));
        }

        write_sysfs_values(&[(&enable_path, &mode_str), (p_path, prof)])?;
        Ok(format!("Fan speed level set to '{}'", prof.to_uppercase()))
    } else {
        write_sysfs_values(&[(&enable_path, &mode_str)])?;
        let label = match mode {
            0 => "Full Speed (100%)",
            1 => "Manual",
            2 => "Auto",
            _ => "Updated",
        };
        Ok(format!("Fan speed set to {label}"))
    }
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

fn read_hwmon_dir_drive_temp(hwmon_dir: &Path) -> Option<f32> {
    let entries = fs::read_dir(hwmon_dir).ok()?;
    let mut temp_indices: Vec<u32> = Vec::new();
    for entry in entries.flatten() {
        let fname = entry.file_name().to_string_lossy().to_string();
        if let Some(rest) = fname.strip_prefix("temp").and_then(|s| s.strip_suffix("_input")) {
            if let Ok(idx) = rest.parse::<u32>() {
                temp_indices.push(idx);
            }
        }
    }
    temp_indices.sort_unstable();

    let mut fallback: Option<f32> = None;
    for idx in temp_indices {
        let Some(mc) = read_sysfs_i64(hwmon_dir, &format!("temp{idx}_input")) else {
            continue;
        };
        let t = mc as f32 / 1000.0;
        if !(t.is_finite() && (-50.0..200.0).contains(&t)) {
            continue;
        }
        let is_composite = read_trimmed(&hwmon_dir.join(format!("temp{idx}_label")))
            .is_some_and(|l| l.to_ascii_lowercase().contains("composite"));
        if is_composite {
            return Some(t);
        }
        if fallback.is_none() {
            fallback = Some(t);
        }
    }
    fallback
}

/// Reads temperature directly from `/sys/block/<dev>/device/hwmon*` (NVMe & SATA `drivetemp`).
fn read_block_device_temp_c(device: &str) -> Option<f32> {
    let dev_name = device.strip_prefix("/dev/").unwrap_or(device);
    if dev_name.is_empty() || dev_name.contains('/') {
        return None;
    }

    let dev_dir = Path::new("/sys/block").join(dev_name).join("device");
    if !dev_dir.exists() {
        return None;
    }

    // 1. NVMe layout: /sys/block/nvme0n1/device/hwmon<N>/temp1_input
    if let Ok(entries) = fs::read_dir(&dev_dir) {
        let mut hwmon_dirs: Vec<PathBuf> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let is_hwmon = name
                    .strip_prefix("hwmon")
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
                if is_hwmon {
                    Some(e.path())
                } else {
                    None
                }
            })
            .collect();
        hwmon_dirs.sort();
        for dir in hwmon_dirs {
            if let Some(t) = read_hwmon_dir_drive_temp(&dir) {
                return Some(t);
            }
        }
    }

    // 2. SATA/SCSI drivetemp layout: /sys/block/sda/device/hwmon/hwmon<N>/temp1_input
    let nested_hwmon = dev_dir.join("hwmon");
    if let Ok(entries) = fs::read_dir(&nested_hwmon) {
        let mut hwmon_dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        hwmon_dirs.sort();
        for dir in hwmon_dirs {
            if let Some(t) = read_hwmon_dir_drive_temp(&dir) {
                return Some(t);
            }
        }
    }

    None
}

/// Attaches matching storage temperature readings onto physical drives by exact sysfs mapping.
pub fn attach_drive_temps(drives: &mut [StorageDrive], sensors: &[SensorReading]) {
    let mut matched_any = false;
    for drive in drives.iter_mut() {
        let temp = read_block_device_temp_c(&drive.device);
        if temp.is_some() {
            matched_any = true;
        }
        drive.temp_c = temp;
    }

    // Unambiguous single-drive fallback when sysfs device links aren't exposed
    if !matched_any && drives.len() == 1 {
        drives[0].temp_c = summarize_category_temp(sensors, SensorCategory::Storage);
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
    fn rc6_usage_calculation() {
        // 750ms idle out of 1000ms => 25% busy
        assert!((compute_rc6_usage_pct(1000, 1750, 1.0) - 25.0).abs() < 0.01);
        // 1000ms idle out of 1000ms => 0% busy
        assert!((compute_rc6_usage_pct(5000, 6000, 1.0) - 0.0).abs() < 0.01);
        // 0ms idle out of 1000ms => 100% busy
        assert!((compute_rc6_usage_pct(5000, 5000, 1.0) - 100.0).abs() < 0.01);
    }

    #[test]
    fn sysfs_path_validation() {
        assert!(is_allowed_sysfs_path(Path::new("/sys/class/hwmon/hwmon6/pwm1_enable")));
        assert!(is_allowed_sysfs_path(Path::new("/sys/class/hwmon/hwmon6/pwm1")));
        assert!(is_allowed_sysfs_path(Path::new(
            "/sys/class/platform-profile/platform-profile-0/profile"
        )));
        assert!(is_allowed_sysfs_path(Path::new(
            "/sys/firmware/acpi/platform_profile"
        )));
        assert!(!is_allowed_sysfs_path(Path::new("/etc/passwd")));
        assert!(!is_allowed_sysfs_path(Path::new(
            "/sys/class/hwmon/../../etc/shadow"
        )));
        assert!(!is_allowed_sysfs_path(Path::new(
            "/sys/class/hwmon/hwmon6/device/uevent"
        )));
        assert!(!is_allowed_sysfs_path(Path::new(
            "/sys/class/hwmon/hwmon6/temp1_input"
        )));
        assert!(!is_allowed_sysfs_path(Path::new(
            "/sys/class/platform-profile/platform-profile-0/choices"
        )));
        assert!(!is_allowed_sysfs_path(Path::new(
            "/sys/firmware/acpi/tables/DSDT"
        )));
        assert!(!is_allowed_sysfs_path(Path::new("relative/path")));
    }

    #[test]
    fn run_program_timeout_enforced() {
        let ok = run_program_with_timeout("echo", &["hello"], Duration::from_secs(2));
        assert_eq!(ok.as_deref(), Some("hello"));

        let timed_out = run_program_with_timeout("sleep", &["5"], Duration::from_millis(80));
        assert!(timed_out.is_none());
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
