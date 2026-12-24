#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
fn main() {
    let r = chrysalis::setup::run().and_then(|done| if done { Ok(()) } else { chrysalis::app::run() });
    if let Err(e) = r {
        log::error!("{e:#}");
        eprintln!("{e:#}");
        chrysalis::sys::desktop::alert(&format!("{e:#}"));
        std::process::exit(1);
    }
}
