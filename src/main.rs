//! Linux-native Rust Task Manager & Hardware Monitor
//!
//! Modes:
//!   rust_task_manager               Launch full Task Manager window (1240x820)
//!   rust_task_manager --panel       Launch compact macOS-style Control Center panel (440x700)
//!   rust_task_manager --tray        Run background top-bar System Tray icon (StatusNotifierItem)
//!   rust_task_manager --set-fan <level>
//!                                   Set fan speed level: quiet | balanced | performance | full | auto

mod collector;
mod hardware;
mod models;
mod tray;
mod ui;

use std::env;
use std::process;

use eframe::egui;
use sysinfo::Components;

use hardware::{
    collect_sensors_and_fans, read_thermal_profiles, set_fan_profile_and_mode, set_thermal_profile,
};
use ui::{TaskManagerApp, WindowMode};

fn run_set_fan_cli(level: &str) -> Result<String, String> {
    let normalized = level.trim().to_ascii_lowercase();
    let components = Components::new_with_refreshed_list();
    let (_, fans) = collect_sensors_and_fans(&components, &[]);
    let profiles = read_thermal_profiles();

    let fan = fans.iter().find(|f| f.pwm_index.is_some());
    let profile = profiles.first();

    match normalized.as_str() {
        "full" | "max" | "100" => {
            if let Some(f) = fan {
                if let Some(idx) = f.pwm_index {
                    return set_fan_profile_and_mode(&f.hwmon_path, idx, 0, None, None);
                }
            }
            Err("No controllable hwmon fan found for Full Speed mode".to_string())
        }
        "auto" => {
            if let Some(f) = fan {
                if let Some(idx) = f.pwm_index {
                    return set_fan_profile_and_mode(&f.hwmon_path, idx, 2, None, None);
                }
            }
            Err("No controllable hwmon fan found for Auto mode".to_string())
        }
        other => {
            let prof = profile.ok_or_else(|| "No platform thermal profile found".to_string())?;
            if let Some(f) = fan {
                if let Some(idx) = f.pwm_index {
                    return set_fan_profile_and_mode(
                        &f.hwmon_path,
                        idx,
                        2,
                        Some(&prof.path),
                        Some(other),
                    );
                }
            }
            set_thermal_profile(&prof.path, other)
        }
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "System Task Manager (Linux-native)\n\n\
             USAGE:\n\
               rust_task_manager                  Open full Task Manager window\n\
               rust_task_manager --panel          Open macOS-style Control Center panel\n\
               rust_task_manager --tray           Run top-bar System Tray icon in background\n\
               rust_task_manager --set-fan <lvl>  Apply fan level (quiet|balanced|performance|full|auto)\n"
        );
        return Ok(());
    }

    if let Some(pos) = args.iter().position(|a| a == "--set-fan") {
        let Some(level) = args.get(pos + 1) else {
            eprintln!("Error: --set-fan requires a level (quiet|balanced|performance|full|auto)");
            process::exit(2);
        };
        match run_set_fan_cli(level) {
            Ok(msg) => {
                println!("{msg}");
                return Ok(());
            }
            Err(err) => {
                eprintln!("{err}");
                process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--tray") {
        if let Err(err) = tray::run_tray_daemon() {
            eprintln!("{err}");
            process::exit(1);
        }
        return Ok(());
    }

    let start_panel = args.iter().any(|a| a == "--panel");
    let (init_size, min_size, title, mode) = if start_panel {
        (
            [440.0, 710.0],
            [380.0, 540.0],
            "Control Center — System Monitor",
            WindowMode::ControlCenter,
        )
    } else {
        (
            [1240.0, 820.0],
            [960.0, 680.0],
            "System Task Manager",
            WindowMode::Full,
        )
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(init_size)
            .with_min_inner_size(min_size)
            .with_app_id("rust-task-manager"),
        ..Default::default()
    };

    eframe::run_native(
        title,
        options,
        Box::new(move |cc| Ok(Box::new(TaskManagerApp::new_with_mode(cc, mode)))),
    )
}
