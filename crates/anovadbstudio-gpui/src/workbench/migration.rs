//! Import only the versioned document explicitly exported by the original app.
//! Never inspect WebView databases, resolve SSH files or open imported endpoints.
use super::*;
use forms::profiles::{self, Endpoint, Profile};
use hub::{Library, Snippet};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeSet,
    fs,
    io::{ErrorKind, Read, Write},
};
use tempfile::NamedTempFile;

const MAX_PACKAGE: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    format: String,
    version: u8,
    preferences: Option<Settings>,
    layout: Option<dock::Layout>,
    profiles: Vec<Profile>,
    snippets: Vec<Snippet>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    theme: String,
    language: String,
    command_shortcut: String,
    history: String,
}

impl Preferences {
    pub(super) fn command_shortcut(&self) -> &'static str {
        match self.command_key {
            0 => "Ctrl+P / Ctrl+Shift+P",
            1 => "Ctrl+K",
            _ => "禁用",
        }
    }
    fn describe(&self) -> String {
        format!(
            "{} · {} · {} · 历史{}",
            if self.dark { "深色" } else { "浅色" },
            if self.language == 1 {
                "English"
            } else {
                "中文"
            },
            self.command_shortcut(),
            ["停用", "仅会话", "保存摘要"][self.history.min(2)]
        )
    }
    fn legacy_fields(&self) -> (bool, usize, usize, usize) {
        (self.dark, self.language, self.command_key, self.history)
    }

    fn import_settings(&mut self, input: Settings) -> Outcome<()> {
        let choice = |value: String, options: &[&str]| {
            options
                .iter()
                .position(|option| *option == value)
                .ok_or("原版偏好取值无效")
        };
        self.dark = choice(input.theme, &["light", "dark"])? == 1;
        self.language = choice(input.language, &["zh-CN", "en"])?;
        self.command_key = choice(input.command_shortcut, &["shift-p", "k", "disabled"])?;
        self.history = choice(input.history, &["disabled", "session", "metadata"])?;
        if self.history != 2 {
            self.summaries.clear();
        }
        Ok(())
    }
}

fn read(path: &Path, max: usize) -> Outcome<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() && meta.len() <= max as u64 => {}
        _ => return Err("请选择大小在限制内的普通文件，并检查本机配置文件".into()),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(max as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "读取配置失败")?;
    if bytes.len() > max {
        return Err("配置文件超过大小限制".into());
    }
    Ok(Some(bytes))
}

fn encode<T: Serialize>(value: &T) -> Outcome<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| "无法编码配置".into())
}

struct Change {
    path: PathBuf,
    limit: usize,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

impl Change {
    fn load<T: DeserializeOwned + Default>(path: PathBuf, limit: usize) -> Outcome<(Self, T)> {
        let before = read(&path, limit)?;
        let data = before
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|_| "本机配置格式无效，已停止导入")?
            .unwrap_or_default();
        Ok((
            Self {
                path,
                limit,
                before,
                after: Vec::new(),
            },
            data,
        ))
    }

    fn prepare(mut self, data: &impl Serialize) -> Outcome<Self> {
        self.after = encode(data)?;
        if self.after.len() > self.limit {
            return Err(format!("导入后的配置超过 {} KiB", self.limit / 1024));
        }
        Ok(self)
    }

    fn stage(&self, bytes: &[u8]) -> std::io::Result<NamedTempFile> {
        let mut tmp = NamedTempFile::new_in(self.path.parent().ok_or(ErrorKind::InvalidInput)?)?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;
        Ok(tmp)
    }
}

struct Plan {
    changes: Vec<Change>,
    details: String,
    prefs: Option<Preferences>,
    added_profiles: usize,
    added_snippets: usize,
}

