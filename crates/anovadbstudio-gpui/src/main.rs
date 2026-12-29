#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    // The signing job probes the exact executable before using any signing key.
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--gpui-update-info")) {
        println!(
            "{}",
            serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "platform": format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
                "enabled": cfg!(feature = "signed-updater"),
                "url": option_env!("ANANDB_UPDATE_URL"),
                "publicKey": option_env!("ANANDB_UPDATE_PUBLIC_KEY"),
            })
        );
        return;
    }
    anovadbstudio_gpui::run();
}
