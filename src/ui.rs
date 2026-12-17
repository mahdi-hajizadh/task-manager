use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, FontId, Frame, Grid, Layout, Margin, Pos2, ProgressBar, RichText,
    Rounding, ScrollArea, Sense, Shape, Slider, Stroke, TextEdit, TextStyle, Ui, Vec2,
};

use crate::collector::{spawn_collector, CollectorHandle};
use crate::models::{
    format_duration, format_rate_bps, format_size, format_speed_mbs, temp_color, usage_color,
    AppTheme, CollectorCommand, GpuMetrics, HardwareSubTab, MainTab, ProcessEntry, SensorCategory,
    SortColumn, SystemSnapshot, HISTORY_LEN,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    Full,
    ControlCenter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingKillKind {
    Terminate,
    ForceKill,
}

pub struct TaskManagerApp {
    collector: CollectorHandle,

    window_mode: WindowMode,
    theme: AppTheme,
    active_tab: MainTab,
    hw_sub_tab: HardwareSubTab,

    // Live refresh settings
    refresh_secs: u64,
    paused: bool,

    // Process table state
    search_query: String,
    sort_col: SortColumn,
    sort_desc: bool,
    selected_pid: Option<u32>,
    confirm_action: Option<(u32, PendingKillKind)>,

    // Sensor filter & per-fan slider memory
    sensor_filter: Option<SensorCategory>,
    fan_slider_pcts: HashMap<(String, u32), f32>,
    /// Stores `(selected_step, last_hw_step)` so dragging isn't overwritten by refreshes
    /// while still syncing automatically if hardware state changes externally.
    fan_step_sliders: HashMap<String, (usize, usize)>,
}

impl TaskManagerApp {
    pub fn new_with_mode(cc: &eframe::CreationContext<'_>, window_mode: WindowMode) -> Self {
        let theme = AppTheme::Darkly;
        theme.apply(&cc.egui_ctx);

        let collector = spawn_collector(cc.egui_ctx.clone());

        Self {
            collector,
            window_mode,
            theme,
            active_tab: MainTab::Processes,
            hw_sub_tab: HardwareSubTab::Os,
            refresh_secs: 2,
            paused: false,
            search_query: String::new(),
            sort_col: SortColumn::Cpu,
            sort_desc: true,
            selected_pid: None,
            confirm_action: None,
            sensor_filter: None,
            fan_slider_pcts: HashMap::new(),
            fan_step_sliders: HashMap::new(),
        }
    }

    fn switch_window_mode(&mut self, ctx: &egui::Context, mode: WindowMode) {
        self.window_mode = mode;
        match mode {
            WindowMode::ControlCenter => {
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(380.0, 540.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(440.0, 710.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                    "Control Center — System Monitor".to_string(),
                ));
            }
            WindowMode::Full => {
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(960.0, 680.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(1240.0, 820.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                    "System Task Manager".to_string(),
                ));
            }
        }
    }

    fn current_snapshot(&self) -> Arc<SystemSnapshot> {
        self.collector
            .snapshot
            .lock()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::new(SystemSnapshot::default()))
    }

    fn send_cmd(&self, cmd: CollectorCommand) {
        let _ = self.collector.tx.send(cmd);
    }

    // -----------------------------------------------------------------------
    // Header & Summary Cards (shows ALL GPUs as dedicated cards)
    // -----------------------------------------------------------------------

    fn render_header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("header")
            .frame(Frame::side_top_panel(&ctx.style()).inner_margin(Margin::same(10.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("System Task Manager").size(20.0).strong());

                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        // Theme switcher
                        let prev_theme = self.theme;
                        egui::ComboBox::from_label("Theme:")
                            .selected_text(self.theme.label())
                            .width(95.0)
                            .show_ui(ui, |ui| {
                                for theme in AppTheme::ALL {
                                    ui.selectable_value(&mut self.theme, theme, theme.label());
                                }
                            });
                        if self.theme != prev_theme {
                            self.theme.apply(ctx);
                        }

                        ui.add_space(10.0);

                        // Refresh interval selector
                        let prev_secs = self.refresh_secs;
                        egui::ComboBox::from_label("Rate:")
                            .selected_text(format!("{}s", self.refresh_secs))
                            .width(55.0)
                            .show_ui(ui, |ui| {
                                for s in [1_u64, 2, 5] {
                                    ui.selectable_value(&mut self.refresh_secs, s, format!("{s}s"));
                                }
                            });
                        if self.refresh_secs != prev_secs {
                            self.send_cmd(CollectorCommand::SetInterval(Duration::from_secs(
                                self.refresh_secs,
                            )));
                        }

                        ui.add_space(8.0);

                        // Pause / Resume toggle
                        let btn_text = if self.paused { "Resume" } else { "Pause" };
                        if ui.button(btn_text).clicked() {
                            self.paused = !self.paused;
                            self.send_cmd(CollectorCommand::SetPaused(self.paused));
                        }

                        ui.add_space(6.0);

                        // Switch to macOS-style Control Center compact view
                        if ui.button("Control Center").clicked() {
                            self.switch_window_mode(ctx, WindowMode::ControlCenter);
                        }
                    });
                });
            });
    }

    fn render_summary_cards(&self, ui: &mut Ui, snap: &SystemSnapshot) {
        let gpu_slots = snap.gpus.len().clamp(1, 3);
        let total_cols = 5 + gpu_slots;

        ui.columns(total_cols, |cols| {
            let mut col_idx = 0;

            // 1. CPU
            let cpu_temp_str = snap
                .cpu_temp_c
                .map(|t| format!("{t:.0}°C"))
                .unwrap_or_else(|| "Temp N/A".to_string());
            let cpu_sub = if snap.cpu_freq_mhz > 0 {
                format!("{} MHz | {cpu_temp_str}", snap.cpu_freq_mhz)
            } else {
                cpu_temp_str
            };
            render_card(
                &mut cols[col_idx],
                "CPU",
                &format!("{:.1}%", snap.cpu_usage_pct),
                &cpu_sub,
                snap.cpu_usage_pct / 100.0,
                usage_color(snap.cpu_usage_pct),
            );
            col_idx += 1;

            // 2. One dedicated card per detected GPU (e.g. GPU 1 · NVIDIA, GPU 2 · Intel)
            if snap.gpus.is_empty() {
                render_card(
                    &mut cols[col_idx],
                    "GPU",
                    "N/A",
                    "No GPU telemetry",
                    0.0,
                    Color32::from_rgb(155, 89, 182),
                );
                col_idx += 1;
            } else {
                for (g_idx, gpu) in snap.gpus.iter().take(gpu_slots).enumerate() {
                    let title = if snap.gpus.len() > 1 {
                        format!("GPU {} · {}", g_idx + 1, gpu.vendor)
                    } else {
                        format!("GPU · {}", gpu.vendor)
                    };
                    let (val, sub, frac, accent) = format_gpu_card(gpu);
                    render_card(&mut cols[col_idx], &title, &val, &sub, frac, accent);
                    col_idx += 1;
                }
            }

            // 3. RAM
            let ram_sub = format!(
                "{} / {}",
                format_size(Some(snap.ram_used_bytes), "B"),
                format_size(Some(snap.ram_total_bytes), "B")
            );
            render_card(
                &mut cols[col_idx],
                "RAM",
                &format!("{:.1}%", snap.ram_pct),
                &ram_sub,
                snap.ram_pct / 100.0,
                usage_color(snap.ram_pct),
            );
            col_idx += 1;

            // 4. Storage / ROM
            let disk_temp = snap
                .storage_temp_c
                .map(|t| format!(" | {t:.0}°C"))
                .unwrap_or_default();
            let disk_sub = format!(
                "Busy {:.0}% | R:{} W:{}{disk_temp}",
                snap.disk_busy_pct,
                format_speed_mbs(snap.disk_read_mbs),
                format_speed_mbs(snap.disk_write_mbs)
            );
            render_card(
                &mut cols[col_idx],
                "Storage / ROM",
                &format!("{:.1}%", snap.root_disk_pct),
                &disk_sub,
                snap.root_disk_pct / 100.0,
                usage_color(snap.root_disk_pct.max(snap.disk_busy_pct)),
            );
            col_idx += 1;

            // 5. Network
            let net_total = snap.net_down_mbs + snap.net_up_mbs;
            let net_sub = format!(
                "↓ {} | ↑ {}",
                format_speed_mbs(snap.net_down_mbs),
                format_speed_mbs(snap.net_up_mbs)
            );
            render_card(
                &mut cols[col_idx],
                "Network",
                &format_speed_mbs(net_total),
                &net_sub,
                (net_total / 50.0).clamp(0.0, 1.0),
                Color32::from_rgb(52, 152, 219),
            );
            col_idx += 1;

            // 6. Battery
            let (bat_val, bat_sub, bat_frac, bat_color) = match snap.battery.charge_pct {
                Some(charge) => {
                    let mut parts = Vec::new();
                    if let Some(h) = snap.battery.health_pct {
                        parts.push(format!("Health {h:.0}%"));
                    }
                    if let Some(w) = snap.battery.power_w {
                        if w > 0.1 {
                            parts.push(format!("{w:.1}W"));
                        }
                    }
                    let sub = if parts.is_empty() {
                        snap.battery.status.clone()
                    } else {
                        parts.join(" | ")
                    };
                    let color = if charge <= 20.0 {
                        Color32::from_rgb(231, 76, 60)
                    } else {
                        Color32::from_rgb(0, 188, 140)
                    };
                    (
                        format!("{charge:.0}%"),
                        sub,
                        (charge as f32) / 100.0,
                        color,
                    )
                }
                None => (
                    "AC / N/A".to_string(),
                    snap.battery.status.clone(),
                    0.0,
                    Color32::from_rgb(149, 165, 166),
                ),
            };
            render_card(
                &mut cols[col_idx],
                "Battery",
                &bat_val,
                &bat_sub,
                bat_frac,
                bat_color,
            );
        });
    }

    // -----------------------------------------------------------------------
    // Tab 1: Processes (Task Manager)
    // -----------------------------------------------------------------------

    fn render_processes_tab(&mut self, ui: &mut Ui, snap: &SystemSnapshot) {
        let query = self.search_query.trim().to_ascii_lowercase();
        let mut filtered: Vec<&ProcessEntry> = snap
            .processes
            .iter()
            .filter(|p| {
                if query.is_empty() {
                    return true;
                }
                p.name.to_ascii_lowercase().contains(&query)
                    || p.pid.to_string().contains(&query)
                    || p.status.to_ascii_lowercase().contains(&query)
            })
            .collect();

        filtered.sort_by(|a, b| {
            let ord = match self.sort_col {
                SortColumn::Pid => a.pid.cmp(&b.pid),
                SortColumn::Name => cmp_ignore_ascii_case(&a.name, &b.name),
                SortColumn::Cpu => a
                    .cpu_pct
                    .partial_cmp(&b.cpu_pct)
                    .unwrap_or(Ordering::Equal),
                SortColumn::Memory => a.memory_bytes.cmp(&b.memory_bytes),
                SortColumn::DiskIo => a
                    .disk_io_bps()
                    .partial_cmp(&b.disk_io_bps())
                    .unwrap_or(Ordering::Equal),
                SortColumn::Status => a.status.cmp(&b.status),
            };
            if self.sort_desc {
                ord.reverse()
            } else {
                ord
            }
        });

        let shown_count = filtered.len().min(400);

        ui.horizontal(|ui| {
            ui.label("Search:");
            ui.add(
                TextEdit::singleline(&mut self.search_query)
                    .hint_text("Name, PID, or status...")
                    .desired_width(240.0),
            );
            if !self.search_query.is_empty() && ui.button("Clear").clicked() {
                self.search_query.clear();
            }

            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                let count_label = if shown_count < filtered.len() {
                    format!(
                        "Showing {shown_count} of {} matched (Total: {})",
                        filtered.len(),
                        snap.processes.len()
                    )
                } else if filtered.len() != snap.processes.len() {
                    format!(
                        "Matched: {} / Total: {}",
                        filtered.len(),
                        snap.processes.len()
                    )
                } else {
                    format!("Total processes: {}", snap.processes.len())
                };
                ui.label(RichText::new(count_label).weak());
            });
        });

        ui.add_space(6.0);

        let details_height = if self.selected_pid.is_some() {
            115.0
        } else {
            34.0
        };
        let table_height = (ui.available_height() - details_height).max(160.0);

        ScrollArea::vertical()
            .id_salt("proc_scroll")
            .max_height(table_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Grid::new("process_grid")
                    .num_columns(6)
                    .striped(true)
                    .min_col_width(80.0)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        self.sort_header(ui, "PID", SortColumn::Pid);
                        self.sort_header(ui, "Process Name", SortColumn::Name);
                        self.sort_header(ui, "CPU %", SortColumn::Cpu);
                        self.sort_header(ui, "Memory", SortColumn::Memory);
                        self.sort_header(ui, "Disk I/O", SortColumn::DiskIo);
                        self.sort_header(ui, "Status", SortColumn::Status);
                        ui.end_row();

                        for proc_item in filtered.iter().take(400) {
                            let is_selected = self.selected_pid == Some(proc_item.pid);
                            let mut row_clicked = false;

                            if ui
                                .selectable_label(is_selected, format!("{}", proc_item.pid))
                                .clicked()
                            {
                                row_clicked = true;
                            }

                            let display_name = truncate_str(&proc_item.name, 36);
                            if ui.selectable_label(is_selected, display_name).clicked() {
                                row_clicked = true;
                            }

                            let cpu_col = if proc_item.cpu_pct >= 50.0 {
                                Color32::from_rgb(231, 76, 60)
                            } else if proc_item.cpu_pct >= 15.0 {
                                Color32::from_rgb(243, 156, 18)
                            } else {
                                ui.style().visuals.text_color()
                            };
                            if ui
                                .selectable_label(
                                    is_selected,
                                    RichText::new(format!("{:.1}%", proc_item.cpu_pct))
                                        .monospace()
                                        .color(cpu_col),
                                )
                                .clicked()
                            {
                                row_clicked = true;
                            }

                            if ui
                                .selectable_label(
                                    is_selected,
                                    RichText::new(format_size(Some(proc_item.memory_bytes), "B"))
                                        .monospace(),
                                )
                                .clicked()
                            {
                                row_clicked = true;
                            }

                            if ui
                                .selectable_label(
                                    is_selected,
                                    RichText::new(format_rate_bps(proc_item.disk_io_bps()))
                                        .monospace(),
                                )
                                .clicked()
                            {
                                row_clicked = true;
                            }

                            if ui.selectable_label(is_selected, &proc_item.status).clicked() {
                                row_clicked = true;
                            }

                            if row_clicked {
                                self.selected_pid = Some(proc_item.pid);
                                self.confirm_action = None;
                            }

                            ui.end_row();
                        }
                    });
            });

        ui.add_space(6.0);
        ui.separator();

        if let Some(sel_pid) = self.selected_pid {
            if let Some(p) = snap.processes.iter().find(|item| item.pid == sel_pid) {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Selected: {} (PID {})", p.name, p.pid)).strong(),
                    );
                    ui.label(format!(
                        "| CPU: {:.1}% | RAM: {} | I/O: {} | Uptime: {}",
                        p.cpu_pct,
                        format_size(Some(p.memory_bytes), "B"),
                        format_rate_bps(p.disk_io_bps()),
                        format_duration(p.run_time_secs)
                    ));

                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        match self.confirm_action {
                            Some((pid, kind)) if pid == sel_pid => {
                                if ui.button("Cancel").clicked() {
                                    self.confirm_action = None;
                                }
                                let (label, fill, cmd) = match kind {
                                    PendingKillKind::Terminate => (
                                        "Confirm Terminate (SIGTERM)",
                                        Color32::from_rgb(211, 84, 0),
                                        CollectorCommand::TerminateProcess(sel_pid),
                                    ),
                                    PendingKillKind::ForceKill => (
                                        "Confirm Force Kill (SIGKILL)",
                                        Color32::from_rgb(200, 45, 45),
                                        CollectorCommand::KillProcess(sel_pid),
                                    ),
                                };
                                let confirm_btn = egui::Button::new(
                                    RichText::new(label).color(Color32::WHITE).strong(),
                                )
                                .fill(fill);
                                if ui.add(confirm_btn).clicked() {
                                    self.send_cmd(cmd);
                                    self.confirm_action = None;
                                    self.selected_pid = None;
                                }
                            }
                            _ => {
                                let kill_btn = egui::Button::new(
                                    RichText::new("Force Kill").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(185, 45, 45));
                                if ui.add(kill_btn).clicked() {
                                    self.confirm_action =
                                        Some((sel_pid, PendingKillKind::ForceKill));
                                }

                                let term_btn = egui::Button::new(
                                    RichText::new("End Task").color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(211, 100, 25));
                                if ui.add(term_btn).clicked() {
                                    self.confirm_action =
                                        Some((sel_pid, PendingKillKind::Terminate));
                                }
                            }
                        }
                    });
                });

                ui.label(
                    RichText::new(format!(
                        "Executable: {}  |  Total Disk R: {} / W: {}",
                        truncate_str(&p.exe_path, 90),
                        format_size(Some(p.total_disk_read), "B"),
                        format_size(Some(p.total_disk_write), "B")
                    ))
                    .small()
                    .monospace(),
                );
                if !p.cmd_line.is_empty() {
                    ui.label(
                        RichText::new(format!("Command: {}", truncate_str(&p.cmd_line, 120)))
                            .small()
                            .weak(),
                    );
                }
            } else {
                ui.label(RichText::new(format!("PID {sel_pid} exited.")).weak());
            }
        } else {
            ui.label(
                RichText::new(
                    "Click any process row to inspect details, terminate (SIGTERM), or force kill (SIGKILL).",
                )
                .weak(),
            );
        }
    }

    fn sort_header(&mut self, ui: &mut Ui, label: &str, col: SortColumn) {
        let arrow = if self.sort_col == col {
            if self.sort_desc {
                " ▼"
            } else {
                " ▲"
            }
        } else {
            ""
        };
        if ui
            .button(RichText::new(format!("{label}{arrow}")).strong())
            .clicked()
        {
            if self.sort_col == col {
                self.sort_desc = !self.sort_desc;
            } else {
                self.sort_col = col;
                self.sort_desc = true;
            }
        }
    }

    // -----------------------------------------------------------------------
    // Tab 2: Performance (Real-time Graphs for CPU, ALL GPUs, RAM, Disk, Net)
    // -----------------------------------------------------------------------

    fn render_performance_tab(&self, ui: &mut Ui, snap: &SystemSnapshot) {
        ScrollArea::vertical()
            .id_salt("perf_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Row 1: CPU Usage & CPU Temp
                let cpu_chart_title = if snap.cpu_freq_mhz > 0 {
                    format!(
                        "CPU Usage — {} ({} / {} MHz)",
                        snap.cpu_model, snap.cpu_freq_mhz, snap.cpu_max_freq_mhz
                    )
                } else {
                    format!("CPU Usage — {}", snap.cpu_model)
                };
                ui.columns(2, |cols| {
                    draw_line_chart(
                        &mut cols[0],
                        &cpu_chart_title,
                        &[("CPU %", &snap.history.cpu_pct, Color32::from_rgb(0, 188, 140))],
                        100.0,
                        "%",
                        130.0,
                    );
                    draw_line_chart(
                        &mut cols[1],
                        "CPU Temperature",
                        &[("CPU °C", &snap.history.cpu_temp, Color32::from_rgb(231, 76, 60))],
                        105.0,
                        "°C",
                        130.0,
                    );
                });

                // Dedicated chart rows for EVERY detected GPU (NVIDIA + Intel/AMD)
                let gpu_accent_palette = [
                    Color32::from_rgb(155, 89, 182),
                    Color32::from_rgb(0, 180, 216),
                    Color32::from_rgb(230, 126, 34),
                ];

                for (idx, gpu) in snap.gpus.iter().enumerate() {
                    let Some(gpu_hist) = snap.history.gpus.get(idx) else {
                        continue;
                    };

                    ui.add_space(10.0);

                    let gpu_color = gpu_accent_palette[idx % gpu_accent_palette.len()];
                    let has_vram = gpu.vram_total_mb.is_some();
                    let left_title = if has_vram {
                        format!(
                            "GPU {} [{}] Usage & VRAM — {}",
                            idx + 1,
                            gpu.vendor,
                            truncate_str(&gpu.name, 38)
                        )
                    } else {
                        format!(
                            "GPU {} [{}] Usage — {}",
                            idx + 1,
                            gpu.vendor,
                            truncate_str(&gpu.name, 42)
                        )
                    };

                    let mut extra_parts = Vec::new();
                    if let Some(c) = gpu.clock_mhz {
                        if let Some(max_c) = gpu.max_clock_mhz {
                            extra_parts.push(format!("{c}/{max_c} MHz"));
                        } else {
                            extra_parts.push(format!("{c} MHz"));
                        }
                    }
                    if let Some(f) = gpu.fan_pct {
                        extra_parts.push(format!("Fan {f:.0}%"));
                    }
                    if let Some(w) = gpu.power_w {
                        extra_parts.push(format!("{w:.1}W"));
                    }

                    let has_temp_data = gpu.temp_c.is_some()
                        || gpu_hist.temp_c.iter().any(|v| v.is_some());

                    ui.columns(2, |cols| {
                        if has_vram {
                            draw_line_chart(
                                &mut cols[0],
                                &left_title,
                                &[
                                    ("GPU %", &gpu_hist.usage_pct, gpu_color),
                                    (
                                        "VRAM %",
                                        &gpu_hist.vram_pct,
                                        Color32::from_rgb(52, 152, 219),
                                    ),
                                ],
                                100.0,
                                "%",
                                130.0,
                            );
                        } else {
                            draw_line_chart(
                                &mut cols[0],
                                &left_title,
                                &[("GPU %", &gpu_hist.usage_pct, gpu_color)],
                                100.0,
                                "%",
                                130.0,
                            );
                        }

                        if has_temp_data {
                            let right_title = if extra_parts.is_empty() {
                                format!("GPU {} [{}] Temperature", idx + 1, gpu.vendor)
                            } else {
                                format!(
                                    "GPU {} [{}] Temperature ({})",
                                    idx + 1,
                                    gpu.vendor,
                                    extra_parts.join(" | ")
                                )
                            };
                            draw_line_chart(
                                &mut cols[1],
                                &right_title,
                                &[(
                                    "GPU °C",
                                    &gpu_hist.temp_c,
                                    Color32::from_rgb(243, 156, 18),
                                )],
                                105.0,
                                "°C",
                                130.0,
                            );
                        } else {
                            let clock_peak = gpu
                                .max_clock_mhz
                                .map(|m| m as f32)
                                .or_else(|| {
                                    gpu_hist
                                        .clock_mhz
                                        .iter()
                                        .filter_map(|v| *v)
                                        .reduce(f32::max)
                                        .map(|m| (m * 1.2).max(500.0))
                                })
                                .unwrap_or(1500.0)
                                .max(300.0);
                            let right_title = format!(
                                "GPU {} [{}] Core Clock (Max {:.0} MHz)",
                                idx + 1,
                                gpu.vendor,
                                clock_peak
                            );
                            draw_line_chart(
                                &mut cols[1],
                                &right_title,
                                &[(
                                    "Clock",
                                    &gpu_hist.clock_mhz,
                                    Color32::from_rgb(52, 152, 219),
                                )],
                                clock_peak,
                                " MHz",
                                130.0,
                            );
                        }
                    });
                }

                ui.add_space(10.0);

                // Row: RAM Usage & Disk I/O Throughput
                let disk_peak = snap
                    .history
                    .disk_read_mbs
                    .iter()
                    .chain(snap.history.disk_write_mbs.iter())
                    .filter_map(|v| *v)
                    .reduce(f32::max)
                    .unwrap_or(10.0)
                    .max(10.0)
                    * 1.2;

                ui.columns(2, |cols| {
                    draw_line_chart(
                        &mut cols[0],
                        &format!(
                            "RAM Usage ({} / {} | Swap: {} / {})",
                            format_size(Some(snap.ram_used_bytes), "B"),
                            format_size(Some(snap.ram_total_bytes), "B"),
                            format_size(Some(snap.swap_used_bytes), "B"),
                            format_size(Some(snap.swap_total_bytes), "B")
                        ),
                        &[("RAM %", &snap.history.ram_pct, Color32::from_rgb(52, 152, 219))],
                        100.0,
                        "%",
                        130.0,
                    );
                    draw_line_chart(
                        &mut cols[1],
                        "Disk / ROM I/O Throughput",
                        &[
                            (
                                "Read",
                                &snap.history.disk_read_mbs,
                                Color32::from_rgb(46, 204, 113),
                            ),
                            (
                                "Write",
                                &snap.history.disk_write_mbs,
                                Color32::from_rgb(230, 126, 34),
                            ),
                        ],
                        disk_peak,
                        " MB/s",
                        130.0,
                    );
                });

                ui.add_space(10.0);

                // Row: Disk / ROM Active Busy % & Network Throughput
                let net_peak = snap
                    .history
                    .net_down_mbs
                    .iter()
                    .chain(snap.history.net_up_mbs.iter())
                    .filter_map(|v| *v)
                    .reduce(f32::max)
                    .unwrap_or(2.0)
                    .max(2.0)
                    * 1.2;

                ui.columns(2, |cols| {
                    let disk_busy_title = match snap.storage_temp_c {
                        Some(t) => format!("Storage / ROM Active Time (Temp: {t:.1}°C)"),
                        None => "Storage / ROM Active Time".to_string(),
                    };
                    draw_line_chart(
                        &mut cols[0],
                        &disk_busy_title,
                        &[(
                            "Busy %",
                            &snap.history.disk_busy_pct,
                            Color32::from_rgb(241, 196, 15),
                        )],
                        100.0,
                        "%",
                        115.0,
                    );
                    draw_line_chart(
                        &mut cols[1],
                        "Network Throughput",
                        &[
                            (
                                "Download",
                                &snap.history.net_down_mbs,
                                Color32::from_rgb(26, 188, 156),
                            ),
                            (
                                "Upload",
                                &snap.history.net_up_mbs,
                                Color32::from_rgb(231, 76, 60),
                            ),
                        ],
                        net_peak,
                        " MB/s",
                        115.0,
                    );
                });

                ui.add_space(12.0);

                // Per-Core CPU usage grid
                if !snap.per_core_usage.is_empty() {
                    ui.label(RichText::new("Per-Core CPU Utilization").strong());
                    ui.add_space(4.0);

                    let cols_per_row = 4usize;
                    Grid::new("per_core_grid")
                        .num_columns(cols_per_row)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            for (i, &pct) in snap.per_core_usage.iter().enumerate() {
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(format!("Core {i}")).small());
                                        ui.label(
                                            RichText::new(format!("{pct:.1}%"))
                                                .small()
                                                .monospace()
                                                .color(usage_color(pct)),
                                        );
                                    });
                                    ui.add(
                                        ProgressBar::new((pct / 100.0).clamp(0.0, 1.0))
                                            .desired_width(180.0)
                                            .fill(usage_color(pct)),
                                    );
                                });
                                if (i + 1) % cols_per_row == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                }
            });
    }

    // -----------------------------------------------------------------------
    // Tab 3: Temperatures & Fan Control
    // -----------------------------------------------------------------------

    fn render_sensors_tab(&mut self, ui: &mut Ui, snap: &SystemSnapshot) {
        ScrollArea::vertical()
            .id_salt("sensors_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // -----------------------------------------------------------
                // Section 1: Fan Speeds & Interactive Fan Speed Slider
                // -----------------------------------------------------------
                ui.label(
                    RichText::new("Fan Speeds & Control")
                        .size(16.0)
                        .strong(),
                );
                ui.add_space(6.0);

                // If no hwmon fan exists but a thermal profile exists, show a profile slider
                if snap.fans.is_empty() && !snap.thermal_profiles.is_empty() {
                    for prof in &snap.thermal_profiles {
                        let choices = ordered_profile_choices(&prof.choices);
                        if choices.is_empty() {
                            continue;
                        }
                        let hw_idx = choices
                            .iter()
                            .position(|c| c == &prof.current)
                            .unwrap_or(0);
                        let key = format!("profile:{}", prof.path);
                        let entry = self
                            .fan_step_sliders
                            .entry(key)
                            .or_insert((hw_idx, hw_idx));
                        if entry.1 != hw_idx {
                            *entry = (hw_idx, hw_idx);
                        }
                        let max_idx = choices.len().saturating_sub(1);
                        let selected_idx = &mut entry.0;
                        *selected_idx = (*selected_idx).min(max_idx);
                        let mut pending_cmd: Option<CollectorCommand> = None;

                        Frame::group(ui.style())
                            .inner_margin(Margin::same(10.0))
                            .rounding(Rounding::same(6.0))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Fan / Thermal Speed ({}):",
                                            prof.name
                                        ))
                                        .strong(),
                                    );
                                    ui.add(
                                        Slider::new(selected_idx, 0..=max_idx)
                                            .show_value(false)
                                            .step_by(1.0),
                                    );
                                    let chosen = &choices[*selected_idx];
                                    ui.label(
                                        RichText::new(format_step_label(chosen))
                                            .strong()
                                            .color(step_color(chosen)),
                                    );
                                    let dirty = *selected_idx != hw_idx;
                                    let apply_btn = if dirty {
                                        egui::Button::new(
                                            RichText::new("Apply").color(Color32::WHITE).strong(),
                                        )
                                        .fill(Color32::from_rgb(52, 152, 219))
                                    } else {
                                        egui::Button::new("Apply")
                                    };
                                    if ui.add_enabled(dirty, apply_btn).clicked() {
                                        pending_cmd = Some(CollectorCommand::SetThermalProfile {
                                            path: prof.path.clone(),
                                            profile: chosen.clone(),
                                        });
                                    }
                                });
                            });
                        if let Some(cmd) = pending_cmd {
                            self.send_cmd(cmd);
                        }
                    }
                    ui.add_space(6.0);
                }

                // Individual hwmon Fans + Slider Controls
                if snap.fans.is_empty() {
                    if snap.thermal_profiles.is_empty() {
                        ui.label(
                            RichText::new(
                                "No fan RPM / PWM channels exposed via /sys/class/hwmon on this system.",
                            )
                            .weak(),
                        );
                    }
                } else {
                    let primary_profile = snap.thermal_profiles.first();
                    let mut showed_step_slider_note = false;

                    Grid::new("fans_grid")
                        .num_columns(5)
                        .striped(true)
                        .spacing([14.0, 10.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Chip").strong());
                            ui.label(RichText::new("Fan").strong());
                            ui.label(RichText::new("Speed (RPM)").strong());
                            ui.label(RichText::new("Active Level").strong());
                            ui.label(RichText::new("Fan Speed Slider").strong());
                            ui.end_row();

                            for fan in &snap.fans {
                                let frac = (fan.rpm as f32 / 6000.0).clamp(0.0, 1.0);
                                let col = if fan.rpm == 0 {
                                    Color32::from_rgb(149, 165, 166)
                                } else if fan.rpm >= 4500 {
                                    Color32::from_rgb(231, 76, 60)
                                } else if fan.rpm >= 3000 {
                                    Color32::from_rgb(243, 156, 18)
                                } else {
                                    Color32::from_rgb(52, 152, 219)
                                };

                                ui.label(RichText::new(fan.chip.as_str()).small().monospace().weak());
                                ui.label(fan.label.as_str());

                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(format!("{} RPM", fan.rpm))
                                            .monospace()
                                            .strong()
                                            .color(col),
                                    );
                                    ui.add(
                                        ProgressBar::new(frac)
                                            .desired_width(135.0)
                                            .desired_height(6.0)
                                            .fill(col),
                                    );
                                });

                                // Active level badge
                                let (active_label, active_color) = if fan.pwm_enable == Some(0) {
                                    (
                                        "Full Speed (100%)".to_string(),
                                        Color32::from_rgb(231, 76, 60),
                                    )
                                } else if fan.pwm_enable == Some(1) {
                                    let txt = fan
                                        .pwm_pct
                                        .map(|p| format!("Manual ({p:.0}%)"))
                                        .unwrap_or_else(|| "Manual".to_string());
                                    (txt, Color32::from_rgb(243, 156, 18))
                                } else if let Some(prof) = primary_profile.filter(|_| !fan.has_manual_pwm) {
                                    (
                                        format_step_label(&prof.current).to_string(),
                                        step_color(&prof.current),
                                    )
                                } else {
                                    (
                                        fan.mode_label().to_string(),
                                        Color32::from_rgb(0, 188, 140),
                                    )
                                };
                                ui.label(RichText::new(active_label).strong().color(active_color));

                                // Interactive Fan Speed Slider
                                if let Some(pwm_idx) = fan.pwm_index {
                                    if fan.has_manual_pwm {
                                        // Full 0–100% continuous PWM slider
                                        ui.horizontal_wrapped(|ui| {
                                            let key = (fan.hwmon_path.clone(), pwm_idx);
                                            let default_pct = fan.pwm_pct.unwrap_or(50.0);
                                            let slider_pct = self
                                                .fan_slider_pcts
                                                .entry(key)
                                                .or_insert(default_pct);
                                            ui.spacing_mut().slider_width = 180.0;
                                            ui.add(
                                                Slider::new(slider_pct, 0.0..=100.0)
                                                    .suffix("%")
                                                    .fixed_decimals(0),
                                            );
                                            let target_pct = *slider_pct;
                                            let apply_btn = egui::Button::new(
                                                RichText::new("Apply")
                                                    .color(Color32::WHITE)
                                                    .strong(),
                                            )
                                            .fill(Color32::from_rgb(52, 152, 219));
                                            if ui.add(apply_btn).clicked() {
                                                self.send_cmd(CollectorCommand::SetFanManualPct {
                                                    hwmon_path: fan.hwmon_path.clone(),
                                                    pwm_index: pwm_idx,
                                                    pwm_max: fan.pwm_max,
                                                    pct: target_pct,
                                                });
                                            }
                                            if ui.button("Auto").clicked() {
                                                self.send_cmd(CollectorCommand::SetFanMode {
                                                    hwmon_path: fan.hwmon_path.clone(),
                                                    pwm_index: pwm_idx,
                                                    mode: 2,
                                                });
                                            }
                                            if ui.button("Max").clicked() {
                                                self.send_cmd(CollectorCommand::SetFanMode {
                                                    hwmon_path: fan.hwmon_path.clone(),
                                                    pwm_index: pwm_idx,
                                                    mode: 0,
                                                });
                                            }
                                        });
                                    } else {
                                        // Discrete firmware-level slider:
                                        // [Quiet -> Balanced -> Performance -> Full Speed (100%)]
                                        showed_step_slider_note = true;
                                        let mut steps: Vec<(String, u8, Option<String>)> = Vec::new();
                                        if let Some(prof) = primary_profile {
                                            for ch in ordered_profile_choices(&prof.choices) {
                                                steps.push((
                                                    format_step_label(&ch).to_string(),
                                                    2,
                                                    Some(ch),
                                                ));
                                            }
                                        } else {
                                            steps.push(("Auto".to_string(), 2, None));
                                        }
                                        steps.push(("Full Speed (100%)".to_string(), 0, None));

                                        let max_step = steps.len().saturating_sub(1);
                                        let hw_step = if fan.pwm_enable == Some(0) {
                                            max_step
                                        } else if let Some(prof) = primary_profile {
                                            steps
                                                .iter()
                                                .position(|(_, _, p)| {
                                                    p.as_deref() == Some(prof.current.as_str())
                                                })
                                                .unwrap_or(0)
                                        } else {
                                            0
                                        };

                                        let key = format!("{}:pwm{}", fan.hwmon_path, pwm_idx);
                                        let entry = self
                                            .fan_step_sliders
                                            .entry(key)
                                            .or_insert((hw_step, hw_step));
                                        if entry.1 != hw_step {
                                            *entry = (hw_step, hw_step);
                                        }
                                        let selected_step = &mut entry.0;
                                        *selected_step = (*selected_step).min(max_step);
                                        let mut pending_cmd: Option<CollectorCommand> = None;

                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().slider_width = 200.0;
                                                ui.add(
                                                    Slider::new(selected_step, 0..=max_step)
                                                        .show_value(false)
                                                        .step_by(1.0),
                                                );
                                                let (sel_label, sel_mode, sel_prof) =
                                                    &steps[*selected_step];
                                                let sel_col = if *sel_mode == 0 {
                                                    Color32::from_rgb(231, 76, 60)
                                                } else if let Some(p) = sel_prof {
                                                    step_color(p)
                                                } else {
                                                    Color32::from_rgb(0, 188, 140)
                                                };
                                                ui.label(
                                                    RichText::new(sel_label.as_str())
                                                        .strong()
                                                        .color(sel_col),
                                                );

                                                let dirty = *selected_step != hw_step;
                                                let apply_btn = if dirty {
                                                    egui::Button::new(
                                                        RichText::new("Apply")
                                                            .color(Color32::WHITE)
                                                            .strong(),
                                                    )
                                                    .fill(Color32::from_rgb(52, 152, 219))
                                                } else {
                                                    egui::Button::new("Apply")
                                                };
                                                if ui.add_enabled(dirty, apply_btn).clicked() {
                                                    pending_cmd = Some(
                                                        CollectorCommand::SetFanProfileAndMode {
                                                            hwmon_path: fan.hwmon_path.clone(),
                                                            pwm_index: pwm_idx,
                                                            mode: *sel_mode,
                                                            profile_path: sel_prof.as_ref().and_then(
                                                                |_| {
                                                                    primary_profile
                                                                        .map(|p| p.path.clone())
                                                                },
                                                            ),
                                                            profile: sel_prof.clone(),
                                                        },
                                                    );
                                                }
                                            });
                                            // Compact tick labels underneath slider
                                            let ticks = steps
                                                .iter()
                                                .map(|(lbl, _, _)| lbl.as_str())
                                                .collect::<Vec<_>>()
                                                .join("  →  ");
                                            ui.label(RichText::new(ticks).small().weak());
                                        });
                                        if let Some(cmd) = pending_cmd {
                                            self.send_cmd(cmd);
                                        }
                                    }
                                } else {
                                    ui.label(RichText::new("No PWM control exposed").small().weak());
                                }

                                ui.end_row();
                            }
                        });

                    if showed_step_slider_note {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Hardware note: This laptop's EC/BIOS exposes discrete fan levels (no raw 0–255 pwm1 file), so the slider snaps to the supported firmware speed levels.",
                            )
                            .small()
                            .weak(),
                        );
                    }
                }

                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Note: Applying a new fan speed requests Linux administrator approval via Polkit (pkexec).",
                    )
                    .small()
                    .weak(),
                );

                ui.add_space(14.0);
                ui.separator();
                ui.add_space(8.0);

                // -----------------------------------------------------------
                // Section 2: Temperature Sensors
                // -----------------------------------------------------------
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Temperature Sensors").size(16.0).strong());
                    ui.add_space(12.0);
                    ui.label("Filter:");
                    ui.selectable_value(&mut self.sensor_filter, None, "All");
                    for cat in [
                        SensorCategory::Cpu,
                        SensorCategory::Gpu,
                        SensorCategory::Storage,
                        SensorCategory::Motherboard,
                        SensorCategory::Other,
                    ] {
                        ui.selectable_value(&mut self.sensor_filter, Some(cat), cat.label());
                    }
                });

                ui.add_space(6.0);

                let sensors: Vec<_> = snap
                    .sensors
                    .iter()
                    .filter(|s| {
                        self.sensor_filter.is_none() || self.sensor_filter == Some(s.category)
                    })
                    .collect();

                if sensors.is_empty() {
                    ui.label(
                        RichText::new(
                            "No temperature sensors detected for this filter.\n\
                             • Ensure kernel hwmon drivers (lm-sensors / coretemp / k10temp / drivetemp) are loaded.",
                        )
                        .weak(),
                    );
                } else {
                    Grid::new("sensors_grid")
                        .num_columns(6)
                        .striped(true)
                        .spacing([14.0, 7.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Category").strong());
                            ui.label(RichText::new("Chip").strong());
                            ui.label(RichText::new("Sensor").strong());
                            ui.label(RichText::new("Current").strong());
                            ui.label(RichText::new("Thermal Gauge (0–105°C)").strong());
                            ui.label(RichText::new("Max / Critical").strong());
                            ui.end_row();

                            for s in sensors {
                                let col = temp_color(s.temp_c);
                                ui.label(RichText::new(s.category.label()).strong());
                                ui.label(RichText::new(s.chip.as_str()).small().monospace().weak());
                                ui.label(s.label.as_str());
                                ui.label(
                                    RichText::new(format!("{:.1} °C", s.temp_c))
                                        .monospace()
                                        .strong()
                                        .color(col),
                                );
                                ui.add(
                                    ProgressBar::new((s.temp_c / 105.0).clamp(0.0, 1.0))
                                        .desired_width(200.0)
                                        .fill(col),
                                );
                                let limits = format!(
                                    "Max: {} | Crit: {}",
                                    s.max_c
                                        .map(|m| format!("{m:.1}°C"))
                                        .unwrap_or_else(|| "N/A".to_string()),
                                    s.critical_c
                                        .map(|c| format!("{c:.1}°C"))
                                        .unwrap_or_else(|| "N/A".to_string()),
                                );
                                ui.label(RichText::new(limits).small().monospace());
                                ui.end_row();
                            }
                        });
                }
            });
    }

    // -----------------------------------------------------------------------
    // Tab 4: Hardware Info
    // -----------------------------------------------------------------------

    fn render_hardware_tab(&mut self, ui: &mut Ui, snap: &SystemSnapshot) {
        ui.horizontal_wrapped(|ui| {
            for sub in HardwareSubTab::ALL {
                ui.selectable_value(&mut self.hw_sub_tab, sub, sub.title());
            }
        });

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        let content = match self.hw_sub_tab {
            HardwareSubTab::Os => &snap.hardware_texts.os_text,
            HardwareSubTab::Cpu => &snap.hardware_texts.cpu_text,
            HardwareSubTab::Ram => &snap.hardware_texts.ram_text,
            HardwareSubTab::Gpu => &snap.hardware_texts.gpu_text,
            HardwareSubTab::Disk => &snap.hardware_texts.disk_text,
            HardwareSubTab::Network => &snap.hardware_texts.network_text,
            HardwareSubTab::Battery => &snap.hardware_texts.battery_text,
            HardwareSubTab::Users => &snap.hardware_texts.users_text,
        };

        ScrollArea::vertical()
            .id_salt("hw_text_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut text_ref = content.as_str();
                ui.add(
                    TextEdit::multiline(&mut text_ref)
                        .font(TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .frame(false),
                );
            });
    }
    // -----------------------------------------------------------------------
    // Compact macOS-style Control Center Mode
    // -----------------------------------------------------------------------

    fn render_control_center(&mut self, ctx: &egui::Context, snap: &SystemSnapshot) {
        egui::TopBottomPanel::top("cc_header")
            .frame(Frame::side_top_panel(&ctx.style()).inner_margin(Margin::same(10.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Control Center").size(17.0).strong());
                    ui.label(RichText::new(&snap.last_updated).small().weak().monospace());

                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        let full_btn = egui::Button::new(
                            RichText::new("Full View").color(Color32::WHITE).strong(),
                        )
                        .fill(Color32::from_rgb(52, 152, 219))
                        .rounding(Rounding::same(8.0));
                        if ui.add(full_btn).clicked() {
                            self.switch_window_mode(ctx, WindowMode::Full);
                        }

                        let pause_lbl = if self.paused { "▶" } else { "⏸" };
                        if ui.button(pause_lbl).on_hover_text("Pause / Resume").clicked() {
                            self.paused = !self.paused;
                            self.send_cmd(CollectorCommand::SetPaused(self.paused));
                        }
                        if ui.button("⟳").on_hover_text("Refresh Hardware").clicked() {
                            self.send_cmd(CollectorCommand::RefreshStaticHardware);
                        }
                    });
                });
            });

        if let Some(msg) = &snap.last_action_msg {
            egui::TopBottomPanel::bottom("cc_status")
                .frame(Frame::side_top_panel(&ctx.style()).inner_margin(Margin::same(6.0)))
                .show(ctx, |ui| {
                    ui.label(RichText::new(msg.as_str()).small());
                });
        }

        egui::CentralPanel::default()
            .frame(Frame::central_panel(&ctx.style()).inner_margin(Margin::same(10.0)))
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt("cc_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Row 1: CPU & RAM tiles
                        let cpu_temp = snap
                            .cpu_temp_c
                            .map(|t| format!("{t:.0}°C"))
                            .unwrap_or_else(|| "N/A".to_string());
                        let cpu_sub = if snap.cpu_freq_mhz > 0 {
                            format!("{} MHz · {cpu_temp}", snap.cpu_freq_mhz)
                        } else {
                            cpu_temp
                        };
                        let ram_sub = format!(
                            "{} / {}",
                            format_size(Some(snap.ram_used_bytes), "B"),
                            format_size(Some(snap.ram_total_bytes), "B")
                        );
                        ui.columns(2, |cols| {
                            render_cc_tile(
                                &mut cols[0],
                                "CPU",
                                &format!("{:.1}%", snap.cpu_usage_pct),
                                &cpu_sub,
                                snap.cpu_usage_pct / 100.0,
                                usage_color(snap.cpu_usage_pct),
                            );
                            render_cc_tile(
                                &mut cols[1],
                                "Memory (RAM)",
                                &format!("{:.1}%", snap.ram_pct),
                                &ram_sub,
                                snap.ram_pct / 100.0,
                                usage_color(snap.ram_pct),
                            );
                        });

                        ui.add_space(8.0);

                        // Row 2: Dedicated tiles for BOTH (or all) GPUs
                        if snap.gpus.len() >= 2 {
                            ui.columns(2, |cols| {
                                for (i, gpu) in snap.gpus.iter().take(2).enumerate() {
                                    let (val, sub, frac, accent) = format_gpu_card(gpu);
                                    render_cc_tile(
                                        &mut cols[i],
                                        &format!("GPU {} · {}", i + 1, gpu.vendor),
                                        &val,
                                        &sub,
                                        frac,
                                        accent,
                                    );
                                }
                            });
                            ui.add_space(8.0);
                        } else if let Some(gpu) = snap.gpus.first() {
                            let (val, sub, frac, accent) = format_gpu_card(gpu);
                            render_cc_tile(
                                ui,
                                &format!("GPU · {}", gpu.vendor),
                                &val,
                                &sub,
                                frac,
                                accent,
                            );
                            ui.add_space(8.0);
                        }

                        // Row 3: Storage / ROM & Battery / Network tiles
                        let disk_t = snap
                            .storage_temp_c
                            .map(|t| format!(" · {t:.0}°C"))
                            .unwrap_or_default();
                        let disk_sub = format!(
                            "Busy {:.0}% · R:{} W:{}{disk_t}",
                            snap.disk_busy_pct,
                            format_speed_mbs(snap.disk_read_mbs),
                            format_speed_mbs(snap.disk_write_mbs)
                        );
                        let (bat_val, bat_sub, bat_frac, bat_col) = match snap.battery.charge_pct {
                            Some(ch) => {
                                let pwr = snap
                                    .battery
                                    .power_w
                                    .filter(|&w| w > 0.1)
                                    .map(|w| format!(" · {w:.1}W"))
                                    .unwrap_or_default();
                                let col = if ch <= 20.0 {
                                    Color32::from_rgb(231, 76, 60)
                                } else {
                                    Color32::from_rgb(0, 188, 140)
                                };
                                (
                                    format!("{ch:.0}%"),
                                    format!(
                                        "{}{pwr} · ↓{}",
                                        snap.battery.status,
                                        format_speed_mbs(snap.net_down_mbs)
                                    ),
                                    ch as f32 / 100.0,
                                    col,
                                )
                            }
                            None => (
                                format_speed_mbs(snap.net_down_mbs + snap.net_up_mbs),
                                format!(
                                    "↓{} · ↑{}",
                                    format_speed_mbs(snap.net_down_mbs),
                                    format_speed_mbs(snap.net_up_mbs)
                                ),
                                ((snap.net_down_mbs + snap.net_up_mbs) / 50.0).clamp(0.0, 1.0),
                                Color32::from_rgb(52, 152, 219),
                            ),
                        };

                        ui.columns(2, |cols| {
                            render_cc_tile(
                                &mut cols[0],
                                "Storage / ROM",
                                &format!("{:.1}%", snap.root_disk_pct),
                                &disk_sub,
                                snap.root_disk_pct / 100.0,
                                usage_color(snap.root_disk_pct.max(snap.disk_busy_pct)),
                            );
                            render_cc_tile(
                                &mut cols[1],
                                if snap.battery.charge_pct.is_some() {
                                    "Battery & Net"
                                } else {
                                    "Network"
                                },
                                &bat_val,
                                &bat_sub,
                                bat_frac,
                                bat_col,
                            );
                        });

                        ui.add_space(8.0);

                        // Row 4: Interactive Fan Speed Slider Tile
                        self.render_cc_fan_tile(ui, snap);

                        ui.add_space(8.0);

                        // Row 5: Top 5 Active Processes Tile
                        Frame::group(ui.style())
                            .inner_margin(Margin::same(10.0))
                            .rounding(Rounding::same(12.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Top Processes").strong());
                                    ui.with_layout(
                                        Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} running",
                                                    snap.processes.len()
                                                ))
                                                .small()
                                                .weak(),
                                            );
                                        },
                                    );
                                });
                                ui.add_space(4.0);

                                let mut top: Vec<&ProcessEntry> = snap.processes.iter().collect();
                                top.sort_by(|a, b| {
                                    b.cpu_pct
                                        .partial_cmp(&a.cpu_pct)
                                        .unwrap_or(Ordering::Equal)
                                });

                                let mut open_pid: Option<u32> = None;
                                for p in top.into_iter().take(5) {
                                    ui.horizontal(|ui| {
                                        if ui
                                            .selectable_label(false, truncate_str(&p.name, 22))
                                            .clicked()
                                        {
                                            open_pid = Some(p.pid);
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format_size(
                                                        Some(p.memory_bytes),
                                                        "B",
                                                    ))
                                                    .small()
                                                    .monospace()
                                                    .weak(),
                                                );
                                                ui.label(
                                                    RichText::new(format!("{:.1}%", p.cpu_pct))
                                                        .small()
                                                        .monospace()
                                                        .color(usage_color(p.cpu_pct * 2.0)),
                                                );
                                            },
                                        );
                                    });
                                }
                                if let Some(pid) = open_pid {
                                    self.selected_pid = Some(pid);
                                    self.active_tab = MainTab::Processes;
                                    self.switch_window_mode(ctx, WindowMode::Full);
                                }
                            });
                    });
            });
    }

    fn render_cc_fan_tile(&mut self, ui: &mut Ui, snap: &SystemSnapshot) {
        let primary_fan = snap.fans.first();
        let primary_profile = snap.thermal_profiles.first();
        if primary_fan.is_none() && primary_profile.is_none() {
            return;
        }

        Frame::group(ui.style())
            .inner_margin(Margin::same(10.0))
            .rounding(Rounding::same(12.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Fan Speed Control").strong());
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(fan) = primary_fan {
                            ui.label(
                                RichText::new(format!("{} RPM", fan.rpm))
                                    .monospace()
                                    .strong()
                                    .color(Color32::from_rgb(52, 152, 219)),
                            );
                        }
                    });
                });
                ui.add_space(6.0);

                if let Some(fan) = primary_fan {
                    if let Some(pwm_idx) = fan.pwm_index {
                        if fan.has_manual_pwm {
                            let key = (fan.hwmon_path.clone(), pwm_idx);
                            let default_pct = fan.pwm_pct.unwrap_or(50.0);
                            let slider_pct =
                                self.fan_slider_pcts.entry(key).or_insert(default_pct);
                            let mut cmd_to_send = None;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().slider_width = 210.0;
                                ui.add(
                                    Slider::new(slider_pct, 0.0..=100.0)
                                        .suffix("%")
                                        .fixed_decimals(0),
                                );
                                let pct = *slider_pct;
                                if ui.button("Apply").clicked() {
                                    cmd_to_send = Some(CollectorCommand::SetFanManualPct {
                                        hwmon_path: fan.hwmon_path.clone(),
                                        pwm_index: pwm_idx,
                                        pwm_max: fan.pwm_max,
                                        pct,
                                    });
                                }
                                if ui.button("Auto").clicked() {
                                    cmd_to_send = Some(CollectorCommand::SetFanMode {
                                        hwmon_path: fan.hwmon_path.clone(),
                                        pwm_index: pwm_idx,
                                        mode: 2,
                                    });
                                }
                            });
                            if let Some(cmd) = cmd_to_send {
                                self.send_cmd(cmd);
                            }
                        } else {
                            let mut steps: Vec<(String, u8, Option<String>)> = Vec::new();
                            if let Some(prof) = primary_profile {
                                for ch in ordered_profile_choices(&prof.choices) {
                                    steps.push((format_step_label(&ch).to_string(), 2, Some(ch)));
                                }
                            } else {
                                steps.push(("Auto".to_string(), 2, None));
                            }
                            steps.push(("Full Speed (100%)".to_string(), 0, None));

                            let max_step = steps.len().saturating_sub(1);
                            let hw_step = if fan.pwm_enable == Some(0) {
                                max_step
                            } else if let Some(prof) = primary_profile {
                                steps
                                    .iter()
                                    .position(|(_, _, p)| {
                                        p.as_deref() == Some(prof.current.as_str())
                                    })
                                    .unwrap_or(0)
                            } else {
                                0
                            };

                            let key = format!("{}:pwm{}", fan.hwmon_path, pwm_idx);
                            let entry = self
                                .fan_step_sliders
                                .entry(key)
                                .or_insert((hw_step, hw_step));
                            if entry.1 != hw_step {
                                *entry = (hw_step, hw_step);
                            }
                            let selected_step = &mut entry.0;
                            *selected_step = (*selected_step).min(max_step);
                            let mut cmd_to_send = None;

                            ui.horizontal(|ui| {
                                ui.spacing_mut().slider_width = 185.0;
                                ui.add(
                                    Slider::new(selected_step, 0..=max_step)
                                        .show_value(false)
                                        .step_by(1.0),
                                );
                                let (lbl, mode, prof_opt) = &steps[*selected_step];
                                let col = if *mode == 0 {
                                    Color32::from_rgb(231, 76, 60)
                                } else if let Some(p) = prof_opt {
                                    step_color(p)
                                } else {
                                    Color32::from_rgb(0, 188, 140)
                                };
                                ui.label(RichText::new(lbl.as_str()).small().strong().color(col));

                                let dirty = *selected_step != hw_step;
                                let btn = if dirty {
                                    egui::Button::new(
                                        RichText::new("Apply").color(Color32::WHITE).strong(),
                                    )
                                    .fill(Color32::from_rgb(52, 152, 219))
                                } else {
                                    egui::Button::new("Apply")
                                };
                                if ui.add_enabled(dirty, btn).clicked() {
                                    cmd_to_send = Some(CollectorCommand::SetFanProfileAndMode {
                                        hwmon_path: fan.hwmon_path.clone(),
                                        pwm_index: pwm_idx,
                                        mode: *mode,
                                        profile_path: prof_opt.as_ref().and_then(|_| {
                                            primary_profile.map(|p| p.path.clone())
                                        }),
                                        profile: prof_opt.clone(),
                                    });
                                }
                            });
                            if let Some(cmd) = cmd_to_send {
                                self.send_cmd(cmd);
                            }
                        }
                    }
                }
            });
    }
}