impl Plan {
    fn preview(source: &Path, config: PathBuf, mut prefs: Preferences) -> Outcome<Self> {
        let data = read(source, MAX_PACKAGE)?.ok_or("迁移文件不存在")?;
        let package: Package = serde_json::from_slice(&data)
            .map_err(|_| "无法解析原版导出的 JSON。请检查字段、编码和文件版本")?;
        if package.format != "anovadbstudio-webview" || package.version != 1 {
            return Err("不支持的迁移文件版本".into());
        }
        let mut plan = Self {
            changes: vec![],
            details: String::new(),
            prefs: None,
            added_profiles: 0,
            added_snippets: 0,
        };
        if !package.profiles.is_empty() {
            plan.profiles(
                config.with_file_name("native-connections.json"),
                package.profiles,
            )?;
        }
        if !package.snippets.is_empty() {
            plan.snippets(
                config.with_file_name("native-snippets.json"),
                package.snippets,
            )?;
        }
        let mut changed = false;
        if let Some(settings) = package.preferences {
            let old_fields = prefs.legacy_fields();
            let previous = prefs.describe();
            prefs.import_settings(settings)?;
            if old_fields != prefs.legacy_fields() {
                plan.details.push_str(&format!(
                    "\n当前偏好：{previous}\n应用偏好：{}\n",
                    prefs.describe()
                ));
                if prefs.history == 0 {
                    plan.details
                        .push_str("停用历史会清除本机历史摘要和当前会话的 SQL 历史。\n");
                } else if prefs.history == 1 {
                    plan.details.push_str("仅会话模式会清除本机历史摘要。\n");
                }
                changed = true;
            }
        }
        if let Some(layout) = package.layout
            && let Some(description) = prefs.import_layout(layout)?
        {
            plan.details.push_str(&format!(
                "\n将替换当前停靠布局并显示对象面板。\n{description}\n"
            ));
            changed = true;
        }
        if changed {
            let (change, _): (_, Preferences) = Change::load(config, hub::MAX_BYTES)?;
            plan.changes.push(change.prepare(&prefs)?);
            plan.prefs = Some(prefs);
        }
        Ok(plan)
    }

    fn profiles(&mut self, path: PathBuf, incoming: Vec<Profile>) -> Outcome<()> {
        if incoming.len() > profiles::MAX_PROFILES {
            return Err("最多导入 128 个连接".into());
        }
        let (change, mut items): (_, Vec<Profile>) = Change::load(path, profiles::MAX_BYTES)?;
        profiles::validate(&items)?;
        let mut endpoints = items
            .iter()
            .map(|p| encode(&p.endpoint))
            .collect::<Outcome<BTreeSet<_>>>()?;
        let count = incoming.len();
        for mut profile in incoming {
            let base = profile.name.trim().to_string();
            let mut index = 1;
            loop {
                let suffix = if index == 1 {
                    String::new()
                } else {
                    format!(" ({index})")
                };
                profile.name = format!(
                    "{}{suffix}",
                    &base[..base.floor_char_boundary(128 - suffix.len())]
                );
                if !items.iter().any(|p| p.name == profile.name) {
                    break;
                }
                index += 1;
            }
            profiles::validate(std::slice::from_ref(&profile))?;
            if !endpoints.insert(encode(&profile.endpoint)?) {
                continue;
            }
            let kind = match &profile.endpoint {
                Endpoint::Sqlite { read_only, path } => format!(
                    "SQLite {} · {}",
                    if *read_only { "只读" } else { "读写" },
                    path.display()
                ),
                Endpoint::Remote {
                    dialect,
                    config,
                    ssh,
                } => format!(
                    "{dialect:?} · {}:{} · {} · {}",
                    config.host,
                    config.port,
                    if config.tls { "TLS" } else { "无 TLS" },
                    ssh.as_ref()
                        .map(|s| format!("SSH {}:{}", s.host, s.port))
                        .unwrap_or_else(|| "直连".into())
                ),
            };
            self.details
                .push_str(&format!("连接　{} · {kind}\n", profile.name));
            items.push(profile);
            self.added_profiles += 1;
        }
        profiles::validate(&items)?;
        self.details.push_str(&format!(
            "新增 {} 个连接，跳过 {} 个已有端点。\n",
            self.added_profiles,
            count - self.added_profiles
        ));
        if self.added_profiles > 0 {
            self.changes.push(change.prepare(&items)?);
        }
        Ok(())
    }

    fn snippets(&mut self, path: PathBuf, incoming: Vec<Snippet>) -> Outcome<()> {
        let (change, mut items): (_, Vec<Snippet>) = Change::load(path, hub::MAX_BYTES)?;
        Library::validate(&items)?;
        Library::validate(&incoming)?;
        let count = incoming.len();
        for snippet in incoming {
            if items
                .iter()
                .any(|s| s.name == snippet.name && s.sql == snippet.sql)
            {
                continue;
            }
            self.details.push_str(&format!(
                "片段　{} · {} 字符\n",
                snippet.name,
                snippet.sql.chars().count()
            ));
            items.push(snippet);
            self.added_snippets += 1;
        }
        Library::validate(&items)?;
        self.details.push_str(&format!(
            "新增 {} 条明文 SQL 片段，跳过 {} 条重复项。\n",
            self.added_snippets,
            count - self.added_snippets
        ));
        if self.added_snippets > 0 {
            self.changes.push(change.prepare(&items)?);
        }
        Ok(())
    }

