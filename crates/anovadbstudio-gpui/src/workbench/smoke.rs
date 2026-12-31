//! Opt-in native test. Uses GPUI's actual window and graphics device
//! without showing the window or sending input to the desktop.
use super::*;
use gpui_component::Root;

/// Interactive regression for the OS message loop, which the hidden smoke test
/// cannot exercise. Cancel the open dialog, then the save dialog.
#[::core::prelude::v1::test]
#[ignore = "requires a desktop and cancelling two native file dialogs"]
fn native_file_dialog_smoke() {
    let finished = Arc::new(AtomicBool::new(false));
    let success = finished.clone();
    Application::new()
        .with_assets(gpui_component_assets::Assets)
        .run(move |cx| {
            crate::init(cx);
            crate::apply_theme(true, None, cx);
            cx.open_window(
                WindowOptions {
                    titlebar: Some(TitlebarOptions {
                        title: Some("AnovaDBStudio file dialog regression".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let studio = cx.new(|cx| Workbench::new(Preferences::default(), window, cx));
                    let view = studio.clone();
                    window
                        .spawn(cx, async move |cx| {
                            for save in [false, true] {
                                Timer::after(Duration::from_millis(250)).await;
                                view.update_in(cx, |this, window, cx| {
                                    this.pick_file(
                                        rfd::AsyncFileDialog::new()
                                            .set_file_name("dialog-regression.sql"),
                                        save,
                                        |_, _, _, _| {
                                            panic!("Cancel the dialog; do not select a file")
                                        },
                                        window,
                                        cx,
                                    );
                                    assert!(this.busy.is_some());
                                })
                                .unwrap();
                                let started = std::time::Instant::now();
                                loop {
                                    Timer::after(Duration::from_millis(100)).await;
                                    assert!(
                                        started.elapsed() < Duration::from_secs(300),
                                        "Cancel the native dialog within five minutes"
                                    );
                                    let done = view
                                        .update_in(cx, |this, _, _| {
                                            if this.busy.is_some() {
                                                return false;
                                            }
                                            assert_eq!(this.status, "已取消文件选择");
                                            true
                                        })
                                        .unwrap();
                                    if done {
                                        break;
                                    }
                                }
                                eprintln!(
                                    "Native {} dialog cancelled; workbench ready",
                                    if save { "save" } else { "open" }
                                );
                            }
                            success.store(true, Ordering::SeqCst);
                            cx.update(|_, cx| cx.quit()).unwrap();
                        })
                        .detach();
                    cx.new(|cx| Root::new(studio, window, cx))
                },
            )
            .unwrap();
            cx.activate(true);
        });
    assert!(finished.load(Ordering::SeqCst));
}

#[::core::prelude::v1::test]
#[ignore = "requires a desktop display and graphics adapter"]
fn native_window_smoke() {
    let finished = Arc::new(AtomicBool::new(false));
    let success = finished.clone();
    Application::new()
        .with_assets(gpui_component_assets::Assets)
        .run(move |cx| {
            crate::init(cx);
            crate::apply_theme(true, None, cx);
            let options = WindowOptions {
                show: false,
                focus: false,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1230.), px(780.)),
                    cx,
                ))),
                ..Default::default()
            };
            cx.open_window(options, move |window, cx| {
                // GPUI defers the requested Windows placement until a window is
                // shown. Set a real hidden viewport before exercising layout.
                #[cfg(target_os = "windows")]
                window.resize(size(px(1230.), px(780.)));
                let studio = cx.new(|cx| Workbench::new(Preferences::default(), window, cx));
                let view = studio.clone();
                window
                    .spawn(cx, async move |cx| {
                        let started = std::time::Instant::now();
                        let mut step = 0;
                        let mut failed = false;
                        loop {
                            Timer::after(Duration::from_millis(35)).await;
                            if started.elapsed() > Duration::from_secs(120) {
                                eprintln!("step {step} timed out");
                                failed = true;
                                break;
                            }
                            let done = cx
                                .update(|window, cx| {
                                    if view.read(cx).busy.is_some() {
                                        return false;
                                    }
                                    if step == 0 {
                                        let viewport = window.viewport_size();
                                        if viewport.width < px(880.) || viewport.height < px(560.) {
                                            return false;
                                        }
                                        view.update(cx, |this, cx| this.reset_layout(window, cx));
                                    }
                                    window.refresh();
                                    window.draw(cx).clear();
                                    eprintln!("Rendered scene {step}");
                                    let layout = view.read(cx).prefs.dock.clone();
                                    view.update(cx, |this, cx| this.dock_step(step, window, cx));
                                    let key = match step {
                                        1 => Some("ctrl-enter"),
                                        4 => Some("ctrl-n"),
                                        6 => Some("ctrl-tab"),
                                        11 => Some("ctrl-shift-p"),
                                        12 | 43 => Some("escape"),
                                        13 | 14 => Some("f6"),
                                        36 | 41 => Some("ctrl-shift-0"),
                                        _ => None,
                                    };
                                    if let Some(key) = key {
                                        window
                                            .dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                                    }
                                    view.update(cx, |this, cx| {
                                        let checked = std::panic::catch_unwind(
                                            std::panic::AssertUnwindSafe(|| {
                                                assert!(
                                                    !this.failure,
                                                    "step {step} failed: {}",
                                                    this.status
                                                );
                                                match step {
                                                    37..=40 => assert_ne!(
                                                        layout, this.prefs.dock,
                                                        "drag {step}"
                                                    ),
                                                    42 | 43 => assert_eq!(
                                                        layout, this.prefs.dock,
                                                        "cancel {step}"
                                                    ),
                                                    _ => {}
                                                }
                                                this.smoke_step(step, window, cx)
                                            }),
                                        );
                                        match checked {
                                            Ok(false) => (),
                                            Ok(true) => return true,
                                            Err(_) => {
                                                failed = true;
                                                return true;
                                            }
                                        }
                                        cx.notify();
                                        step += 1;
                                        false
                                    })
                                })
                                .unwrap();
                            if done {
                                break;
                            }
                        }
                        success.store(!failed, Ordering::Release);
                        cx.update(|win, cx| {
                            win.remove_window();
                            cx.quit();
                        })
                        .unwrap();
                    })
                    .detach();
                cx.new(|cx| Root::new(studio, window, cx))
            })
            .unwrap();
        });
    assert!(finished.load(Ordering::Acquire));
}