impl Drop for TaskManagerApp {
    fn drop(&mut self) {
        self.send_cmd(CollectorCommand::Shutdown);
    }
}

impl eframe::App for TaskManagerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let snap = self.current_snapshot();

        if self.window_mode == WindowMode::ControlCenter {
            self.render_control_center(ctx, &snap);
            return;
        }

        self.render_header(ctx);

        // Footer
        egui::TopBottomPanel::bottom("footer")
            .frame(Frame::side_top_panel(&ctx.style()).inner_margin(Margin::same(8.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Refresh Hardware").clicked() {
                        self.send_cmd(CollectorCommand::RefreshStaticHardware);
                    }
                    if let Some(msg) = &snap.last_action_msg {
                        ui.separator();
                        ui.label(RichText::new(msg.as_str()).small());
                    }

                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        let pause_tag = if self.paused { " [PAUSED]" } else { "" };
                        ui.label(
                            RichText::new(format!(
                                "Processes: {}  |  Uptime: {}  |  Updated: {}{pause_tag}",
                                snap.processes.len(),
                                format_duration(snap.uptime_secs),
                                snap.last_updated
                            ))
                            .small(),
                        );
                    });
                });
            });

        // Central panel
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(4.0);
            self.render_summary_cards(ui, &snap);

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            // Primary tab bar
            ui.horizontal_wrapped(|ui| {
                for tab in MainTab::ALL {
                    ui.selectable_value(
                        &mut self.active_tab,
                        tab,
                        RichText::new(tab.title()).size(14.0),
                    );
                }
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            match self.active_tab {
                MainTab::Processes => self.render_processes_tab(ui, &snap),
                MainTab::Performance => self.render_performance_tab(ui, &snap),
                MainTab::Sensors => self.render_sensors_tab(ui, &snap),
                MainTab::Hardware => self.render_hardware_tab(ui, &snap),
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Reusable UI widgets: GPU Card formatter, Summary Card & Real-time Line Chart
// ---------------------------------------------------------------------------

fn format_gpu_card(gpu: &GpuMetrics) -> (String, String, f32, Color32) {
    let val_str = gpu
        .usage_pct
        .map(|p| format!("{p:.1}%"))
        .or_else(|| gpu.temp_c.map(|t| format!("{t:.0}°C")))
        .or_else(|| gpu.clock_mhz.map(|c| format!("{c} MHz")))
        .unwrap_or_else(|| "N/A".to_string());

    let mut sub_parts = Vec::new();
    match (gpu.vram_used_mb, gpu.vram_total_mb) {
        (Some(u), Some(t)) => sub_parts.push(format!("{u}/{t} MB")),
        _ => {
            if let Some(c) = gpu.clock_mhz {
                if let Some(m) = gpu.max_clock_mhz {
                    sub_parts.push(format!("{c}/{m} MHz"));
                } else {
                    sub_parts.push(format!("{c} MHz"));
                }
            }
        }
    }
    if let Some(t) = gpu.temp_c {
        sub_parts.push(format!("{t:.0}°C"));
    } else if let Some(w) = gpu.power_w {
        sub_parts.push(format!("{w:.1}W"));
    }

    let sub_str = if sub_parts.is_empty() {
        truncate_str(&gpu.name, 20)
    } else {
        sub_parts.join(" | ")
    };

    let frac = gpu
        .usage_pct
        .map(|p| p / 100.0)
        .or_else(|| match (gpu.clock_mhz, gpu.max_clock_mhz) {
            (Some(c), Some(m)) if m > 0 => Some(c as f32 / m as f32),
            _ => None,
        })
        .or_else(|| gpu.temp_c.map(|t| t / 105.0))
        .unwrap_or(0.0);

    let accent = gpu
        .usage_pct
        .map(usage_color)
        .or_else(|| gpu.temp_c.map(temp_color))
        .unwrap_or(Color32::from_rgb(155, 89, 182));

    (val_str, sub_str, frac, accent)
}

fn render_cc_tile(
    ui: &mut Ui,
    title: &str,
    value: &str,
    subtitle: &str,
    fraction: f32,
    accent: Color32,
) {
    Frame::group(ui.style())
        .inner_margin(Margin::same(10.0))
        .rounding(Rounding::same(12.0))
        .stroke(Stroke::new(1.0_f32, accent.linear_multiply(0.7)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).small().strong().color(accent));
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(value).size(16.0).strong().monospace());
                });
            });
            ui.add_space(2.0);
            ui.label(RichText::new(subtitle).small().weak());
            ui.add_space(4.0);
            ui.add(
                ProgressBar::new(fraction.clamp(0.0, 1.0))
                    .desired_width(ui.available_width())
                    .desired_height(6.0)
                    .fill(accent),
            );
        });
}

