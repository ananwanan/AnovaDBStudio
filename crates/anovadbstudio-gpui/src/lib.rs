//! Native desktop adapter. Driver state stays on the owning worker threads.
mod analysis_view;
#[path = "../../../src-tauri/src/diagnostics.rs"]
mod diagnostics;
mod model;
mod remote;
mod sqlite;
mod toolbox;
mod workbench;

use gpui::*;
use gpui_component::{
    Root, Theme, ThemeMode,
    highlighter::{LanguageConfig, LanguageRegistry},
};
use workbench::{Preferences, Workbench};

pub fn run() {
    if let Some(base) = directories::BaseDirs::new() {
        diagnostics::set_log_directory(
            base.data_local_dir()
                .join("cc.ananwanan.anandb/native/logs"),
        );
    }
    diagnostics::install_panic_hook();
    diagnostics::record(diagnostics::Event::Started);
    Application::new()
        .with_assets(gpui_component_assets::Assets)
        .run(|cx| {
            init(cx);
            let prefs = Preferences::load();
            gpui_component::set_locale(if prefs.language == 1 { "en" } else { "zh-CN" });
            apply_theme(prefs.dark, None, cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let mut width = 1320.0_f32;
            let mut height = 850.0_f32;
            if let Some(display) = cx.primary_display() {
                let screen = display.bounds().size;
                width = width.min(f32::from(screen.width) * 0.94);
                height = height.min(f32::from(screen.height) * 0.9);
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(width), px(height)),
                    cx,
                ))),
                window_min_size: Some(size(px(880.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("AnovaDBStudio".into()),
                    ..Default::default()
                }),
                app_id: Some("cc.ananwanan.anandb".into()),
                ..Default::default()
            };
            if let Err(error) = cx.open_window(options, move |window, cx| {
                let studio = cx.new(|cx| Workbench::new(prefs, window, cx));
                let weak = studio.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |view, cx| view.can_close(window, cx))
                        .unwrap_or(true)
                });
                cx.new(|cx| Root::new(studio, window, cx))
            }) {
                diagnostics::record(diagnostics::Event::StartupFailed);
                eprintln!("AnovaDBStudio could not open its window: {error}");
                cx.quit();
            }
            cx.activate(true);
        });
    diagnostics::record(diagnostics::Event::Stopped);
}

fn apply_theme(dark: bool, window: Option<&mut Window>, cx: &mut App) {
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        window,
        cx,
    );
    let theme = Theme::global_mut(cx);
    theme.primary = rgb(if dark { 0x65dfc4 } else { 0x047966 }).into();
    theme.primary_hover = rgb(if dark { 0x89ead5 } else { 0x096454 }).into();
    theme.primary_active = rgb(if dark { 0x45ceb0 } else { 0x065040 }).into();
    if dark {
        theme.background = rgb(0x12181f).into();
        theme.table = theme.background;
        theme.muted = rgb(0x25303c).into();
        theme.muted_foreground = rgb(0xa4b3c4).into();
        theme.foreground = rgb(0xe5edf4).into();
        theme.border = rgb(0x303b46).into();
        theme.accent = rgb(0x243442).into();
        theme.info = rgb(0x8cbffa).into();
        theme.danger = rgb(0xff7e87).into();
        theme.warning = rgb(0xeeb965).into();
    }
}

fn init(cx: &mut App) {
    gpui_component::init(cx);
    LanguageRegistry::singleton().register(
        "sql",
        &LanguageConfig::new(
            "sql",
            tree_sitter_sequel::LANGUAGE.into(),
            vec![],
            tree_sitter_sequel::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
    );
}
