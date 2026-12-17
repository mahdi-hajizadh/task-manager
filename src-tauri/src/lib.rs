pub mod collector;
mod disk_usage;
pub mod hardware;
pub mod models;

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use sysinfo::Components;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, LogicalSize, Manager, RunEvent, Size, State};

use collector::{spawn_collector, CollectorHandle};
use hardware::{
    collect_sensors_and_fans, read_thermal_profiles, set_fan_profile_and_mode, set_thermal_profile,
};
use models::{CollectorCommand, SystemSnapshot};

pub struct InitialMode(pub String);

// ---------------------------------------------------------------------------
// Single-instance Unix domain socket (Linux)
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn instance_socket_path() -> PathBuf {
    if let Ok(runtime_dir) = env::var("XDG_RUNTIME_DIR") {
        let trimmed = runtime_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("rust-task-manager.sock");
        }
    }
    let uid = fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
    PathBuf::from(format!("/tmp/rust-task-manager-{uid}.sock"))
}

#[cfg(unix)]
fn try_activate_existing_instance(start_panel: bool, start_hidden_tray: bool) -> bool {
    let path = instance_socket_path();
    let Ok(mut stream) = UnixStream::connect(&path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let msg = if start_hidden_tray {
        "noop\n"
    } else if start_panel {
        "control-center\n"
    } else {
        "full\n"
    };
    stream.write_all(msg.as_bytes()).is_ok()
}

#[cfg(not(unix))]
fn try_activate_existing_instance(_start_panel: bool, _start_hidden_tray: bool) -> bool {
    false
}

#[cfg(unix)]
fn start_instance_listener(app: tauri::AppHandle) -> Option<PathBuf> {
    let path = instance_socket_path();
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).ok()?;
    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));

    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                match line.trim() {
                    "control-center" => show_window_in_mode(&app, "control-center"),
                    "full" => show_window_in_mode(&app, "full"),
                    _ => {}
                }
            }
        }
    });

    Some(path)
}

#[cfg(not(unix))]
fn start_instance_listener(_app: tauri::AppHandle) -> Option<PathBuf> {
    None
}

// ---------------------------------------------------------------------------
// Profile ordering & labels for dynamic tray menu
// ---------------------------------------------------------------------------

fn ordered_profile_choices(choices: &[String]) -> Vec<String> {
    let mut list = choices.to_vec();
    list.sort_by_key(|c| match c.as_str() {
        "low-power" => 0,
        "quiet" => 1,
        "cool" => 2,
        "balanced" => 3,
        "balanced-performance" => 4,
        "performance" => 5,
        _ => 6,
    });
    list
}

