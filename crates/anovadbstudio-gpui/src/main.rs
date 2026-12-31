#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // The signing job probes the exact executable before using any signing key.
    if args.len() == 1 && args[0] == "--gpui-update-info" {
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
    if !args.is_empty() {
        if args.len() != 2 || args[0] != "--profile-dir" {
            eprintln!(
                "Usage: anovadbstudio-gpui [--profile-dir ABSOLUTE_DIRECTORY | --gpui-update-info]"
            );
            std::process::exit(2);
        }
        if anovadbstudio_gpui::profile::set_directory(args[1].clone().into()).is_err() {
            eprintln!("Cannot open the requested profile directory; application was not started.");
            std::process::exit(2);
        }
    }
    anovadbstudio_gpui::run();
}
