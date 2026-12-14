//! Linux-native Rust Task Manager & Hardware Monitor
//!
//! Desktop application showing:
//! - Live CPU, GPU (NVIDIA + AMD/Intel hybrid), RAM, Storage/ROM (space + busy % + R/W + temp),
//!   Network & Battery telemetry
//! - Full interactive Process Manager (search, sort, inspect, End Task / Force Kill)
//! - Real-time 60-sample Performance line graphs & per-core CPU bars
//! - Complete Temperature & Fan RPM dashboard (direct Linux hwmon + GPU sensors)
//! - Detailed Hardware Info (OS, CPU, RAM modules, GPU, Storage drives, Network, Battery, Users)
//!
//! Run:
//!     cargo run --release

mod collector;
mod hardware;
mod models;
mod ui;

use eframe::egui;
use ui::TaskManagerApp;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 820.0])
            .with_min_inner_size([960.0, 680.0]),
        ..Default::default()
    };

    eframe::run_native(
        "System Task Manager",
        options,
        Box::new(|cc| Ok(Box::new(TaskManagerApp::new(cc)))),
    )
}
