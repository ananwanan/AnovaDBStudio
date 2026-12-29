fn main() -> std::io::Result<()> {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        const ICON: &str = "../../src-tauri/icons/icon.ico";
        println!("cargo:rerun-if-changed={ICON}");
        tauri_winres::WindowsResource::new()
            .set_icon(ICON)
            .set("ProductName", "AnovaDBStudio")
            .set("FileDescription", "AnovaDBStudio")
            .compile_for(&["anovadbstudio-gpui"])?;
    }
    Ok(())
}
