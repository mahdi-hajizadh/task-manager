pub mod collector;
pub mod hardware;
pub mod models;

use std::time::Duration;

use sysinfo::Components;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, LogicalSize, Manager, Size, State};

use collector::{spawn_collector, CollectorHandle};
use hardware::{
    collect_sensors_and_fans, read_thermal_profiles, set_fan_profile_and_mode, set_thermal_profile,
};
use models::{CollectorCommand, SystemSnapshot};

pub struct InitialMode(pub String);

// ---------------------------------------------------------------------------
// Tauri IPC commands called by the React macOS UI
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_snapshot(collector: State<'_, CollectorHandle>) -> SystemSnapshot {
    (*collector.current()).clone()
}

#[tauri::command]
fn get_initial_mode(mode: State<'_, InitialMode>) -> String {
    mode.0.clone()
}

#[tauri::command]
fn refresh_hardware(collector: State<'_, CollectorHandle>) -> Result<(), String> {
    collector.send(CollectorCommand::RefreshStaticHardware)
}

#[tauri::command]
fn terminate_process(pid: u32, collector: State<'_, CollectorHandle>) -> Result<(), String> {
    collector.send(CollectorCommand::TerminateProcess(pid))
}

#[tauri::command]
fn kill_process(pid: u32, collector: State<'_, CollectorHandle>) -> Result<(), String> {
    collector.send(CollectorCommand::KillProcess(pid))
}

#[tauri::command]
fn set_refresh_interval(secs: u64, collector: State<'_, CollectorHandle>) -> Result<(), String> {
    collector.send(CollectorCommand::SetInterval(Duration::from_secs(
        secs.clamp(1, 30),
    )))
}

#[tauri::command]
fn set_paused(paused: bool, collector: State<'_, CollectorHandle>) -> Result<(), String> {
    collector.send(CollectorCommand::SetPaused(paused))
}

#[tauri::command]
fn set_fan_mode_cmd(
    hwmon_path: String,
    pwm_index: u32,
    mode: u8,
    collector: State<'_, CollectorHandle>,
) -> Result<(), String> {
    collector.send(CollectorCommand::SetFanMode {
        hwmon_path,
        pwm_index,
        mode,
    })
}

#[tauri::command]
fn set_fan_manual_pct_cmd(
    hwmon_path: String,
    pwm_index: u32,
    pwm_max: u32,
    pct: f32,
    collector: State<'_, CollectorHandle>,
) -> Result<(), String> {
    collector.send(CollectorCommand::SetFanManualPct {
        hwmon_path,
        pwm_index,
        pwm_max,
        pct,
    })
}

#[tauri::command]
fn set_fan_profile_and_mode_cmd(
    hwmon_path: String,
    pwm_index: u32,
    mode: u8,
    profile_path: Option<String>,
    profile: Option<String>,
    collector: State<'_, CollectorHandle>,
) -> Result<(), String> {
    collector.send(CollectorCommand::SetFanProfileAndMode {
        hwmon_path,
        pwm_index,
        mode,
        profile_path,
        profile,
    })
}

#[tauri::command]
fn set_thermal_profile_cmd(
    path: String,
    profile: String,
    collector: State<'_, CollectorHandle>,
) -> Result<(), String> {
    collector.send(CollectorCommand::SetThermalProfile { path, profile })
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}

// ---------------------------------------------------------------------------
// CLI helper (--set-fan) reused by GNOME Shell Extension
// ---------------------------------------------------------------------------

pub fn run_set_fan_cli(level: &str) -> Result<String, String> {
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

fn show_window_in_mode(app: &tauri::AppHandle, mode: &str) {
    if let Some(win) = app.get_webview_window("main") {
        if mode == "control-center" {
            let _ = win.unmaximize();
            let _ = win.set_size(Size::Logical(LogicalSize::new(430.0, 720.0)));
            let _ = win.set_title("Control Center");
        } else {
            let _ = win.set_size(Size::Logical(LogicalSize::new(1180.0, 780.0)));
            let _ = win.set_title("System Task Manager");
        }
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        let _ = win.emit("set-view-mode", mode);
    }
}

pub fn run(start_panel: bool, start_hidden_tray: bool) {
    let initial_mode = if start_panel {
        "control-center".to_string()
    } else {
        "full".to_string()
    };

    tauri::Builder::default()
        .manage(InitialMode(initial_mode.clone()))
        .setup(move |app| {
            let collector = spawn_collector(app.handle().clone());
            app.manage(collector);

            if let Some(win) = app.get_webview_window("main") {
                if start_panel {
                    let _ = win.set_size(Size::Logical(LogicalSize::new(430.0, 720.0)));
                    let _ = win.set_title("Control Center");
                }
                if start_hidden_tray {
                    let _ = win.hide();
                }
            }

            // Native Linux top-bar System Tray (Ayatana AppIndicator)
            let open_cc = MenuItem::with_id(app, "open_cc", "Open Control Center", true, None::<&str>)?;
            let open_full = MenuItem::with_id(app, "open_full", "Open Full Task Manager", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let fan_quiet = MenuItem::with_id(app, "fan_quiet", "Fan: Quiet", true, None::<&str>)?;
            let fan_balanced = MenuItem::with_id(app, "fan_balanced", "Fan: Balanced", true, None::<&str>)?;
            let fan_perf = MenuItem::with_id(app, "fan_performance", "Fan: Performance", true, None::<&str>)?;
            let fan_full = MenuItem::with_id(app, "fan_full", "Fan: Full Speed (100%)", true, None::<&str>)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;

            let menu = Menu::with_items(
                app,
                &[
                    &open_cc,
                    &open_full,
                    &sep1,
                    &fan_quiet,
                    &fan_balanced,
                    &fan_perf,
                    &fan_full,
                    &sep2,
                    &quit,
                ],
            )?;

            let mut builder = TrayIconBuilder::with_id("main-tray")
                .menu(&menu)
                .tooltip("System Control Center");

            if let Some(icon) = app.default_window_icon().cloned() {
                builder = builder.icon(icon);
            }

            builder
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open_cc" => show_window_in_mode(app, "control-center"),
                    "open_full" => show_window_in_mode(app, "full"),
                    "fan_quiet" => {
                        std::thread::spawn(|| {
                            let _ = run_set_fan_cli("quiet");
                        });
                    }
                    "fan_balanced" => {
                        std::thread::spawn(|| {
                            let _ = run_set_fan_cli("balanced");
                        });
                    }
                    "fan_performance" => {
                        std::thread::spawn(|| {
                            let _ = run_set_fan_cli("performance");
                        });
                    }
                    "fan_full" => {
                        std::thread::spawn(|| {
                            let _ = run_set_fan_cli("full");
                        });
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_initial_mode,
            refresh_hardware,
            terminate_process,
            kill_process,
            set_refresh_interval,
            set_paused,
            set_fan_mode_cmd,
            set_fan_manual_pct_cmd,
            set_fan_profile_and_mode_cmd,
            set_thermal_profile_cmd,
            quit_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