    // Recheck every destination while holding the normal writers' locks. Stage
    // both versions before publishing any file. Each rename is atomic, and a
    // later failure rolls back earlier renames while the locks are still held.
    fn commit(&self) -> Outcome<()> {
        let mut locks = Vec::new();
        let mut staged = Vec::new();
        let mut backups = Vec::new();
        for change in &self.changes {
            fs::create_dir_all(change.path.parent().ok_or("找不到配置目录")?)
                .map_err(|_| "无法创建配置目录")?;
            locks.push(config_lock(&change.path).map_err(|_| "配置忙，请稍后重试")?);
            if read(&change.path, change.limit)? != change.before {
                return Err("预览后配置已变更，请重新导入".into());
            }
            staged.push(
                change
                    .stage(&change.after)
                    .map_err(|_| "无法准备配置文件")?,
            );
            backups.push(
                change
                    .before
                    .as_ref()
                    .map(|bytes| change.stage(bytes))
                    .transpose()
                    .map_err(|_| "无法暂存原配置")?,
            );
        }
        self.publish(staged, backups)
    }

    fn publish(
        &self,
        staged: Vec<NamedTempFile>,
        backups: Vec<Option<NamedTempFile>>,
    ) -> Outcome<()> {
        for (i, (change, file)) in self.changes.iter().zip(staged).enumerate() {
            let failed = if change.before.is_some() {
                file.persist(&change.path).is_err()
            } else {
                file.persist_noclobber(&change.path).is_err()
            };
            if failed {
                let mut restored = true;
                for (earlier, backup) in self.changes[..i].iter().zip(backups) {
                    restored &= match backup {
                        Some(old) => old.persist(&earlier.path).is_ok(),
                        None => fs::remove_file(&earlier.path).is_ok(),
                    };
                }
                return Err(if restored {
                    "保存失败，已保留原配置"
                } else {
                    "配置仅部分恢复，请检查本机连接及片段后重试"
                }
                .into());
            }
        }
        Ok(())
    }
}

impl Workbench {
    pub(super) fn import_legacy(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        self.pick_file(
            rfd::AsyncFileDialog::new()
                .set_title("选择原版「命令 → 偏好设置」导出的配置")
                .add_filter("JSON · 1 MiB", &["json"]),
            false,
            |this, path, win, cx| this.preview_legacy_file(path, win, cx),
            win,
            cx,
        );
    }