fn format_profile_label(profile: &str) -> String {
    match profile {
        "quiet" => "Quiet".to_string(),
        "low-power" => "Low Power".to_string(),
        "cool" => "Cool".to_string(),
        "balanced" => "Balanced".to_string(),
        "balanced-performance" => "Balanced Performance".to_string(),
        "performance" => "Performance".to_string(),
        other => other.to_string(),
    }
}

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
fn hide_to_tray(
    app: tauri::AppHandle,
    collector: State<'_, CollectorHandle>,
) -> Result<(), String> {
    let _ = collector.send(CollectorCommand::SetWindowHidden(true));
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    Ok(())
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

fn dispatch_tray_fan_action(app: &tauri::AppHandle, level: &str) {
    let collector = app.state::<CollectorHandle>();
    let snap = collector.current();
    let fan = snap.fans.iter().find(|f| f.pwm_index.is_some()).cloned().or_else(|| {
        let components = Components::new_with_refreshed_list();
        let (_, fans) = collect_sensors_and_fans(&components, &[]);
        fans.into_iter().find(|f| f.pwm_index.is_some())
    });
    let profile = snap
        .thermal_profiles
        .first()
        .cloned()
        .or_else(|| read_thermal_profiles().into_iter().next());

    let cmd = match level {
        "full" => fan.and_then(|f| {
            f.pwm_index.map(|idx| CollectorCommand::SetFanProfileAndMode {
                hwmon_path: f.hwmon_path,
                pwm_index: idx,
                mode: 0,
                profile_path: None,
                profile: None,
            })
        }),
        "auto" => fan.and_then(|f| {
            f.pwm_index.map(|idx| CollectorCommand::SetFanProfileAndMode {
                hwmon_path: f.hwmon_path,
                pwm_index: idx,
                mode: 2,
                profile_path: None,
                profile: None,
            })
        }),
        other => {
            if let Some(prof) = profile {
                if let Some(f) = fan {
                    if let Some(idx) = f.pwm_index {
                        Some(CollectorCommand::SetFanProfileAndMode {
                            hwmon_path: f.hwmon_path,
                            pwm_index: idx,
                            mode: 2,
                            profile_path: Some(prof.path),
                            profile: Some(other.to_string()),
                        })
                    } else {
                        Some(CollectorCommand::SetThermalProfile {
                            path: prof.path,
                            profile: other.to_string(),
                        })
                    }
                } else {
                    Some(CollectorCommand::SetThermalProfile {
                        path: prof.path,
                        profile: other.to_string(),
                    })
                }
            } else {
                None
            }
        }
    };

    if let Some(c) = cmd {
        let _ = collector.send(c);
    } else {
        let _ = collector.send(CollectorCommand::FanActionCompleted(
            "No controllable fan or thermal profile found".to_string(),
        ));
    }
}

fn show_window_in_mode(app: &tauri::AppHandle, mode: &str) {
    if let Some(collector) = app.try_state::<CollectorHandle>() {
        let _ = collector.send(CollectorCommand::SetWindowHidden(false));
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        if mode == "control-center" {
            let _ = win.unmaximize();
            let _ = win.set_size(Size::Logical(LogicalSize::new(430.0, 720.0)));
            let _ = win.set_title("Control Center");
        } else {
            let _ = win.set_title("System Task Manager");
            let _ = win.maximize();
        }
        let _ = win.set_focus();
        let _ = win.emit("set-view-mode", mode);
    }
}

pub fn run(start_panel: bool, start_hidden_tray: bool) {
    if try_activate_existing_instance(start_panel, start_hidden_tray) {
        return;
    }

    let initial_mode = if start_panel {
        "control-center".to_string()
    } else {
        "full".to_string()
    };

    let socket_path_holder: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
    let socket_setup = Arc::clone(&socket_path_holder);

    let app = tauri::Builder::default()
        .manage(InitialMode(initial_mode))
        .manage(disk_usage::ScanState::default())
        .setup(move |app| {
            let collector = spawn_collector(app.handle().clone(), start_hidden_tray);
            app.manage(collector);

            if let Some(sock) = start_instance_listener(app.handle().clone()) {
                if let Ok(mut guard) = socket_setup.lock() {
                    *guard = Some(sock);
                }
            }

            if let Some(win) = app.get_webview_window("main") {
                if start_panel {
                    let _ = win.unmaximize();
                    let _ = win.set_size(Size::Logical(LogicalSize::new(430.0, 720.0)));
                    let _ = win.set_title("Control Center");
                } else if !start_hidden_tray {
                    let _ = win.set_title("System Task Manager");
                    let _ = win.maximize();
                }
                if start_hidden_tray {
                    let _ = win.hide();
                }
            }

            // Build dynamic native Linux top-bar System Tray (Ayatana AppIndicator)
            let menu = Menu::new(app)?;
            let open_cc =
                MenuItem::with_id(app, "open_cc", "Open Control Center", true, None::<&str>)?;
            let open_full =
                MenuItem::with_id(app, "open_full", "Open Full Task Manager", true, None::<&str>)?;
            menu.append(&open_cc)?;
            menu.append(&open_full)?;

            let components = Components::new_with_refreshed_list();
            let (_, detected_fans) = collect_sensors_and_fans(&components, &[]);
            let detected_profiles = read_thermal_profiles();
            let has_pwm_fan = detected_fans.iter().any(|f| f.pwm_index.is_some());
            let first_profile = detected_profiles.first();

            if has_pwm_fan || first_profile.is_some() {
                let sep1 = PredefinedMenuItem::separator(app)?;
                menu.append(&sep1)?;

                if let Some(prof) = first_profile {
                    for choice in ordered_profile_choices(&prof.choices) {
                        let id = format!("fan_profile:{choice}");
                        let label = format!("Fan: {}", format_profile_label(&choice));
                        let item = MenuItem::with_id(app, id, label, true, None::<&str>)?;
                        menu.append(&item)?;
                    }
                } else if has_pwm_fan {
                    let auto_item =
                        MenuItem::with_id(app, "fan_auto", "Fan: Auto", true, None::<&str>)?;
                    menu.append(&auto_item)?;
                }

                if has_pwm_fan {
                    let full_item = MenuItem::with_id(
                        app,
                        "fan_full",
                        "Fan: Full Speed (100%)",
                        true,
                        None::<&str>,
                    )?;
                    menu.append(&full_item)?;
                }
            }

            let sep2 = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            menu.append(&sep2)?;
            menu.append(&quit)?;

            let mut builder = TrayIconBuilder::with_id("main-tray")
                .menu(&menu)
                .tooltip("System Control Center");

            if let Some(icon) = app.default_window_icon().cloned() {
                builder = builder.icon(icon);
            }

            builder
                .on_menu_event(|app, event| {
                    let id = event.id.as_ref();
                    if id == "open_cc" {
                        show_window_in_mode(app, "control-center");
                    } else if id == "open_full" {
                        show_window_in_mode(app, "full");
                    } else if id == "fan_full" {
                        dispatch_tray_fan_action(app, "full");
                    } else if id == "fan_auto" {
                        dispatch_tray_fan_action(app, "auto");
                    } else if let Some(profile) = id.strip_prefix("fan_profile:") {
                        dispatch_tray_fan_action(app, profile);
                    } else if id == "quit" {
                        app.exit(0);
                    }
                })
                .build(app)?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            disk_usage::analyze_disk,
            disk_usage::cancel_disk_analysis,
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
            hide_to_tray,
            quit_app,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(move |_app_handle, event| {
        if let RunEvent::Exit = event {
            if let Ok(mut guard) = socket_path_holder.lock() {
                if let Some(sock) = guard.take() {
                    let _ = fs::remove_file(sock);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_choices_ordered_consistently() {
        let raw = vec![
            "performance".to_string(),
            "quiet".to_string(),
            "balanced".to_string(),
            "low-power".to_string(),
        ];
        assert_eq!(
            ordered_profile_choices(&raw),
            vec!["low-power", "quiet", "balanced", "performance"]
        );
    }
}
