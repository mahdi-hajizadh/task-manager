use std::env;
use std::process;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "System Control Center & Task Manager (Rust + Tauri v2)\n\n\
             USAGE:\n\
               rust-task-manager                  Open Full Task Manager window\n\
               rust-task-manager --panel          Open macOS-style Control Center panel\n\
               rust-task-manager --tray           Start minimized in top-bar System Tray\n\
               rust-task-manager --set-fan <lvl>  Apply fan level (quiet|balanced|performance|full|auto)\n"
        );
        return;
    }

    if let Some(pos) = args.iter().position(|a| a == "--set-fan") {
        let Some(level) = args.get(pos + 1) else {
            eprintln!("Error: --set-fan requires a level (quiet|balanced|performance|full|auto)");
            process::exit(2);
        };
        match rust_task_manager_lib::run_set_fan_cli(level) {
            Ok(msg) => {
                println!("{msg}");
                return;
            }
            Err(err) => {
                eprintln!("{err}");
                process::exit(1);
            }
        }
    }

    let start_panel = args.iter().any(|a| a == "--panel");
    let start_tray = args.iter().any(|a| a == "--tray");
    rust_task_manager_lib::run(start_panel, start_tray);
}
