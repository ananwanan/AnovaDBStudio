//! Opt-in connection metadata. Credentials, key material and SSH file paths
//! never enter the serializable model.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
};

pub(in crate::workbench) const MAX_BYTES: usize = 512 * 1024;
pub(in crate::workbench) const MAX_PROFILES: usize = 128;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::workbench) struct Profile {
    pub(in crate::workbench) name: String,
    pub(in crate::workbench) group: String,
    pub(in crate::workbench) favorite: bool,
    pub(in crate::workbench) endpoint: Endpoint,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "engine", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::workbench) enum Endpoint {
    Sqlite {
        path: PathBuf,
        read_only: bool,
    },
    Remote {
        dialect: Dialect,
        config: ConnectionConfig,
        ssh: Option<JumpHost>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::workbench) struct JumpHost {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub private_key: bool,
    pub custom_hosts: bool,
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

pub(super) fn validate_endpoint(config: &ConnectionConfig) -> Outcome<()> {
    config.validate().map_err(|e| e.to_string())?;
    if config.host.contains(['/', '\\', '@'])
        || config.database.contains("://")
        || config.username.contains("://")
    {
        return Err("请分别填写主机、数据库及用户名，不能填写连接 URL".into());
    }
    Ok(())
}

pub(in crate::workbench) fn validate(items: &[Profile]) -> Outcome<()> {
    if items.len() > MAX_PROFILES {
        return Err("最多保存 128 个连接".into());
    }
    let mut names = BTreeSet::new();
    for item in items {
        if !valid_text(&item.name, 128)
            || !names.insert(&item.name)
            || !item.group.is_empty() && !valid_text(&item.group, 128)
        {
            return Err("连接名称不能为空或重复。名称及分组上限为 128 字节".into());
        }
        match &item.endpoint {
            Endpoint::Sqlite { path, .. } => {
                if !path.is_absolute() || !path.to_str().is_some_and(|s| valid_text(s, 32_768)) {
                    return Err("无效的 SQLite 文件路径".into());
                }
            }
            Endpoint::Remote { config, ssh, .. } => {
                validate_endpoint(config)?;
                if let Some(jump) = ssh
                    && (jump.port == 0
                        || !valid_text(&jump.host, 253)
                        || jump.host.contains(['/', '\\', '@'])
                        || !valid_text(&jump.username, 255)
                        || jump.username.contains("://"))
                {
                    return Err("无效的 SSH 连接信息".into());
                }
            }
        }
    }
    Ok(())
}

fn location() -> Outcome<PathBuf> {
    Preferences::path()
        .map(|p| p.with_file_name("native-connections.json"))
        .ok_or_else(|| "找不到当前用户的配置目录".into())
}

fn load(path: &Path) -> Outcome<Vec<Profile>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_BYTES as u64 => {}
        _ => return Err("连接配置不可用或超过 512 KiB".into()),
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "读取连接配置失败")?;
    if bytes.len() > MAX_BYTES {
        return Err("连接配置超过 512 KiB".into());
    }
    let mut items: Vec<Profile> =
        serde_json::from_slice(&bytes).map_err(|_| "连接配置格式无效，已保留原文件")?;
    validate(&items)?;
    items.sort_by(|a, b| (!a.favorite, &a.group, &a.name).cmp(&(!b.favorite, &b.group, &b.name)));
    Ok(items)
}

