use std::env;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ksni::blocking::TrayMethods;
use ksni::menu::{StandardItem, SubMenu};
use ksni::{Icon, MenuItem, ToolTip, Tray};
use sysinfo::{Components, Disks, System};

use crate::hardware::{
    collect_gpu_metrics, collect_sensors_and_fans, compute_disk_io, discover_gpus,
    read_proc_diskstats, read_thermal_profiles, set_fan_profile_and_mode, set_thermal_profile,
    summarize_category_temp, GpuRuntimeState,
};
use crate::models::{FanReading, GpuMetrics, SensorCategory, ThermalProfile};

#[derive(Clone, Debug, Default)]
struct TrayStats {
    cpu_pct: f32,
    cpu_temp_c: Option<f32>,
    ram_pct: f32,
    disk_busy_pct: f32,
    storage_temp_c: Option<f32>,
    gpus: Vec<GpuMetrics>,
    fans: Vec<FanReading>,
    thermal_profiles: Vec<ThermalProfile>,
}

struct TaskManagerTray {
    stats: TrayStats,
    running: Arc<AtomicBool>,
}

fn spawn_self(args: &[&str]) {
    if let Ok(exe) = env::current_exe() {
        let _ = Command::new(exe).args(args).spawn();
    }
}

/// Builds a crisp 24x24 ARGB32 monochrome gauge icon for the Linux top bar.
fn build_tray_icon_pixmap() -> Icon {
    let size: i32 = 24;
    let mut data = vec![0u8; (size * size * 4) as usize];

    let set_px = |buf: &mut [u8], x: i32, y: i32, a: u8, r: u8, g: u8, b: u8| {
        if x >= 0 && x < size && y >= 0 && y < size {
            let idx = ((y * size + x) * 4) as usize;
            buf[idx] = a;
            buf[idx + 1] = r;
            buf[idx + 2] = g;
            buf[idx + 3] = b;
        }
    };

    let cx = 11.5_f32;
    let cy = 12.5_f32;

    // Outer open arc (speedometer/gauge ring)
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            // Skip bottom cutout (y > cy + 5.0)
            if (7.2..=9.8).contains(&dist) && dy < 5.5 {
                set_px(&mut data, x, y, 255, 240, 244, 248);
            }
        }
    }

    // Center hub + needle pointing toward upper-right
    for y in 10..=14 {
        for x in 10..=13 {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            if dx * dx + dy * dy <= 4.0 {
                set_px(&mut data, x, y, 255, 0, 210, 160);
            }
        }
    }
    for step in 0..7 {
        let nx = (cx + step as f32 * 0.85).round() as i32;
        let ny = (cy - step as f32 * 0.85).round() as i32;
        set_px(&mut data, nx, ny, 255, 0, 220, 170);
        set_px(&mut data, nx, ny + 1, 255, 0, 220, 170);
    }

    Icon {
        width: size,
        height: size,
        data,
    }
}

impl Tray for TaskManagerTray {
    fn id(&self) -> String {
        "rust-task-manager".to_string()
    }

    fn title(&self) -> String {
        "System Task Manager".to_string()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![build_tray_icon_pixmap()]
    }

