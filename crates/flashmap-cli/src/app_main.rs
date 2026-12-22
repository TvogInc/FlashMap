#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    if let Err(error) = flashmap_cli::tray::run() {
        let message = format!("FlashMap could not start:\n{error:#}");
        let _ = rfd::MessageDialog::new()
            .set_title("FlashMap")
            .set_description(&message)
            .show();
        std::process::exit(1);
    }
}
