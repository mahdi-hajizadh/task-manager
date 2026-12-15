use std::env;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use sysinfo::{Components, Disks, Networks, Pid, ProcessesToUpdate, Signal, System, Users};
use tauri::{AppHandle, Emitter};

use crate::hardware::{
    attach_drive_temps, collect_gpu_metrics, collect_sensors_and_fans, compute_disk_io,
    discover_gpus, get_battery_health, get_cpu_model, get_ram_details, get_storage_details,
    read_cpu_frequencies_mhz, read_proc_diskstats, read_thermal_profiles, run_program,
    set_fan_manual_pct, set_fan_mode, set_fan_profile_and_mode, set_thermal_profile,
    summarize_category_temp, DiskStatsSnapshot, GpuDiscovery, GpuRuntimeState,
};
use crate::models::{
    format_size, format_speed_mbs, BatteryHealth, CollectorCommand, GpuMetrics, HardwareTexts,
    MetricHistory, ProcessEntry, RamModule, SensorCategory, StorageDrive, SystemSnapshot,
};

const ACTION_MSG_TTL: Duration = Duration::from_secs(8);
const BATTERY_REFRESH_PERIOD: Duration = Duration::from_secs(5);
const USERS_REFRESH_PERIOD: Duration = Duration::from_secs(15);

pub struct CollectorHandle {
    pub snapshot: Arc<Mutex<Arc<SystemSnapshot>>>,
    pub tx: Mutex<Sender<CollectorCommand>>,
}

impl CollectorHandle {
    pub fn send(&self, cmd: CollectorCommand) -> Result<(), String> {
        self.tx
            .lock()
            .map_err(|_| "Collector channel lock poisoned".to_string())?
            .send(cmd)
            .map_err(|e| format!("Collector thread unavailable: {e}"))
    }

    pub fn current(&self) -> Arc<SystemSnapshot> {
        self.snapshot
            .lock()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::new(SystemSnapshot::default()))
    }
}

pub fn spawn_collector(app_handle: AppHandle, start_hidden: bool) -> CollectorHandle {
    let snapshot = Arc::new(Mutex::new(Arc::new(SystemSnapshot::default())));
    let snapshot_bg = Arc::clone(&snapshot);
    let (tx, rx) = mpsc::channel::<CollectorCommand>();
    let tx_bg = tx.clone();

    thread::spawn(move || {
        collector_loop(snapshot_bg, rx, tx_bg, app_handle, start_hidden);
    });

    CollectorHandle {
        snapshot,
        tx: Mutex::new(tx),
    }
}

struct CollectorState {
    sys: System,
    disks: Disks,
    networks: Networks,
    components: Components,
    users: Users,

    os_text: String,
    cpu_model: String,
    gpu_discovery: GpuDiscovery,
    gpu_runtime: GpuRuntimeState,
    ram_modules: Vec<RamModule>,
    storage_drives: Vec<StorageDrive>,
    battery: BatteryHealth,
    users_text: String,

    last_battery_check: Instant,
    last_users_check: Instant,
    prev_diskstats: DiskStatsSnapshot,
    prev_net_recv: u64,
    prev_net_sent: u64,
    last_sample_time: Instant,

    history: MetricHistory,
    interval: Duration,
    paused: bool,
    window_hidden: bool,
    force_refresh_once: bool,
    status_dirty: bool,
    action_msg: Option<(String, Instant)>,

    tx: Sender<CollectorCommand>,
    fan_op_in_flight: Arc<AtomicBool>,
}