    fn preview_legacy_file(&mut self, path: PathBuf, win: &mut Window, cx: &mut Context<Self>) {
        let prefs = self.prefs.clone();
        self.task(
            "预览原版配置",
            move || Plan::preview(&path, Preferences::path().ok_or("找不到本机配置目录")?, prefs),
            |this, plan, win, cx| {
                if plan.changes.is_empty() {
                    this.info("导入原版配置", format!("没有需要导入的变更。\n{}", plan.details), win, cx);
                    return;
                }
                this.confirm(
                    "导入原版配置",
                    format!("请确认来源可信。只保存配置，不打开连接或运行 SQL。保留既有连接和片段，SSH 文件需重新选择。\n\n{}", plan.details),
                    "确认导入",
                    move |this, win, cx| {
                        this.task("导入原版配置", move || {
                            plan.commit()?;
                            let library = (plan.added_snippets > 0).then(Library::load);
                            Ok((plan.prefs, library, plan.added_profiles, plan.added_snippets))
                        }, |this, (prefs, library, profiles, snippets), win, cx| {
                            if let Some(prefs) = prefs {
                                if this.prefs.dock != prefs.dock || this.prefs.show_sidebar != prefs.show_sidebar {
                                    this.maximize = false;
                                }
                                this.prefs = prefs;
                                this.update_settings(this.prefs.history, this.prefs.run_key, this.prefs.language, cx);
                                crate::apply_theme(this.prefs.dark, Some(win), cx);
                            }
                            if let Some(library) = library {
                                this.library = library;
                            }
                            this.status = format!("配置导入完成，新增 {profiles} 个连接、{snippets} 条片段");
                        }, win, cx);
                    },
                    win, cx,
                );
            }, win, cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const EXPORTED: &str = include_str!("../../../../tests/integration/gpui-migration.json");

    fn package() -> serde_json::Value {
        serde_json::from_str(EXPORTED).unwrap()
    }

    #[::core::prelude::v1::test]
    fn imports_only_explicit_complete_layouts_and_previews_the_split() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("original.json");
        let config = dir.path().join("native-workbench.json");
        let layout: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/integration/gpui-layout.json"
        ))
        .unwrap();
        let mut data = package();
        data["preferences"] = json!(null);
        data["profiles"] = json!([]);
        data["snippets"] = json!([]);
        data["layout"] = layout.clone();
        let preview = |data: &serde_json::Value, prefs: Preferences| {
            fs::write(&source, encode(data).unwrap()).unwrap();
            Plan::preview(&source, config.clone(), prefs)
        };
        let plan = preview(
            &data,
            Preferences {
                show_sidebar: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(plan.details.contains("左 30%「对象」"));
        assert!(plan.details.contains("查询（当前） / 结果"));
        assert!(!config.exists());
        plan.commit().unwrap();
        let prefs: Preferences = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        assert!(prefs.show_sidebar);
        assert_eq!(prefs.dock, Some(serde_json::from_value(layout).unwrap()));
        assert!(preview(&data, prefs.clone()).unwrap().changes.is_empty());
        for (field, value) in [
            ("/root/Split/ratio", json!(0)),
            (
                "/root/Split/children/1/Group/tabs",
                json!(["Sql", "Explorer"]),
            ),
            ("/root/Split/children/0/Group/active", json!("Results")),
            (
                "/floating",
                json!({"pane":"Sql","x":1,"y":2,"width":300,"height":210}),
            ),
        ] {
            let mut invalid = data.clone();
            *invalid["layout"].pointer_mut(field).unwrap() = value;
            assert!(preview(&invalid, prefs.clone()).is_err());
        }
        let mut settings_only = package();
        settings_only["profiles"] = json!([]);
        settings_only["snippets"] = json!([]);
        let plan = preview(&settings_only, prefs.clone()).unwrap();
        assert_eq!(plan.prefs.unwrap().dock, prefs.dock);
    }

    #[::core::prelude::v1::test]
    fn export_fixture_survives_preview_confirm_and_repeat_import() {
        let dir = tempfile::tempdir().unwrap();
        let path = |file| dir.path().join(file);
        let input = path("original.json");
        let config = path("native-workbench.json");
        let connections = path("native-connections.json");
        let snippets = path("native-snippets.json");
        let prefs = Preferences {
            timeout: 1234,
            capture: true,
            run_key: 2,
            ..Default::default()
        };
        fs::write(&input, EXPORTED).unwrap();
        let plan = Plan::preview(&input, config.clone(), prefs).unwrap();
        assert_eq!(plan.changes.len(), 3);
        assert!(plan.details.contains("SSH"));
        assert!(!plan.details.contains("SELECT"));
        assert!(!config.exists() && !snippets.exists() && !connections.exists());
        // The dialog commits exactly its in-memory preview, never a replacement source.
        fs::write(&input, "replaced").unwrap();
        plan.commit().unwrap();
        let prefs: Preferences = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        assert!(!prefs.dark && prefs.capture);
        assert_eq!((prefs.timeout, prefs.run_key), (1234, 2));
        assert_eq!(
            (prefs.command_key, prefs.history, prefs.language),
            (1, 0, 1)
        );
        for (file, section) in [(connections, "profiles"), (snippets, "snippets")] {
            let actual: serde_json::Value =
                serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
            assert_eq!(actual, package()[section]);
        }
        fs::write(&input, EXPORTED).unwrap();
        assert!(
            Plan::preview(&input, config, prefs)
                .unwrap()
                .changes
                .is_empty()
        );
    }

    #[::core::prelude::v1::test]
    fn merges_sqlite_profiles_without_overwriting_names_or_opening_files() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("export.json");
        let config = dir.path().join("native-workbench.json");
        let profiles = dir.path().join("native-connections.json");
        let snippets = dir.path().join("native-snippets.json");
        let db = dir.path().join("客户.db");
        let mut package = package();
        let name = "reports @ db.internal";
        let item = json!({"name": name, "group": "工作", "favorite": true, "endpoint": {
            "engine": "sqlite", "path": db, "read_only": true
        }});
        package["preferences"] = json!(null);
        fs::write(&profiles, encode(&package["profiles"]).unwrap()).unwrap();
        package["profiles"] = json!([item, item]);
        fs::write(
            &snippets,
            r#"[{"name":"示例","favorite":false,"sql":"SELECT 2"}]"#,
        )
        .unwrap();
        fs::write(&input, encode(&package).unwrap()).unwrap();
        let plan = Plan::preview(&input, config.clone(), Preferences::default()).unwrap();
        assert_eq!(plan.added_profiles, 1);
        plan.commit().unwrap();
        assert!(!db.exists() && !config.exists());
        let items: Vec<Profile> = serde_json::from_slice(&fs::read(&profiles).unwrap()).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, name);
        assert_eq!(items[1].name, format!("{name} (2)"));
        assert!(items[1].favorite && items[1].group == "工作");
        assert!(matches!(
            items[1].endpoint,
            Endpoint::Sqlite {
                read_only: true,
                ..
            }
        ));
        let items: Vec<Snippet> = serde_json::from_slice(&fs::read(&snippets).unwrap()).unwrap();
        assert_eq!(
            (&items[0].sql[..], &items[1].sql[..]),
            ("SELECT 2", "SELECT 1")
        );
        assert!(
            Plan::preview(&input, config, Preferences::default())
                .unwrap()
                .changes
                .is_empty()
        );
    }

    #[::core::prelude::v1::test]
    fn rejects_untrusted_fields_sizes_and_versions() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("export.json");
        let preview = || {
            Plan::preview(
                &input,
                dir.path().join("native-workbench.json"),
                Preferences::default(),
            )
        };
        for (field, value) in [
            ("/version", json!(42)),
            ("/format", json!("unrelated")),
            ("/preferences/theme", json!("system")),
            (
                "/profiles/0/endpoint/config/host",
                json!("user@example.test"),
            ),
            ("/profiles/0/endpoint/ssh/port", json!(0)),
            ("/snippets/0/sql", json!("x".repeat(16_385))),
        ] {
            let mut invalid = package();
            *invalid.pointer_mut(field).unwrap() = value;
            fs::write(&input, encode(&invalid).unwrap()).unwrap();
            assert!(preview().is_err(), "{field}");
        }
        for field in [
            "",
            "/profiles/0/endpoint",
            "/profiles/0/endpoint/config",
            "/profiles/0/endpoint/ssh",
            "/snippets/0",
        ] {
            let mut invalid = package();
            invalid.pointer_mut(field).unwrap()["password"] = json!("secret");
            fs::write(&input, encode(&invalid).unwrap()).unwrap();
            assert!(preview().is_err(), "{field}");
        }
        fs::write(&input, vec![0u8; MAX_PACKAGE + 1]).unwrap();
        assert!(preview().is_err());
    }

    #[::core::prelude::v1::test]
    fn stale_locked_or_corrupt_destinations_leave_all_sections_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("export.json");
        let config = dir.path().join("native-workbench.json");
        let snippets = dir.path().join("native-snippets.json");
        let preview = || Plan::preview(&input, config.clone(), Preferences::default());
        fs::write(&input, EXPORTED).unwrap();
        let plan = preview().unwrap();
        let lock = config_lock(&config).unwrap();
        assert!(plan.commit().is_err());
        drop(lock);
        fs::write(&snippets, b"[]").unwrap();
        assert!(plan.commit().is_err());
        fs::write(&snippets, b"corrupt").unwrap();
        assert!(preview().is_err());
        assert_eq!(fs::read(&snippets).unwrap(), b"corrupt");
        assert!(!config.exists() && !dir.path().join("native-connections.json").exists());
        fs::write(&snippets, b"[]").unwrap();
        fs::write(&config, b"corrupt").unwrap();
        assert!(preview().is_err());
        assert!(Preferences::default().save_to(&config).is_err());
        assert_eq!(fs::read(config).unwrap(), b"corrupt");
    }

    #[::core::prelude::v1::test]
    fn publish_failure_restores_both_existing_and_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("export.json");
        let config = dir.path().join("native-workbench.json");
        let profiles = dir.path().join("native-connections.json");
        let snippets = dir.path().join("native-snippets.json");
        fs::write(&input, EXPORTED).unwrap();
        fs::write(&profiles, b"[]").unwrap();
        let plan = Plan::preview(&input, config.clone(), Preferences::default()).unwrap();
        let staged = plan
            .changes
            .iter()
            .map(|change| change.stage(&change.after).unwrap())
            .collect();
        let backups = plan
            .changes
            .iter()
            .map(|change| {
                change
                    .before
                    .as_ref()
                    .map(|bytes| change.stage(bytes).unwrap())
            })
            .collect();
        // A destination that already appeared at publish time must not be overwritten.
        fs::write(&config, "other").unwrap();
        assert!(plan.publish(staged, backups).is_err());
        assert!(!snippets.exists());
        assert_eq!(fs::read(&config).unwrap(), b"other");
        assert_eq!(fs::read(profiles).unwrap(), b"[]");
    }
}
