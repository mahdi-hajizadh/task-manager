use std::cmp::Ordering;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, FontId, Frame, Grid, Layout, Margin, Pos2, ProgressBar, RichText,
    Rounding, ScrollArea, Sense, Shape, Stroke, TextEdit, TextStyle, Ui, Vec2,
};

use crate::collector::{spawn_collector, CollectorHandle};
use crate::models::{
    format_duration, format_rate_bps, format_size, format_speed_mbs, temp_color, usage_color,
    AppTheme, CollectorCommand, HardwareSubTab, MainTab, ProcessEntry, SensorCategory, SortColumn,
    SystemSnapshot, HISTORY_LEN,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingKillKind {
    Terminate,
    ForceKill,
}

pub struct TaskManagerApp {
    collector: CollectorHandle,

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

    // Sensor filter
    sensor_filter: Option<SensorCategory>,
}

impl TaskManagerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let theme = AppTheme::Darkly;
        theme.apply(&cc.egui_ctx);

        let collector = spawn_collector(cc.egui_ctx.clone());

        Self {
            collector,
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
    // Header & Summary Cards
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
                    });
                });
            });
    }

    fn render_summary_cards(&self, ui: &mut Ui, snap: &SystemSnapshot) {
        ui.columns(6, |cols| {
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
                &mut cols[0],
                "CPU",
                &format!("{:.1}%", snap.cpu_usage_pct),
                &cpu_sub,
                snap.cpu_usage_pct / 100.0,
                usage_color(snap.cpu_usage_pct),
            );

            // 2. GPU
            let gpu_title = if snap.gpus.len() > 1 {
                format!("GPU ({})", snap.gpus.len())
            } else {
                "GPU".to_string()
            };
            let (gpu_val, gpu_sub, gpu_frac, gpu_accent) = if let Some(gpu) = snap.gpus.first() {
                let pct = gpu.usage_pct;
                let temp = gpu
                    .temp_c
                    .map(|t| format!("{t:.0}°C"))
                    .unwrap_or_else(|| "Temp N/A".to_string());
                let vram = match (gpu.vram_used_mb, gpu.vram_total_mb) {
                    (Some(u), Some(t)) => format!("{u}/{t} MB"),
                    _ => gpu
                        .clock_mhz
                        .map(|c| format!("{c} MHz"))
                        .unwrap_or_else(|| "VRAM N/A".to_string()),
                };
                let val_str = pct
                    .map(|p| format!("{p:.1}%"))
                    .unwrap_or_else(|| temp.clone());
                let sub_str = if pct.is_some() {
                    format!("{vram} | {temp}")
                } else {
                    vram
                };
                let frac = pct
                    .map(|p| p / 100.0)
                    .or_else(|| gpu.temp_c.map(|t| t / 105.0))
                    .unwrap_or(0.0);
                let color = pct
                    .map(usage_color)
                    .or_else(|| gpu.temp_c.map(temp_color))
                    .unwrap_or(Color32::from_rgb(155, 89, 182));
                (val_str, sub_str, frac, color)
            } else {
                (
                    "N/A".to_string(),
                    "No GPU telemetry".to_string(),
                    0.0,
                    Color32::from_rgb(155, 89, 182),
                )
            };
            render_card(
                &mut cols[1],
                &gpu_title,
                &gpu_val,
                &gpu_sub,
                gpu_frac,
                gpu_accent,
            );

            // 3. RAM
            let ram_sub = format!(
                "{} / {}",
                format_size(Some(snap.ram_used_bytes), "B"),
                format_size(Some(snap.ram_total_bytes), "B")
            );
            render_card(
                &mut cols[2],
                "RAM",
                &format!("{:.1}%", snap.ram_pct),
                &ram_sub,
                snap.ram_pct / 100.0,
                usage_color(snap.ram_pct),
            );

            // 4. Storage / ROM (Space + Live Busy % + Throughput + Temp)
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
                &mut cols[3],
                "Storage / ROM",
                &format!("{:.1}%", snap.root_disk_pct),
                &disk_sub,
                snap.root_disk_pct / 100.0,
                usage_color(snap.root_disk_pct.max(snap.disk_busy_pct)),
            );

            // 5. Network
            let net_total = snap.net_down_mbs + snap.net_up_mbs;
            let net_sub = format!(
                "Down {} | Up {}",
                format_speed_mbs(snap.net_down_mbs),
                format_speed_mbs(snap.net_up_mbs)
            );
            render_card(
                &mut cols[4],
                "Network",
                &format_speed_mbs(net_total),
                &net_sub,
                (net_total / 50.0).clamp(0.0, 1.0),
                Color32::from_rgb(52, 152, 219),
            );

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
                &mut cols[5],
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

        // Filter & Sort bar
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

        // Reserve space at bottom for the selected-process inspector bar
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
                        // Sortable headers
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

        // Selected process inspector & End Task / Force Kill controls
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
                                let confirm_btn =
                                    egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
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
    // Tab 2: Performance (Real-time Graphs + Multi-GPU + Per-Core Bars)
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

                ui.add_space(10.0);

                // Row 2: GPU Usage / VRAM & GPU Temperature
                let gpu_title = snap
                    .gpus
                    .first()
                    .map(|g| format!("GPU Usage & VRAM — {}", g.name))
                    .unwrap_or_else(|| "GPU Usage & VRAM".to_string());
                let gpu_extra = snap
                    .gpus
                    .first()
                    .map(|g| {
                        let mut parts = Vec::new();
                        if let Some(c) = g.clock_mhz {
                            parts.push(format!("{c} MHz"));
                        }
                        if let Some(f) = g.fan_pct {
                            parts.push(format!("Fan {f:.0}%"));
                        }
                        if let Some(w) = g.power_w {
                            parts.push(format!("{w:.1}W"));
                        }
                        if parts.is_empty() {
                            "GPU Temperature".to_string()
                        } else {
                            format!("GPU Temperature ({})", parts.join(" | "))
                        }
                    })
                    .unwrap_or_else(|| "GPU Temperature".to_string());

                ui.columns(2, |cols| {
                    draw_line_chart(
                        &mut cols[0],
                        &gpu_title,
                        &[
                            (
                                "GPU %",
                                &snap.history.gpu_pct,
                                Color32::from_rgb(155, 89, 182),
                            ),
                            (
                                "VRAM %",
                                &snap.history.gpu_vram_pct,
                                Color32::from_rgb(52, 152, 219),
                            ),
                        ],
                        100.0,
                        "%",
                        130.0,
                    );
                    draw_line_chart(
                        &mut cols[1],
                        &gpu_extra,
                        &[(
                            "GPU °C",
                            &snap.history.gpu_temp,
                            Color32::from_rgb(243, 156, 18),
                        )],
                        105.0,
                        "°C",
                        130.0,
                    );
                });

                // Show compact multi-GPU bar if more than 1 GPU is detected (e.g. hybrid laptop)
                if snap.gpus.len() > 1 {
                    ui.add_space(6.0);
                    Frame::group(ui.style())
                        .inner_margin(Margin::same(8.0))
                        .rounding(Rounding::same(6.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new("All Detected GPUs").strong());
                            ui.add_space(4.0);
                            for (i, g) in snap.gpus.iter().enumerate() {
                                let usage = g
                                    .usage_pct
                                    .map(|v| format!("{v:.1}%"))
                                    .unwrap_or_else(|| "N/A".to_string());
                                let temp = g
                                    .temp_c
                                    .map(|t| format!("{t:.1}°C"))
                                    .unwrap_or_else(|| "N/A".to_string());
                                let vram = match (g.vram_used_mb, g.vram_total_mb) {
                                    (Some(u), Some(t)) => format!("{u}/{t} MB"),
                                    _ => "N/A".to_string(),
                                };
                                let clock = g
                                    .clock_mhz
                                    .map(|c| format!("{c} MHz"))
                                    .unwrap_or_else(|| "N/A".to_string());
                                ui.label(
                                    RichText::new(format!(
                                        "GPU {} [{}] {} — Usage: {} | Temp: {} | VRAM: {} | Clock: {}",
                                        i + 1,
                                        g.vendor,
                                        g.name,
                                        usage,
                                        temp,
                                        vram,
                                        clock
                                    ))
                                    .small()
                                    .monospace(),
                                );
                            }
                        });
                }

                ui.add_space(10.0);

                // Row 3: RAM Usage & Disk I/O Throughput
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

                // Row 4: Disk / ROM Active Busy % & Network Throughput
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
    // Tab 3: Temperatures & Fans
    // -----------------------------------------------------------------------

    fn render_sensors_tab(&mut self, ui: &mut Ui, snap: &SystemSnapshot) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Temperature Filter:");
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
        ui.separator();
        ui.add_space(6.0);

        let sensors: Vec<_> = snap
            .sensors
            .iter()
            .filter(|s| self.sensor_filter.is_none() || self.sensor_filter == Some(s.category))
            .collect();

        ScrollArea::vertical()
            .id_salt("sensors_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Temperature Sensors").size(15.0).strong());
                ui.add_space(4.0);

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

                ui.add_space(16.0);
                ui.separator();
                ui.add_space(8.0);

                // Dedicated Fan Speeds section
                ui.label(RichText::new("Fan Speeds (RPM)").size(15.0).strong());
                ui.add_space(4.0);

                if snap.fans.is_empty() {
                    ui.label(
                        RichText::new(
                            "No fan RPM sensors exposed via /sys/class/hwmon on this system.",
                        )
                        .weak(),
                    );
                } else {
                    Grid::new("fans_grid")
                        .num_columns(4)
                        .striped(true)
                        .spacing([16.0, 7.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Chip").strong());
                            ui.label(RichText::new("Fan").strong());
                            ui.label(RichText::new("Speed").strong());
                            ui.label(RichText::new("RPM Gauge (0–5000 RPM)").strong());
                            ui.end_row();

                            for fan in &snap.fans {
                                let frac = (fan.rpm as f32 / 5000.0).clamp(0.0, 1.0);
                                let col = if fan.rpm == 0 {
                                    Color32::from_rgb(149, 165, 166)
                                } else if fan.rpm >= 4000 {
                                    Color32::from_rgb(243, 156, 18)
                                } else {
                                    Color32::from_rgb(52, 152, 219)
                                };
                                ui.label(RichText::new(fan.chip.as_str()).small().monospace().weak());
                                ui.label(fan.label.as_str());
                                ui.label(
                                    RichText::new(format!("{} RPM", fan.rpm))
                                        .monospace()
                                        .strong()
                                        .color(col),
                                );
                                ui.add(
                                    ProgressBar::new(frac)
                                        .desired_width(200.0)
                                        .fill(col),
                                );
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
}

impl Drop for TaskManagerApp {
    fn drop(&mut self) {
        self.send_cmd(CollectorCommand::Shutdown);
    }
}

impl eframe::App for TaskManagerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let snap = self.current_snapshot();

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
// Reusable UI widgets: Summary Card & Real-time Line Chart
// ---------------------------------------------------------------------------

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
                    } else {
                        if segment.len() >= 2 {
                            painter.add(Shape::line(
                                std::mem::take(&mut segment),
                                Stroke::new(2.0_f32, *color),
                            ));
                        } else {
                            segment.clear();
                        }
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