impl CollectorState {
    fn new(tx: Sender<CollectorCommand>, start_hidden: bool) -> Self {
        let mut sys = System::new_all();
        sys.refresh_cpu_all();
        sys.refresh_memory();
        sys.refresh_processes(ProcessesToUpdate::All, true);

        let disks = Disks::new_with_refreshed_list();
        let networks = Networks::new_with_refreshed_list();
        let components = Components::new_with_refreshed_list();
        let users = Users::new_with_refreshed_list();

        let os_text = build_os_info();
        let cpu_model = get_cpu_model(&sys);
        let gpu_discovery = discover_gpus();
        let gpu_runtime = GpuRuntimeState::new();
        let ram_modules = get_ram_details();
        let storage_drives = get_storage_details();
        let battery = get_battery_health();
        let users_text = build_users_info(&users);

        let prev_diskstats = read_proc_diskstats();
        let prev_net_recv: u64 = networks.values().map(|d| d.total_received()).sum();
        let prev_net_sent: u64 = networks.values().map(|d| d.total_transmitted()).sum();
        let now = Instant::now();

        Self {
            sys,
            disks,
            networks,
            components,
            users,
            os_text,
            cpu_model,
            gpu_discovery,
            gpu_runtime,
            ram_modules,
            storage_drives,
            battery,
            users_text,
            last_battery_check: now,
            last_users_check: now,
            prev_diskstats,
            prev_net_recv,
            prev_net_sent,
            last_sample_time: now,
            history: MetricHistory::default(),
            interval: Duration::from_secs(2),
            paused: false,
            window_hidden: start_hidden,
            force_refresh_once: !start_hidden,
            status_dirty: false,
            action_msg: None,
            tx,
            fan_op_in_flight: Arc::new(AtomicBool::new(false)),
        }
    }

    fn set_action_msg(&mut self, msg: String) {
        self.action_msg = Some((msg, Instant::now()));
        self.status_dirty = true;
    }

    fn spawn_fan_worker(&mut self, task: impl FnOnce() -> Result<String, String> + Send + 'static) {
        if self
            .fan_op_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            self.set_action_msg("A fan speed change is already in progress...".to_string());
            return;
        }

