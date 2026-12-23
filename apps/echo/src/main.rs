// Without this, Windows opens a console next to the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use echo::EchoApp;
use echo_capture::{CallSource, Config, Microphone, Recorder};
use echo_core::settings::{Settings, data_dir};
use echo_core::tools::Tools;

fn main() -> eframe::Result {
    // For development: everything stays in one folder, away from the real library and settings.
    let sandbox = std::env::var_os("ECHO_SANDBOX").map(PathBuf::from);
    echo::logger::start(&sandbox.clone().unwrap_or_else(data_dir).join("logs"));
    let mut arguments = std::env::args().skip(1);
    if arguments.next().as_deref() == Some("--check-sound") {
        match check_sound(arguments.next()) {
            Ok(report) => println!("{report}"),
            Err(error) => println!("failed: {error:#}"),
        }
        return Ok(());
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon.png")).ok();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Echo")
        .with_app_id("com.echo.native")
        .with_inner_size([1300.0, 750.0])
        .with_min_inner_size([1031.0, 650.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    echo::watchdog::start();
    let tools = Tools::find();
    log::info!("Echo {} starts with {tools:?}", env!("CARGO_PKG_VERSION"));
    eframe::run_native(
        "Echo",
        options,
        Box::new(|cc| {
            let app = match sandbox {
                Some(dir) => {
                    let path = dir.join("settings.json");
                    let settings = Settings { library_dir: Some(dir.join("library")), ..Settings::load(&path) };
                    EchoApp::with_settings(&cc.egui_ctx, settings, Some(path), tools)
                }
                None => EchoApp::new(&cc.egui_ctx, Some(data_dir().join("settings.json")), tools),
            };
            Ok(Box::new(app))
        }),
    )
}

/// `echo --check-sound [app]` records one app, or the whole system, for five seconds without a window, says what
/// arrived and deletes it. Helps to find out why a call is silent.
fn check_sound(app: Option<String>) -> anyhow::Result<String> {
    let dir = std::env::temp_dir().join(format!("echo-check-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let call = Some(app.map_or(CallSource::System, CallSource::App));
    let result = Recorder::start(Config { dir: dir.clone(), call, microphone: Microphone::Off, listener: None }).and_then(|recorder| {
        std::thread::sleep(std::time::Duration::from_secs(5));
        let track = recorder.call().unwrap_or_default();
        recorder.stop()?;
        Ok(match (track.received, track.heard) {
            (0, _) => "nothing arrives: the system did not start the capture".to_owned(),
            (_, true) => "sound arrives".to_owned(),
            (samples, false) => format!("{samples} samples of pure silence: no permission, or nothing plays"),
        })
    });
    std::fs::remove_dir_all(&dir)?;
    result
}