    fn tool_tip(&self) -> ToolTip {
        let cpu_t = self
            .stats
            .cpu_temp_c
            .map(|t| format!(" · {t:.0}°C"))
            .unwrap_or_default();
        let fan_s = self
            .stats
            .fans
            .first()
            .map(|f| format!(" | Fan: {} RPM", f.rpm))
            .unwrap_or_default();
        ToolTip {
            title: "System Task Manager".to_string(),
            description: format!(
                "CPU: {:.0}%{cpu_t} | RAM: {:.0}%{fan_s}",
                self.stats.cpu_pct, self.stats.ram_pct
            ),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        spawn_self(&["--panel"]);
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        spawn_self(&[]);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: "Open Control Center".to_string(),
                activate: Box::new(|_| spawn_self(&["--panel"])),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Open Full Task Manager".to_string(),
                activate: Box::new(|_| spawn_self(&[])),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];

        // Live telemetry readout
        let cpu_temp = self
            .stats
            .cpu_temp_c
            .map(|t| format!(" · {t:.0}°C"))
            .unwrap_or_default();
        items.push(
            StandardItem {
                label: format!("CPU: {:.1}%{cpu_temp}", self.stats.cpu_pct),
                enabled: false,
                ..Default::default()
            }
            .into(),
        );

        for (i, gpu) in self.stats.gpus.iter().enumerate() {
            let usage = gpu
                .usage_pct
                .map(|u| format!("{u:.0}%"))
                .unwrap_or_else(|| "N/A".to_string());
            let detail = gpu
                .temp_c
                .map(|t| format!(" · {t:.0}°C"))
                .or_else(|| gpu.clock_mhz.map(|c| format!(" · {c} MHz")))
                .unwrap_or_default();
            items.push(
                StandardItem {
                    label: format!("GPU {} ({}): {usage}{detail}", i + 1, gpu.vendor),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }

        let disk_t = self
            .stats
            .storage_temp_c
            .map(|t| format!(" · {t:.0}°C"))
            .unwrap_or_default();
        items.push(
            StandardItem {
                label: format!(
                    "RAM: {:.1}%  |  Disk Busy: {:.0}%{disk_t}",
                    self.stats.ram_pct, self.stats.disk_busy_pct
                ),
                enabled: false,
                ..Default::default()
            }
            .into(),
        );

        if let Some(fan) = self.stats.fans.first() {
            items.push(
                StandardItem {
                    label: format!("Fan ({}): {} RPM [{}]", fan.label, fan.rpm, fan.mode_label()),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }

        // Quick Fan Speed submenu
        let fan_ctrl = self.stats.fans.iter().find(|f| f.pwm_index.is_some()).cloned();
        let prof_ctrl = self.stats.thermal_profiles.first().cloned();
        if fan_ctrl.is_some() || prof_ctrl.is_some() {
            items.push(MenuItem::Separator);
            let mut fan_submenu: Vec<MenuItem<Self>> = Vec::new();

            if let Some(prof) = &prof_ctrl {
                for choice in &prof.choices {
                    let is_active = choice == &prof.current
                        && fan_ctrl
                            .as_ref()
                            .map(|f| f.pwm_enable != Some(0))
                            .unwrap_or(true);
                    let marker = if is_active { "● " } else { "  " };
                    let choice_clone = choice.clone();
                    let prof_path = prof.path.clone();
                    let fan_clone = fan_ctrl.clone();
                    fan_submenu.push(
                        StandardItem {
                            label: format!("{marker}{}", choice.to_uppercase()),
                            activate: Box::new(move |_| {
                                let ch = choice_clone.clone();
                                let pp = prof_path.clone();
                                let fc = fan_clone.clone();
                                thread::spawn(move || {
                                    if let Some(f) = fc {
                                        if let Some(idx) = f.pwm_index {
                                            let _ = set_fan_profile_and_mode(
                                                &f.hwmon_path,
                                                idx,
                                                2,
                                                Some(&pp),
                                                Some(&ch),
                                            );
                                            return;
                                        }
                                    }
                                    let _ = set_thermal_profile(&pp, &ch);
                                });
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
            }

            if let Some(fan) = &fan_ctrl {
                if let Some(idx) = fan.pwm_index {
                    let is_full = fan.pwm_enable == Some(0);
                    let marker = if is_full { "● " } else { "  " };
                    let hp = fan.hwmon_path.clone();
                    fan_submenu.push(
                        StandardItem {
                            label: format!("{marker}FULL SPEED (100%)"),
                            activate: Box::new(move |_| {
                                let path = hp.clone();
                                thread::spawn(move || {
                                    let _ = set_fan_profile_and_mode(&path, idx, 0, None, None);
                                });
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
            }

            if !fan_submenu.is_empty() {
                items.push(
                    SubMenu {
                        label: "Fan Speed".to_string(),
                        submenu: fan_submenu,
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit Tray".to_string(),
                activate: Box::new(|this: &mut Self| {
                    this.running.store(false, Ordering::SeqCst);
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

pub fn run_tray_daemon() -> Result<(), String> {
    let running = Arc::new(AtomicBool::new(true));
    let tray = TaskManagerTray {
        stats: TrayStats::default(),
        running: Arc::clone(&running),
    };

    let handle = tray
        .spawn()
        .map_err(|e| format!("Failed to register Linux system tray icon (StatusNotifierItem): {e}"))?;

    let mut sys = System::new();
    sys.refresh_cpu_all();
    sys.refresh_memory();

    let mut components = Components::new_with_refreshed_list();
    let _disks = Disks::new_with_refreshed_list();
    let gpu_discovery = discover_gpus();
    let mut gpu_runtime = GpuRuntimeState::new();
    let mut prev_diskstats = read_proc_diskstats();
    let mut last_time = Instant::now();

    thread::sleep(Duration::from_millis(250));

    while running.load(Ordering::SeqCst) {
        let now = Instant::now();
        let dt = now.duration_since(last_time).as_secs_f32().max(0.1);
        last_time = now;

        sys.refresh_cpu_all();
        sys.refresh_memory();
        components.refresh(true);

        let cpu_pct = sys.global_cpu_usage();
        let ram_total = sys.total_memory();
        let ram_pct = if ram_total > 0 {
            (sys.used_memory() as f64 / ram_total as f64 * 100.0) as f32
        } else {
            0.0
        };

        let gpus = collect_gpu_metrics(&gpu_discovery, &mut gpu_runtime, dt);
        let (sensors, fans) = collect_sensors_and_fans(&components, &gpus);
        let thermal_profiles = read_thermal_profiles();
        let cpu_temp_c = summarize_category_temp(&sensors, SensorCategory::Cpu);
        let storage_temp_c = summarize_category_temp(&sensors, SensorCategory::Storage);

        let curr_diskstats = read_proc_diskstats();
        let (_, _, disk_busy_pct) = compute_disk_io(&prev_diskstats, &curr_diskstats, dt);
        prev_diskstats = curr_diskstats;

        let new_stats = TrayStats {
            cpu_pct,
            cpu_temp_c,
            ram_pct,
            disk_busy_pct,
            storage_temp_c,
            gpus,
            fans,
            thermal_profiles,
        };

        let _ = handle.update(|t| {
            t.stats = new_stats;
        });

        for _ in 0..25 {
            if !running.load(Ordering::SeqCst) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    handle.shutdown();
    Ok(())
}