        self.set_action_msg("Applying fan settings (waiting for authorization)...".to_string());
        let tx = self.tx.clone();
        let in_flight = Arc::clone(&self.fan_op_in_flight);
        thread::spawn(move || {
            let msg = match task() {
                Ok(ok) => ok,
                Err(err) => err,
            };
            in_flight.store(false, Ordering::SeqCst);
            let _ = tx.send(CollectorCommand::FanActionCompleted(msg));
        });
    }

    fn active_action_msg(&mut self) -> Option<String> {
        if let Some((msg, ts)) = &self.action_msg {
            if ts.elapsed() < ACTION_MSG_TTL {
                return Some(msg.clone());
            }
            self.action_msg = None;
        }
        None
    }

    fn reset_rate_baselines(&mut self) {
        self.networks.refresh(true);
        self.prev_net_recv = self.networks.values().map(|d| d.total_received()).sum();
        self.prev_net_sent = self.networks.values().map(|d| d.total_transmitted()).sum();
        self.prev_diskstats = read_proc_diskstats();
        self.gpu_runtime.seed_rc6_baselines();
        self.last_sample_time = Instant::now();
    }

    fn sample(&mut self, push_history: bool) -> SystemSnapshot {
        let now = Instant::now();
        let dt = now.duration_since(self.last_sample_time).as_secs_f32().max(0.1);
        self.last_sample_time = now;

        self.sys.refresh_cpu_all();
        self.sys.refresh_memory();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        self.disks.refresh(true);
        self.networks.refresh(true);
        self.components.refresh(true);

        if self.last_battery_check.elapsed() >= BATTERY_REFRESH_PERIOD {
            self.battery = get_battery_health();
            self.last_battery_check = Instant::now();
        }
        if self.last_users_check.elapsed() >= USERS_REFRESH_PERIOD {
            self.users = Users::new_with_refreshed_list();
            self.users_text = build_users_info(&self.users);
            self.last_users_check = Instant::now();
        }

        let cpu_usage_pct = self.sys.global_cpu_usage();
        let (cpu_freq_mhz, cpu_max_freq_mhz) = read_cpu_frequencies_mhz(&self.sys);
        let per_core_usage: Vec<f32> = self.sys.cpus().iter().map(|c| c.cpu_usage()).collect();
        let logical_cores = self.sys.cpus().len().max(1) as f32;

        let ram_total_bytes = self.sys.total_memory();
        let ram_used_bytes = self.sys.used_memory();
        let ram_pct = if ram_total_bytes > 0 {
            (ram_used_bytes as f64 / ram_total_bytes as f64 * 100.0) as f32
        } else {
            0.0
        };
        let swap_total_bytes = self.sys.total_swap();
        let swap_used_bytes = self.sys.used_swap();

        let gpus = collect_gpu_metrics(&self.gpu_discovery, &mut self.gpu_runtime, dt);
        let (sensors, fans) = collect_sensors_and_fans(&self.components, &gpus);
        let thermal_profiles = read_thermal_profiles();
        let cpu_temp_c = summarize_category_temp(&sensors, SensorCategory::Cpu);
        let storage_temp_c = summarize_category_temp(&sensors, SensorCategory::Storage);

        attach_drive_temps(&mut self.storage_drives, &sensors);

        let mut proc_delta_read: u64 = 0;
        let mut proc_delta_write: u64 = 0;
        let mut processes = Vec::with_capacity(self.sys.processes().len());

        for (pid, proc_info) in self.sys.processes() {
            let du = proc_info.disk_usage();
            proc_delta_read = proc_delta_read.saturating_add(du.read_bytes);
            proc_delta_write = proc_delta_write.saturating_add(du.written_bytes);

            let exe_path = proc_info
                .exe()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "N/A".to_string());

            let cmd_line = proc_info
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ");

            processes.push(ProcessEntry {
                pid: pid.as_u32(),
                name: proc_info.name().to_string_lossy().into_owned(),
                cpu_pct: (proc_info.cpu_usage() / logical_cores).clamp(0.0, 100.0),
                memory_bytes: proc_info.memory(),
                disk_read_bps: du.read_bytes as f32 / dt,
                disk_write_bps: du.written_bytes as f32 / dt,
                total_disk_read: du.total_read_bytes,
                total_disk_write: du.total_written_bytes,
                status: format!("{:?}", proc_info.status()),
                exe_path,
                cmd_line,
                run_time_secs: proc_info.run_time(),
            });
        }

        let curr_diskstats = read_proc_diskstats();
        let (disk_read_mbs, disk_write_mbs, disk_busy_pct) =
            if !curr_diskstats.devices.is_empty() && !self.prev_diskstats.devices.is_empty() {
                compute_disk_io(&self.prev_diskstats, &curr_diskstats, dt)
            } else {
                (
                    (proc_delta_read as f32 / (1024.0 * 1024.0)) / dt,
                    (proc_delta_write as f32 / (1024.0 * 1024.0)) / dt,
                    0.0,
                )
            };
        self.prev_diskstats = curr_diskstats;

        let curr_net_recv: u64 = self.networks.values().map(|d| d.total_received()).sum();
        let curr_net_sent: u64 = self.networks.values().map(|d| d.total_transmitted()).sum();
        let net_down_mbs =
            (curr_net_recv.saturating_sub(self.prev_net_recv) as f32 / (1024.0 * 1024.0)) / dt;
        let net_up_mbs =
            (curr_net_sent.saturating_sub(self.prev_net_sent) as f32 / (1024.0 * 1024.0)) / dt;
        self.prev_net_recv = curr_net_recv;
        self.prev_net_sent = curr_net_sent;

        let root_disk_pct = root_disk_usage_percent(&self.disks);

        if push_history {
            self.history.push_sample(
                cpu_usage_pct,
                cpu_temp_c,
                &gpus,
                ram_pct,
                disk_busy_pct,
                disk_read_mbs,
                disk_write_mbs,
                net_down_mbs,
                net_up_mbs,
            );
        }

        let hardware_texts = HardwareTexts {
            os_text: self.os_text.clone(),
            cpu_text: build_cpu_info(
                &self.sys,
                &self.cpu_model,
                cpu_temp_c,
                cpu_freq_mhz,
                cpu_max_freq_mhz,
            ),
            ram_text: build_ram_info(&self.sys, &self.ram_modules),
            gpu_text: build_gpu_info(&gpus),
            disk_text: build_disk_info(
                &self.disks,
                &self.storage_drives,
                storage_temp_c,
                disk_busy_pct,
                disk_read_mbs,
                disk_write_mbs,
            ),
            network_text: build_network_info(&self.networks),
            battery_text: build_battery_info(&self.battery),
            users_text: self.users_text.clone(),
        };

        let last_action_msg = self.active_action_msg();

        SystemSnapshot {
            cpu_model: self.cpu_model.clone(),
            cpu_usage_pct,
            cpu_freq_mhz,
            cpu_max_freq_mhz,
            cpu_temp_c,
            per_core_usage,
            gpus,
            ram_used_bytes,
            ram_total_bytes,
            ram_pct,
            swap_used_bytes,
            swap_total_bytes,
            root_disk_pct,
            disk_busy_pct,
            disk_read_mbs,
            disk_write_mbs,
            storage_temp_c,
            net_down_mbs,
            net_up_mbs,
            battery: self.battery.clone(),
            sensors,
            fans,
            thermal_profiles,
            processes,
            history: self.history.clone(),
            hardware_texts,
            uptime_secs: System::uptime(),
            last_updated: Local::now().format("%H:%M:%S").to_string(),
            last_action_msg,
        }
    }

    fn handle_command(&mut self, cmd: CollectorCommand) {
        match cmd {
            CollectorCommand::RefreshStaticHardware => {
                self.gpu_discovery = discover_gpus();
                self.ram_modules = get_ram_details();
                self.storage_drives = get_storage_details();
                self.battery = get_battery_health();
                self.last_battery_check = Instant::now();
                self.users = Users::new_with_refreshed_list();
                self.users_text = build_users_info(&self.users);
                self.last_users_check = Instant::now();
                self.set_action_msg(format!(
                    "Hardware refreshed at {}",
                    Local::now().format("%H:%M:%S")
                ));
                self.force_refresh_once = true;
            }
            CollectorCommand::TerminateProcess(pid_num) => {
                let pid = Pid::from_u32(pid_num);
                let msg = if let Some(proc_ref) = self.sys.process(pid) {
                    let name = proc_ref.name().to_string_lossy().into_owned();
                    match proc_ref.kill_with(Signal::Term) {
                        Some(true) => format!("Sent SIGTERM to PID {pid_num} ({name})"),
                        Some(false) => {
                            format!("Failed to terminate PID {pid_num} ({name}) — permission denied?")
                        }
                        None => format!("SIGTERM unsupported for PID {pid_num} ({name})"),
                    }
                } else {
                    format!("PID {pid_num} is no longer running")
                };
                self.set_action_msg(msg);
                self.force_refresh_once = true;
            }
            CollectorCommand::KillProcess(pid_num) => {
                let pid = Pid::from_u32(pid_num);
                let msg = if let Some(proc_ref) = self.sys.process(pid) {
                    let name = proc_ref.name().to_string_lossy().into_owned();
                    if proc_ref.kill() {
                        format!("Force killed PID {pid_num} ({name})")
                    } else {
                        format!("Failed to kill PID {pid_num} ({name}) — permission denied?")
                    }
                } else {
                    format!("PID {pid_num} is no longer running")
                };
                self.set_action_msg(msg);
                self.force_refresh_once = true;
            }
            CollectorCommand::SetFanMode {
                hwmon_path,
                pwm_index,
                mode,
            } => {
                self.spawn_fan_worker(move || set_fan_mode(&hwmon_path, pwm_index, mode));
            }
            CollectorCommand::SetFanProfileAndMode {
                hwmon_path,
                pwm_index,
                mode,
                profile_path,
                profile,
            } => {
                self.spawn_fan_worker(move || {
                    set_fan_profile_and_mode(
                        &hwmon_path,
                        pwm_index,
                        mode,
                        profile_path.as_deref(),
                        profile.as_deref(),
                    )
                });
            }
            CollectorCommand::SetFanManualPct {
                hwmon_path,
                pwm_index,
                pwm_max,
                pct,
            } => {
                self.spawn_fan_worker(move || {
                    set_fan_manual_pct(&hwmon_path, pwm_index, pwm_max, pct)
                });
            }
            CollectorCommand::SetThermalProfile { path, profile } => {
                self.spawn_fan_worker(move || set_thermal_profile(&path, &profile));
            }
            CollectorCommand::FanActionCompleted(msg) => {
                self.set_action_msg(msg);
                if !self.window_hidden {
                    self.force_refresh_once = true;
                }
            }
            CollectorCommand::SetInterval(dur) => {
                self.interval = dur;
            }
            CollectorCommand::SetPaused(p) => {
                if self.paused && !p {
                    self.reset_rate_baselines();
                }
                self.paused = p;
            }
            CollectorCommand::SetWindowHidden(hidden) => {
                if self.window_hidden && !hidden {
                    self.window_hidden = false;
                    self.reset_rate_baselines();
                    self.force_refresh_once = true;
                } else {
                    self.window_hidden = hidden;
                }
            }
        }
    }
}