fn render_card(
    ui: &mut Ui,
    title: &str,
    value: &str,
    subtitle: &str,
    fraction: f32,
    accent: Color32,
) {
    Frame::group(ui.style())
        .inner_margin(Margin::same(8.0))
        .rounding(Rounding::same(6.0))
        .stroke(Stroke::new(1.5_f32, accent))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(title).strong().color(accent));
                ui.add_space(2.0);
                ui.label(RichText::new(value).size(18.0).strong());
                ui.label(RichText::new(subtitle).small().weak());
                ui.add_space(4.0);
                ui.add(
                    ProgressBar::new(fraction.clamp(0.0, 1.0))
                        .desired_width(ui.available_width())
                        .desired_height(7.0)
                        .fill(accent),
                );
            });
        });
}

fn draw_line_chart(
    ui: &mut Ui,
    title: &str,
    series: &[(&str, &VecDeque<Option<f32>>, Color32)],
    y_max: f32,
    unit: &str,
    height: f32,
) {
    Frame::group(ui.style())
        .inner_margin(Margin::same(8.0))
        .rounding(Rounding::same(6.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).strong());
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    for (name, data, color) in series.iter().rev() {
                        let latest_str = match data.back().copied().flatten() {
                            Some(v) => format!("{name}: {v:.1}{unit}"),
                            None => format!("{name}: N/A"),
                        };
                        ui.label(RichText::new(latest_str).small().monospace().color(*color));
                    }
                });
            });

            ui.add_space(4.0);

            let desired = Vec2::new(ui.available_width().max(120.0), height);
            let (response, painter) = ui.allocate_painter(desired, Sense::hover());
            let rect = response.rect;

            let bg = ui.style().visuals.extreme_bg_color;
            let grid_col = ui.style().visuals.widgets.noninteractive.bg_stroke.color;
            painter.rect_filled(rect, Rounding::same(4.0), bg);
            painter.rect_stroke(rect, Rounding::same(4.0), Stroke::new(1.0_f32, grid_col));

            // Horizontal reference lines (25%, 50%, 75%)
            for frac in [0.25_f32, 0.5, 0.75] {
                let y = rect.bottom() - rect.height() * frac;
                painter.line_segment(
                    [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                    Stroke::new(0.6_f32, grid_col),
                );
            }

            // Y-axis top label
            painter.text(
                Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
                Align2::LEFT_TOP,
                format!("{y_max:.0}{unit}"),
                FontId::monospace(9.5),
                ui.style().visuals.weak_text_color(),
            );

            let safe_max = y_max.max(0.001);
            let max_points = HISTORY_LEN.max(2) as f32;
            let mut has_any_data = false;

            for (_, data, color) in series {
                let count = data.len();
                if count == 0 {
                    continue;
                }
                let x_offset = (max_points - count as f32) / (max_points - 1.0);
                let mut segment: Vec<Pos2> = Vec::new();

                for (i, sample) in data.iter().enumerate() {
                    if let Some(val) = sample {
                        has_any_data = true;
                        let t_x = x_offset + (i as f32) / (max_points - 1.0);
                        let t_y = (*val / safe_max).clamp(0.0, 1.0);
                        segment.push(Pos2::new(
                            rect.left() + t_x * rect.width(),
                            rect.bottom() - t_y * rect.height(),
                        ));
                    } else if segment.len() >= 2 {
                        painter.add(Shape::line(
                            std::mem::take(&mut segment),
                            Stroke::new(2.0_f32, *color),
                        ));
                    } else {
                        segment.clear();
                    }
                }
                if segment.len() >= 2 {
                    painter.add(Shape::line(segment, Stroke::new(2.0_f32, *color)));
                } else if segment.len() == 1 {
                    painter.circle_filled(segment[0], 2.5, *color);
                }
            }

            if !has_any_data {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "No sensor data available",
                    FontId::proportional(11.5),
                    ui.style().visuals.weak_text_color(),
                );
            }
        });
}

