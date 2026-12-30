#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::io::Read;

use eframe::egui;
use flate2::read::GzDecoder;
use stepon::{cli, config, proc, single_instance, updates, window_state};

fn window_icon() -> Option<egui::IconData> {
    const ICON_GZ: &[u8] = include_bytes!("../assets/logo/stepon-64.rgba.gz");
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    GzDecoder::new(ICON_GZ).read_to_end(&mut rgba).ok()?;
    (rgba.len() == 64 * 64 * 4).then_some(egui::IconData {
        rgba,
        width: 64,
        height: 64,
    })
}

fn main() -> eframe::Result {
    let request = cli::parse(std::env::args_os().skip(1));
    if request.is_headless() {
        proc::attach_console();
    }
    if request.print_version {
        println!("stepon {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if request.print_help {
        print!("{}", cli::help_text());
        return Ok(());
    }
    if request.is_headless() {
        match cli::run(&request) {
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
                return Ok(());
            }
            Err(error) => {
                eprintln!("stepon: {error}");
                std::process::exit(1);
            }
        }
    }

    let folder = request.config_dir.unwrap_or_else(config::folder);
    let instance_lock = match single_instance::acquire(&folder) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            eprintln!("Stepon is already running for {}", folder.display());
            return Ok(());
        }
        Err(error) => {
            eprintln!("stepon: {error}");
            std::process::exit(1);
        }
    };

    updates::clean_up();
    let geometry = window_state::load(&folder);
    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id("stepon")
        .with_decorations(false)
        .with_inner_size([geometry.width, geometry.height])
        .with_min_inner_size([window_state::MIN_WIDTH, window_state::MIN_HEIGHT]);
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    if let (Some(x), Some(y)) = (geometry.x, geometry.y) {
        viewport = viewport.with_position([x, y]);
    }
    if geometry.maximized {
        viewport = viewport.with_maximized(true);
    }

    let options = eframe::NativeOptions {
        #[cfg(target_os = "linux")]
        vsync: false,
        #[cfg(not(target_os = "linux"))]
        renderer: eframe::Renderer::Wgpu,
        #[cfg(windows)]
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            present_mode: eframe::wgpu::PresentMode::AutoNoVsync,
            ..Default::default()
        },
        viewport,
        centered: geometry.x.is_none() && geometry.y.is_none(),
        ..Default::default()
    };

    let result = eframe::run_native(
        "Stepon",
        options,
        Box::new(move |cc| Ok(Box::new(stepon::ui::App::new(&cc.egui_ctx, folder)))),
    );
    drop(instance_lock);
    updates::restart();
    result
}