fn collector_loop(
    snapshot_lock: Arc<Mutex<Arc<SystemSnapshot>>>,
    rx: Receiver<CollectorCommand>,
    tx: Sender<CollectorCommand>,
    app_handle: AppHandle,
    start_hidden: bool,
) {
    let mut state = CollectorState::new(tx, start_hidden);
    if !start_hidden {
        thread::sleep(Duration::from_millis(250));
    }

    loop {
        if !state.window_hidden {
            if !state.paused || state.force_refresh_once {
                let push_history = !state.paused;
                state.force_refresh_once = false;
                state.status_dirty = false;
                let new_snapshot = Arc::new(state.sample(push_history));
                if let Ok(mut guard) = snapshot_lock.lock() {
                    *guard = Arc::clone(&new_snapshot);
                }
                let _ = app_handle.emit("telemetry-update", new_snapshot.as_ref());
            } else if state.status_dirty
                || (state.action_msg.is_some() && state.active_action_msg().is_none())
            {
                state.status_dirty = false;
                let active_msg = state.active_action_msg();
                if let Ok(mut guard) = snapshot_lock.lock() {
                    let mut updated = (**guard).clone();
                    updated.last_action_msg = active_msg;
                    let arc = Arc::new(updated);
                    *guard = Arc::clone(&arc);
                    let _ = app_handle.emit("telemetry-update", arc.as_ref());
                }
            }
        }

        let wait_time = if state.window_hidden {
            Duration::from_secs(2)
        } else if state.paused {
            Duration::from_millis(250)
        } else {
            state.interval
        };

        match rx.recv_timeout(wait_time) {
            Ok(cmd) => {
                state.handle_command(cmd);
                while let Ok(extra) = rx.try_recv() {
                    state.handle_command(extra);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

// ---------------------------------------------------------------------------
// Hardware Info text builders
// ---------------------------------------------------------------------------

fn root_disk_usage_percent(disks: &Disks) -> f32 {
    let primary = disks
        .iter()
        .find(|d| d.mount_point().to_string_lossy() == "/")
        .or_else(|| disks.iter().find(|d| d.total_space() > 0));

    if let Some(disk) = primary {
        let total = disk.total_space();
        let avail = disk.available_space();
        if total > 0 {
            let used = total.saturating_sub(avail);
            return (used as f64 / total as f64 * 100.0) as f32;
        }
    }
    0.0
}

fn build_os_info() -> String {
    let os_name = System::name().unwrap_or_else(|| env::consts::OS.to_string());
    let hostname = System::host_name().unwrap_or_else(|| "Unknown".to_string());
    let release = System::kernel_version().unwrap_or_else(|| "Unknown".to_string());
    let full_version = System::long_os_version()
        .or_else(System::os_version)
        .unwrap_or_else(|| "Unknown".to_string());
    let arch = env::consts::ARCH;

    let boot_ts = System::boot_time() as i64;
    let boot_time = DateTime::from_timestamp(boot_ts, 0)
        .map(|dt| {
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown".to_string());

    format!(
        "OS               : {os_name}\n\
         Hostname         : {hostname}\n\
         Kernel Release   : {release}\n\
         Distribution     : {full_version}\n\
         Architecture     : {arch}\n\
         Runtime          : Rust + Tauri v2 (Linux-native)\n\
         Boot Time        : {boot_time}\n"
    )
}

fn build_cpu_info(
    sys: &System,
    cpu_model: &str,
    cpu_temp: Option<f32>,
    avg_freq_mhz: u64,
    max_freq_mhz: u64,
) -> String {
    let physical = sys
        .physical_core_count()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "N/A".to_string());
    let logical = sys.cpus().len();

    let mut lines = vec![
        format!("CPU Model         : {cpu_model}"),
        format!("Physical Cores    : {physical}"),
        format!("Logical Cores     : {logical}"),
        format!(
            "Temperature       : {}",
            cpu_temp
                .map(|t| format!("{t:.1} °C"))
                .unwrap_or_else(|| "N/A".to_string())
        ),
    ];

    if avg_freq_mhz > 0 {
        lines.push(format!("Average Frequency : {avg_freq_mhz} MHz"));
        lines.push(format!("Max Core Freq     : {max_freq_mhz} MHz"));
    }

    lines.push(format!("Total Usage       : {:.1}%", sys.global_cpu_usage()));
    lines.push("\nPer Core Usage:".to_string());

    for (i, cpu) in sys.cpus().iter().enumerate() {
        lines.push(format!(
            "  Core {i:<2}: {:>5.1}%  ({} MHz)",
            cpu.cpu_usage(),
            cpu.frequency()
        ));
    }

    lines.join("\n")
}

fn build_ram_info(sys: &System, modules: &[RamModule]) -> String {
    let total = sys.total_memory();
    let avail = sys.available_memory();
    let used = sys.used_memory();
    let mem_pct = if total > 0 {
        used as f64 / total as f64 * 100.0
    } else {
        0.0
    };

    let swap_total = sys.total_swap();
    let swap_used = sys.used_swap();
    let swap_pct = if swap_total > 0 {
        swap_used as f64 / swap_total as f64 * 100.0
    } else {
        0.0
    };

    let mut lines = vec![
        "=== RAM SUMMARY ===".to_string(),
        format!("Total             : {}", format_size(Some(total), "B")),
        format!("Available         : {}", format_size(Some(avail), "B")),
        format!("Used              : {}", format_size(Some(used), "B")),
        format!("Usage             : {mem_pct:.1}%"),
        String::new(),
        format!("Swap Total        : {}", format_size(Some(swap_total), "B")),
        format!("Swap Used         : {}", format_size(Some(swap_used), "B")),
        format!("Swap Usage        : {swap_pct:.1}%"),
        String::new(),
        "=== PHYSICAL RAM MODULES ===".to_string(),
    ];

    if modules.is_empty() {
        lines.push(
            "Detailed physical RAM modules: N/A (dmidecode requires root privileges on Linux)"
                .to_string(),
        );
        return lines.join("\n");
    }

    lines.push(format!("Modules Detected  : {}", modules.len()));
    lines.push(String::new());

    for (idx, m) in modules.iter().enumerate() {
        lines.push(format!("[RAM Module {}]", idx + 1));
        lines.push(format!("Slot              : {}", m.slot));
        lines.push(format!("Capacity          : {}", m.capacity));
        lines.push(format!("Type              : {}", m.ram_type));
        lines.push(format!("Speed             : {}", m.speed));
        lines.push(format!("Manufacturer      : {}", m.manufacturer));
        lines.push(format!("Part Number       : {}", m.part_number));
        lines.push(String::new());
    }

    lines.join("\n")
}

fn build_gpu_info(gpus: &[GpuMetrics]) -> String {
    let mut lines = vec![
        format!("=== GPU DETAILS ({} detected) ===", gpus.len()),
        String::new(),
    ];

    for (idx, gpu) in gpus.iter().enumerate() {
        lines.push(format!("[GPU {} — {}]", idx + 1, gpu.vendor));
        lines.push(format!("Model             : {}", gpu.name));
        lines.push(format!(
            "Utilization       : {}",
            gpu.usage_pct
                .map(|v| format!("{v:.1}%"))
                .unwrap_or_else(|| "N/A".to_string())
        ));
        lines.push(format!(
            "Temperature       : {}",
            gpu.temp_c
                .map(|t| format!("{t:.1} °C"))
                .unwrap_or_else(|| "N/A".to_string())
        ));
        let clock_str = match (gpu.clock_mhz, gpu.max_clock_mhz) {
            (Some(c), Some(m)) => format!("{c} MHz (Max {m} MHz)"),
            (Some(c), None) => format!("{c} MHz"),
            (None, Some(m)) => format!("N/A (Max {m} MHz)"),
            (None, None) => "N/A".to_string(),
        };
        lines.push(format!("Core Clock        : {clock_str}"));
        let vram_str = match (gpu.vram_used_mb, gpu.vram_total_mb) {
            (Some(u), Some(t)) => {
                format!("{u} MB / {t} MB ({:.1}%)", u as f64 / t.max(1) as f64 * 100.0)
            }
            (None, Some(t)) => format!("{t} MB total"),
            _ => "Shared System RAM / N/A".to_string(),
        };
        lines.push(format!("VRAM              : {vram_str}"));
        lines.push(format!(
            "Fan Speed         : {}",
            gpu.fan_pct
                .map(|f| format!("{f:.0}%"))
                .unwrap_or_else(|| "N/A".to_string())
        ));
        lines.push(format!(
            "Power Draw        : {}",
            gpu.power_w
                .map(|w| format!("{w:.1} W"))
                .unwrap_or_else(|| "N/A".to_string())
        ));
        lines.push(String::new());
    }

    lines.join("\n")
}

fn build_disk_info(
    disks: &Disks,
    drives: &[StorageDrive],
    storage_temp: Option<f32>,
    disk_busy_pct: f32,
    disk_read_mbs: f32,
    disk_write_mbs: f32,
) -> String {
    let mut lines = vec![
        "=== STORAGE / ROM LIVE ACTIVITY ===".to_string(),
        format!("Disk Active / Busy : {disk_busy_pct:.1}%"),
        format!("Read Throughput    : {}", format_speed_mbs(disk_read_mbs)),
        format!("Write Throughput   : {}", format_speed_mbs(disk_write_mbs)),
        format!(
            "Max Drive Temp     : {}",
            storage_temp
                .map(|t| format!("{t:.1} °C"))
                .unwrap_or_else(|| "N/A".to_string())
        ),
        String::new(),
        "=== PHYSICAL DRIVES ===".to_string(),
        String::new(),
    ];

    if !drives.is_empty() {
        for (idx, drive) in drives.iter().enumerate() {
            lines.push(format!("[Drive {}]", idx + 1));
            lines.push(format!("Device            : {}", drive.device));
            lines.push(format!("Model             : {}", drive.model));
            lines.push(format!("Type              : {}", drive.drive_type));
            lines.push(format!("Interface         : {}", drive.interface));
            lines.push(format!("Capacity          : {}", drive.capacity));
            lines.push(format!(
                "Temperature       : {}",
                drive
                    .temp_c
                    .map(|t| format!("{t:.1} °C"))
                    .unwrap_or_else(|| "N/A".to_string())
            ));
            lines.push(String::new());
        }
    } else {
        lines.push("Physical drive information: N/A".to_string());
        lines.push(String::new());
    }

    lines.push("=== MOUNTED PARTITIONS ===".to_string());
    lines.push(String::new());

    for disk in disks {
        let total = disk.total_space();
        let free = disk.available_space();
        let used = total.saturating_sub(free);
        let pct = if total > 0 {
            used as f64 / total as f64 * 100.0
        } else {
            0.0
        };

        lines.push(format!("Device      : {}", disk.name().to_string_lossy()));
        lines.push(format!("Mountpoint  : {}", disk.mount_point().display()));
        lines.push(format!(
            "File System : {}",
            disk.file_system().to_string_lossy()
        ));
        lines.push(format!("  Total  : {}", format_size(Some(total), "B")));
        lines.push(format!("  Used   : {}", format_size(Some(used), "B")));
        lines.push(format!("  Free   : {}", format_size(Some(free), "B")));
        lines.push(format!("  Usage  : {pct:.1}%"));
        lines.push(String::new());
    }

    lines.join("\n")
}

fn build_network_info(networks: &Networks) -> String {
    let mut lines = Vec::new();
    let hostname = System::host_name().unwrap_or_else(|| "Unknown".to_string());
    lines.push(format!("Hostname   : {hostname}"));

    let mut local_ip: Option<String> = None;
    let mut primary_mac: Option<String> = None;

    for data in networks.values() {
        if local_ip.is_none() {
            for net in data.ip_networks() {
                if let IpAddr::V4(v4) = net.addr {
                    if !v4.is_loopback() {
                        local_ip = Some(v4.to_string());
                        break;
                    }
                }
            }
        }
        if primary_mac.is_none() {
            let mac = data.mac_address().to_string();
            if mac != "00:00:00:00:00:00" {
                primary_mac = Some(mac);
            }
        }
    }

    lines.push(format!(
        "Local IP   : {}",
        local_ip.unwrap_or_else(|| "N/A".to_string())
    ));
    lines.push(format!(
        "MAC Address: {}\n",
        primary_mac.unwrap_or_else(|| "N/A".to_string())
    ));

    let mut total_recv: u64 = 0;
    let mut total_sent: u64 = 0;

    for (name, data) in networks {
        total_recv = total_recv.saturating_add(data.total_received());
        total_sent = total_sent.saturating_add(data.total_transmitted());

        lines.push(format!("Interface: {name}"));
        for net in data.ip_networks() {
            if let IpAddr::V4(v4) = net.addr {
                lines.push(format!("  IP  : {v4}"));
            }
        }
        let mac = data.mac_address().to_string();
        if mac != "00:00:00:00:00:00" {
            lines.push(format!("  MAC : {mac}"));
        }
        lines.push(String::new());
    }

    lines.push(format!(
        "Total Received: {}",
        format_size(Some(total_recv), "B")
    ));
    lines.push(format!(
        "Total Sent    : {}",
        format_size(Some(total_sent), "B")
    ));

    lines.join("\n")
}

fn build_battery_info(bat: &BatteryHealth) -> String {
    let charge_str = bat
        .charge_pct
        .map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "N/A".to_string());
    let health_str = bat
        .health_pct
        .map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "N/A".to_string());
    let cycles_str = bat
        .cycle_count
        .map(|v| v.to_string())
        .unwrap_or_else(|| "N/A".to_string());
    let power_str = bat
        .power_w
        .map(|w| format!("{w:.2} W"))
        .unwrap_or_else(|| "N/A".to_string());
    let limit_str = bat
        .charge_limit_pct
        .map(|l| format!("{l}%"))
        .unwrap_or_else(|| "None / N/A".to_string());

    let mut lines = vec![
        "=== BATTERY ===".to_string(),
        format!("Status            : {}", bat.status),
        format!("Charge Level      : {charge_str}"),
        format!("Battery Health    : {health_str}"),
        format!("Power Rate        : {power_str}"),
        format!("Charge Limit      : {limit_str}"),
        format!("Cycle Count       : {cycles_str}"),
    ];

    if let Some(mfr) = &bat.manufacturer {
        lines.push(format!("Manufacturer      : {mfr}"));
    }
    if let Some(model) = &bat.model {
        lines.push(format!("Model             : {model}"));
    }

    lines.push(String::new());
    lines.push("Health = Full Charge Capacity / Design Capacity.".to_string());
    lines.join("\n")
}

fn build_users_info(users: &Users) -> String {
    let mut lines = Vec::new();

    if let Some(out) = run_program("who", &[]) {
        for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 {
                let user = parts[0];
                let terminal = parts[1];
                let login = parts[2..].join(" ");
                lines.push(format!(
                    "User: {user} | Terminal: {terminal} | Login: {login}"
                ));
            }
        }
    }

    if lines.is_empty() {
        for user in users {
            lines.push(format!("User: {}", user.name()));
        }
    }

    if lines.is_empty() {
        lines.push("No active users found.".to_string());
    }

    lines.join("\n")
}