fn ordered_profile_choices(choices: &[String]) -> Vec<String> {
    let rank = |s: &str| match s {
        "low-power" => 0,
        "quiet" => 1,
        "cool" => 2,
        "balanced" => 3,
        "balanced-performance" => 4,
        "performance" => 5,
        _ => 6,
    };
    let mut out = choices.to_vec();
    out.sort_by_key(|s| rank(s.as_str()));
    out
}

fn format_step_label(profile: &str) -> &str {
    match profile {
        "quiet" => "Quiet (Low)",
        "low-power" => "Low Power",
        "balanced" => "Balanced (Med)",
        "balanced-performance" => "Balanced+",
        "performance" => "Performance (High)",
        other => other,
    }
}

fn step_color(profile: &str) -> Color32 {
    match profile {
        "quiet" | "low-power" => Color32::from_rgb(0, 188, 140),
        "balanced" => Color32::from_rgb(52, 152, 219),
        "performance" | "balanced-performance" => Color32::from_rgb(243, 156, 18),
        _ => Color32::from_rgb(155, 89, 182),
    }
}

fn cmp_ignore_ascii_case(a: &str, b: &str) -> Ordering {
    a.bytes()
        .map(|c| c.to_ascii_lowercase())
        .cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let truncated: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{truncated}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_case_insensitive_compare() {
        assert_eq!(cmp_ignore_ascii_case("Firefox", "firefox"), Ordering::Equal);
        assert_eq!(cmp_ignore_ascii_case("alpha", "Beta"), Ordering::Less);
    }

    #[test]
    fn truncate_handles_unicode() {
        assert_eq!(truncate_str("hello", 10), "hello");
        assert_eq!(truncate_str("abcdef", 4), "abc…");
    }
}