fn update(path: &Path, expected: Option<&Profile>, replacement: Option<Profile>) -> Outcome<()> {
    let dir = path.parent().ok_or("无效的配置目录")?;
    fs::create_dir_all(dir).map_err(|_| "无法创建配置目录")?;
    let _lock = config_lock(path).map_err(|_| "其他窗口正在修改连接配置，请稍后重试")?;
    let mut items = load(path)?;
    if let Some(previous) = expected {
        let stale = "配置已变更，请重新打开连接列表";
        let ix = items
            .iter()
            .position(|p| p.name == previous.name)
            .ok_or(stale)?;
        // Another process may have saved or replaced a profile while the
        // form was open. Compare just this entry under the file lock.
        if serde_json::to_vec(&items[ix]).map_err(|_| stale)?
            != serde_json::to_vec(previous).map_err(|_| stale)?
        {
            return Err(stale.into());
        }
        items.remove(ix);
    }
    if let Some(item) = replacement {
        items.push(item);
    }
    validate(&items)?;
    let bytes = serde_json::to_vec_pretty(&items).map_err(|_| "无法编码连接配置")?;
    if bytes.len() > MAX_BYTES {
        return Err("连接配置超过 512 KiB".into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| "无法创建临时文件")?;
    tmp.write_all(&bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| "写入连接配置失败")?;
    tmp.persist(path).map_err(|_| "保存连接配置失败")?;
    Ok(())
}

impl Workbench {
    pub(in crate::workbench) fn profiles(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        self.dialog = None;
        self.task("读取连接配置", || load(&location()?), |this, items, win, cx| {
            let message = if items.is_empty() {
                "暂无已保存的连接。在远程连接窗口点击“保存配置”，或选择一个已有 SQLite 文件。"
            } else {
                "收藏的连接排在前面。打开配置后可以修改名称、分组及收藏状态。密码仅由系统凭据库保存。"
            };
            let fields=if items.is_empty() {vec![]} else {vec![Field::Text("搜索连接或分组",String::new())]};
            this.form("连接管理", message, fields, ("关闭", Form::Profiles(items)), win, cx)
        }, win, cx);
    }

    pub(super) fn profile_list(&self, items: &[Profile], search: &str, cx: &Context<Self>) -> Div {
        let mut list = v_flex().gap_1();
        let mut matched = false;
        for (ix, profile) in items.iter().enumerate() {
            let label = match &profile.endpoint {
                Endpoint::Sqlite { read_only, .. } => if *read_only {
                    "SQLite · 只读"
                } else {
                    "SQLite · 读写"
                }
                .to_owned(),
                Endpoint::Remote {
                    dialect,
                    config,
                    ssh,
                } => format!(
                    "{} · {} @ {}{}{}",
                    connections::engine(*dialect),
                    config.database,
                    config.host,
                    if config.tls { " · TLS" } else { "" },
                    if ssh.is_some() { " · SSH" } else { "" }
                ),
            };
            let prefix = if profile.favorite { "★ " } else { "" };
            let name = if profile.group.is_empty() {
                profile.name.clone()
            } else {
                format!("{} / {}", profile.group, profile.name)
            };
            if !search.is_empty()
                && !name.to_lowercase().contains(search)
                && !label.to_lowercase().contains(search)
            {
                continue;
            }
            matched = true;
            list = list.child(
                h_flex()
                    .gap_2()
                    .py_1()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(format!("{prefix}{name}")))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(label),
                            ),
                    )
                    .child(
                        Button::new(("profile-open", ix))
                            .small()
                            .outline()
                            .label("打开配置")
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.profile_action(ix, false, win, cx)
                            })),
                    )
                    .child(
                        Button::new(("profile-delete", ix))
                            .small()
                            .ghost()
                            .label("移除")
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.profile_action(ix, true, win, cx)
                            })),
                    ),
            );
        }
        list.when(!matched && !search.is_empty(), |el| {
            el.child("未找到匹配的连接")
        })
    }

    fn profile_action(
        &mut self,
        index: usize,
        remove: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Form::Profiles(items)) = self.dialog.as_ref().map(|d| &d.form) else {
            return;
        };
        let Some(item) = items.get(index).cloned() else {
            return;
        };
        if remove {
            let previous = self.dialog.take();
            self.confirm(
                "移除连接配置",
                format!(
                    "移除“{}”的本地配置？数据库文件、已打开的连接及系统凭据不受影响。",
                    item.name
                ),
                "移除配置",
                move |this, win, cx| {
                    this.task(
                        "移除配置",
                        move || update(&location()?, Some(&item), None),
                        |this, (), win, cx| this.profiles(win, cx),
                        win,
                        cx,
                    );
                },
                win,
                cx,
            );
            if let Some(d) = self.dialog.as_mut() {
                d.previous = previous.map(Box::new);
            }
        } else {
            match &item.endpoint {
                Endpoint::Sqlite { path, read_only } => {
                    self.local_profile(path.clone(), *read_only, Some(&item), win, cx)
                }
                Endpoint::Remote { dialect, .. } => {
                    self.remote_form(*dialect, Some(&item), win, cx)
                }
            }
        }
    }

    pub(super) fn save_profile(&mut self, win: &mut Window, cx: &mut Context<Self>) -> Outcome<()> {
        let d = self.dialog.as_ref().ok_or("连接窗口已关闭")?;
        let v = d.values(cx, false);
        let (old, endpoint) = match &d.form {
            Form::LocalProfile(path, old) => (
                old.clone(),
                Endpoint::Sqlite {
                    path: path.clone(),
                    read_only: v[3] == "只读",
                },
            ),
            Form::Connect(dialect, old) => {
                (old.clone(), connections::profile_endpoint(*dialect, &v)?)
            }
            _ => return Err("不支持保存该配置".into()),
        };
        let item = Profile {
            name: v[0].trim().to_owned(),
            group: v[1].trim().into(),
            favorite: v[2] == "收藏",
            endpoint,
        };
        self.task(
            "保存连接配置",
            move || {
                update(&location()?, old.as_deref(), Some(item.clone()))?;
                Ok(item)
            },
            move |this, saved, _, _| {
                if let Some(dialog) = this.dialog.as_mut() {
                    if let Form::Connect(_, old) | Form::LocalProfile(_, old) = &mut dialog.form {
                        *old = Some(Box::new(saved));
                    }
                    dialog.notice = Some("已保存连接配置，密码与 SSH 文件未写入配置".into());
                }
            },
            win,
            cx,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> Profile {
        Profile {
            name: name.into(),
            group: "测试组".into(),
            favorite: false,
            endpoint: Endpoint::Remote {
                dialect: Dialect::PostgreSql,
                config: ConnectionConfig {
                    host: "localhost".into(),
                    port: 5432,
                    database: "db".into(),
                    username: "user".into(),
                    tls: true,
                    connect_timeout_ms: 10000,
                },
                ssh: None,
            },
        }
    }
    #[::core::prelude::v1::test]
    fn metadata_updates_preserve_other_profiles_and_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        update(&path, None, Some(item("A"))).unwrap();
        assert!(update(&path, None, Some(item("A"))).is_err());
        let mut favorite = item("Z");
        favorite.favorite = true;
        update(&path, None, Some(favorite.clone())).unwrap();
        assert_eq!(load(&path).unwrap()[0].name, "Z");
        update(&path, Some(&item("A")), Some(item("B"))).unwrap();
        assert!(update(&path, Some(&item("Z")), None).is_err());
        update(&path, Some(&favorite), None).unwrap();
        assert_eq!(load(&path).unwrap()[0].name, "B");
        assert!(!fs::read_to_string(&path).unwrap().contains("password"));
        fs::write(&path, b"corrupt").unwrap();
        assert!(update(&path, None, Some(item("C"))).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"corrupt");
    }
    #[::core::prelude::v1::test]
    fn local_profiles_retain_modes_and_never_create_or_remove_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("data.db");
        let path = dir.path().join("connections.json");
        let mut p = item("Local");
        p.endpoint = Endpoint::Sqlite {
            path: db.clone(),
            read_only: true,
        };
        update(&path, None, Some(p.clone())).unwrap();
        let items = load(&path).unwrap();
        assert!(matches!(
            items[0].endpoint,
            Endpoint::Sqlite {
                read_only: true,
                ..
            }
        ));
        assert!(!db.exists());
        fs::write(&db, b"untouched").unwrap();
        update(&path, Some(&p), None).unwrap();
        assert_eq!(fs::read(&db).unwrap(), b"untouched");
    }

    #[::core::prelude::v1::test]
    fn metadata_rejects_secret_fields_and_connection_urls() {
        let mut p = item("Test");
        let mut json = serde_json::to_value(&p).unwrap();
        json["endpoint"]["password"] = serde_json::json!("forbidden");
        assert!(serde_json::from_value::<Profile>(json).is_err());
        if let Endpoint::Remote { config, .. } = &mut p.endpoint {
            config.host = "postgres://user:pass@example.org".into();
        }
        assert!(validate(&[p]).is_err());
    }
}