impl Workbench {
    fn smoke_step(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match step {
            0 => self.demo(window, cx),
            1 => assert!(self.dialog.is_some()),
            2 => self.submit_form(window, cx),
            3 => {
                assert_eq!(self.result().unwrap().grid.rows.len(), 4);
                self.pin_result(window, cx);
            }
            4 => {
                assert_eq!(self.active().unwrap().tabs.len(), 2);
                assert!(self.result().is_none());
            }
            5 => self.toggle_split(window, cx),
            6 => {
                assert_eq!(self.active().unwrap().tab, 0);
                assert_eq!(self.result().unwrap().grid.rows.len(), 4);
            }
            7 => {
                let i = self
                    .active()
                    .unwrap()
                    .schema
                    .objects
                    .iter()
                    .position(|o| o.name == "orders")
                    .unwrap();
                self.open_object(i, window, cx);
            }
            8 => {
                assert_eq!(self.result().unwrap().grid.rows.len(), 80);
                self.page(true, window, cx);
            }
            9 => {
                assert_eq!(self.result().unwrap().grid.offset, 80);
                self.compare_result(window, cx);
            }
            10 => {
                assert!(self.dialog.is_some());
                self.dismiss(window, cx);
            }
            11 => assert!(self.palette.is_some()),
            12 => assert!(self.palette.is_none()),
            13 => assert!(self.maximize),
            14 => {
                assert!(!self.maximize);
                self.activity(window, cx);
            }
            15 => self.show_history(window, cx),
            16 => self.snippets(window, cx),
            17 => {
                self.leave_hub(window, cx);
                self.analyze(window, cx);
            }
            18 => {
                assert!(self.analysis.take().is_some());
                self.tools(window, cx);
            }
            19 => {
                assert!(self.toolbox.take().is_some());
                crate::apply_theme(false, Some(window), cx);
                self.settings(window, cx);
            }
            20 => {
                self.dismiss(window, cx);
                self.toggle_split(window, cx);
            }
            21 => {
                self.stage_cell(0, 2, "整数", "73191", cx).unwrap();
                self.open_dropped(&["blocked.sql".into()], window, cx);
                assert!(self.busy.is_none() && self.failure && self.edits.len() == 1);
                self.failure = false;
                self.page(false, window, cx);
            }
            22 => {
                assert_eq!(self.result().unwrap().grid.offset, 0);
                self.stage_cell(0, 2, "整数", "73192", cx).unwrap();
                assert_eq!(self.edits.len(), 2);
                self.review(window, cx);
            }
            23 => self.submit_form(window, cx),
            24 => {
                assert!(self.edits.is_empty());
                assert_eq!(
                    self.result().unwrap().grid.rows[0][2],
                    Value::Integer("73192".into())
                );
                self.page(true, window, cx);
            }
            25 => {
                assert_eq!(
                    self.result().unwrap().grid.rows[0][2],
                    Value::Integer("73191".into())
                );
                self.close_tab(0, window, cx);
            }
            26 => {
                assert!(self.result().is_none());
                self.close_tab(0, window, cx);
            }
            27 => {
                assert_eq!(self.active().unwrap().tabs.len(), 1);
                self.connection_form(Dialect::PostgreSql, window, cx);
            }
            28 => {
                self.dismiss(window, cx);
                self.connection_form(Dialect::MySql, window, cx);
            }
            29 => {
                self.dismiss(window, cx);
                self.connection_form(Dialect::MariaDb, window, cx);
            }
            30 => {
                self.dismiss(window, cx);
                self.connection_details(window, cx);
            }
            31 => {
                self.dismiss(window, cx);
                self.open_tools(Some(("main".into(), "customers".into())), window, cx);
            }
            32 => {
                assert!(self.toolbox.take().is_some());
                self.add_tab(None, "select '🍎'".into(), window, cx);
                let ws = &mut self.sessions[self.current];
                let editor = ws.editor().input.entity_id();
                ws.move_tab(editor, 0);
                assert_eq!(ws.tab, 0);
                assert_eq!(ws.editor().input.entity_id(), editor);
                self.update_settings(0, 2, 1, cx);
                assert!(self.active().unwrap().history.is_empty());
            }
            33 => self.run_sql(false, window, cx),
            34 => self.submit_form(window, cx),
            35 => {
                assert_eq!(
                    self.result().unwrap().grid.rows[0][0],
                    Value::Text("🍎".into())
                );
                assert!(self.active().unwrap().history.is_empty());
            }
            36 | 41 => assert!(self.prefs.show_sidebar && !self.prefs.split),
            37 => {
                assert!(self.pane_visible(dock::Pane::Explorer));
                assert!(!self.pane_visible(dock::Pane::Sql));
                assert!(self.pane_visible(dock::Pane::Results));
            }
            38 => {
                assert!(self.pane_visible(dock::Pane::Sql));
                assert!(self.pane_visible(dock::Pane::Explorer));
            }
            39 => self.toggle_float(dock::Pane::Sql, window, cx),
            40 => {
                let saved = serde_json::to_vec(&self.prefs).unwrap();
                let restored: Preferences = serde_json::from_slice(&saved).unwrap();
                assert_eq!(restored.dock, self.prefs.dock);
                self.prefs = restored;
            }
            42 | 43 => {
                assert!(!cx.has_active_drag() && self.dragging_pane.is_none());
                assert_eq!(
                    self.result().unwrap().grid.rows[0][0],
                    Value::Text("🍎".into())
                );
            }
            44 => {
                let dir = self.sessions[0]._scratch.as_ref().unwrap().path();
                let a = dir.join("订单.DB");
                let b = dir.join("second.db3");
                rusqlite::Connection::open(&a)
                    .unwrap()
                    .execute_batch("CREATE TABLE orders(id INTEGER PRIMARY KEY)")
                    .unwrap();
                std::fs::copy(&a, &b).unwrap();
                let script = dir.join("first.sql");
                let text = dir.join("second.TXT");
                std::fs::write(&script, "DROP TABLE orders;").unwrap();
                std::fs::write(&text, "SELECT 2;").unwrap();
                self.open_dropped(&[script, a, text, b], window, cx);
            }
            45 => {
                assert_eq!((self.sessions.len(), self.current), (3, 1));
                assert!(self.sessions[1..].iter().all(|ws| ws.db.read_only()));
                assert_eq!(
                    self.sessions[0].output.sets[0].grid.rows[0][0],
                    Value::Text("🍎".into())
                );
                let ws = self.active().unwrap();
                assert_eq!(ws.label, "订单.DB");
                assert_eq!(ws.tabs.len(), 2);
                assert_eq!(ws.editor().input.read(cx).text(), "DROP TABLE orders;");
                assert_eq!(ws.tabs[1].title, "second.TXT");
                assert!(ws.history.is_empty() && self.result().is_none() && !ws.dirty(cx));
                let dirty = ws.tabs[1].input.clone();
                dirty.update(cx, |input, cx| input.set_value("SELECT 3;", window, cx));
                self.sessions[1].move_tab(dirty.entity_id(), 0);
                self.tab_action(dirty.entity_id(), tabs::TabAction::Close, window, cx);
                assert!(self.dialog.is_some());
            }
            46 => {
                self.dismiss(window, cx);
                let ws = self.active().unwrap();
                assert!(ws.tabs[0].dirty(cx));
                assert_eq!(ws.editor().title, "first.sql");
                let dir = self.sessions[0]._scratch.as_ref().unwrap().path();
                self.open_dropped(&[dir.join("second.TXT"), dir.join("订单.DB")], window, cx);
            }
            47 => {
                assert_eq!((self.sessions.len(), self.current), (3, 1));
                let ws = self.active().unwrap();
                assert_eq!((ws.tabs.len(), ws.tab), (3, 2));
                assert!(ws.tabs[0].dirty(cx));
                let id = ws.editor().input.entity_id();
                self.tab_action(id, tabs::TabAction::Close, window, cx);
                self.tab_action(id, tabs::TabAction::Close, window, cx);
                assert_eq!(self.active().unwrap().tabs.len(), 2);
                assert!(self.dialog.is_none());
            }
            _ => return true,
        }

        false
    }
}
