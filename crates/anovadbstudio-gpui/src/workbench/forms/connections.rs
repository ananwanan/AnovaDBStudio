use super::profiles::{self, Endpoint, JumpHost, Profile};
use super::*;

const PASSWORD: usize = 7;
const VAULT: usize = 9;
const SSH: usize = 11;
const HOSTS: usize = 16;
const KEY: usize = 17;
const SSH_SECRET: usize = 18;

pub(super) fn engine(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::PostgreSql => "PostgreSQL",
        Dialect::MySql => "MySQL",
        Dialect::MariaDb => "MariaDB",
    }
}

fn common(profile: Option<&Profile>) -> Vec<Field> {
    vec![
        Field::Text(
            "配置名称（可选）",
            profile.map(|p| p.name.clone()).unwrap_or_default(),
        ),
        Field::Text("分组", profile.map(|p| p.group.clone()).unwrap_or_default()),
        Field::Choice(
            "收藏",
            vec!["普通", "收藏"],
            usize::from(profile.is_some_and(|p| p.favorite)),
        ),
    ]
}

pub(super) fn visible(dialog: &Dialog, ix: usize) -> bool {
    if ix == PASSWORD {
        return dialog.choice(VAULT) != 2;
    }
    ix <= SSH
        || dialog.choice(SSH) != 0
            && match ix {
                HOSTS => dialog.choice(HOSTS - 1) == 1,
                KEY => dialog.choice(SSH) == 2,
                _ => true,
            }
}

pub(super) fn selection_changed(
    d: &mut Dialog,
    ix: usize,
    index: usize,
    win: &mut Window,
    cx: &mut Context<Workbench>,
) {
    // Do not reuse a passphrase as an SSH password when changing methods.
    let field = match ix {
        SSH => SSH_SECRET,
        VAULT if index == 2 => PASSWORD,
        _ => return,
    };
    let label = d.fields[field].label;
    d.fields[field] = Entry::new(Field::Secret(label), win, cx);
}

fn configuration(v: &[String]) -> Outcome<ConnectionConfig> {
    let timeout = v[10]
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|s| (1..=60).contains(s))
        .ok_or("连接超时须在 1–60 秒之间")?;
    let config = ConnectionConfig {
        host: v[3].trim().into(),
        port: v[4].trim().parse().map_err(|_| "数据库端口无效")?,
        database: v[5].clone(),
        username: v[6].clone(),
        tls: v[8] == "验证证书",
        connect_timeout_ms: timeout * 1000,
    };
    profiles::validate_endpoint(&config)?;
    Ok(config)
}

fn jump_host(v: &[String]) -> Outcome<Option<JumpHost>> {
    if v[SSH] == "直连" {
        return Ok(None);
    }
    let host = v[12].trim();
    if host.is_empty() || host.contains(['/', '\\', '@']) || v[14].trim().is_empty() {
        return Err("请分别填写 SSH 主机和用户名".into());
    }
    Ok(Some(JumpHost {
        host: host.into(),
        port: v[13].trim().parse().map_err(|_| "SSH 端口无效")?,
        username: v[14].clone(),
        private_key: v[SSH] == "SSH 私钥",
        custom_hosts: v[15] == "指定文件",
    }))
}

pub(super) fn profile_endpoint(dialect: Dialect, v: &[String]) -> Outcome<Endpoint> {
    Ok(Endpoint::Remote {
        dialect,
        config: configuration(v)?,
        ssh: jump_host(v)?,
    })
}

pub(super) fn request(
    dialect: Dialect,
    dialog: &Dialog,
    v: &mut [String],
) -> Outcome<remote::Connect> {
    build_request(
        dialect,
        v,
        dialog.fields[HOSTS].selected.clone(),
        dialog.fields[KEY].selected.clone(),
    )
}

fn build_request(
    dialect: Dialect,
    v: &mut [String],
    hosts: Option<PathBuf>,
    key: Option<PathBuf>,
) -> Outcome<remote::Connect> {
    let config = configuration(v)?;
    let ssh = if let Some(jump) = jump_host(v)? {
        let known_hosts = if jump.custom_hosts {
            hosts.ok_or("请选择已核实的 known_hosts 文件")?
        } else {
            std::env::home_dir()
                .ok_or("无法定位默认 known_hosts，请指定文件")?
                .join(".ssh")
                .join("known_hosts")
        };
        let secret = Zeroizing::new(std::mem::take(&mut v[SSH_SECRET]));
        let authentication = if jump.private_key {
            SshAuthentication::PrivateKey {
                path: key.ok_or("请选择 SSH 私钥文件")?,
                passphrase: (!secret.is_empty()).then_some(secret),
            }
        } else {
            if secret.is_empty() {
                return Err("请填写 SSH 登录密码".into());
            }
            SshAuthentication::Password(secret)
        };
        Some(SshConfig {
            host: jump.host,
            port: jump.port,
            username: jump.username,
            known_hosts,
            authentication,
            connect_timeout: Duration::from_millis(config.connect_timeout_ms),
        })
    } else {
        None
    };
    Ok(remote::Connect {
        dialect,
        config,
        ssh,
        password: Zeroizing::new(std::mem::take(&mut v[PASSWORD])),
        remember: v[VAULT] == "登录后保存",
        use_saved: v[VAULT] == "读取已存密码",
    })
}

impl Workbench {
    pub(in crate::workbench) fn connection_details(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.active() else {
            self.error("请先打开连接");
            cx.notify();
            return;
        };
        let objects = &ws.schema.objects;
        let count = |kind: Kind| objects.iter().filter(|obj| obj.kind == kind).count();
        let counts = format!(
            "目录快照 · {} 个模式或数据库，{} 个对象\n表 {}　视图 {}　索引 {}　触发器 {}",
            ws.schema.namespaces.len(),
            objects.len(),
            count(Kind::Table),
            count(Kind::View) + count(Kind::MaterializedView),
            count(Kind::Index),
            count(Kind::Trigger)
        );
        let clean = |text: &str| {
            text.chars()
                .filter(|c| !c.is_control())
                .take(160)
                .collect::<String>()
        };
        let (description, flags) = match &ws.db {
            Database::Local(db) => {
                let version = anovadbstudio_driver_sqlite::sqlite_version();
                let mode = if db.read_only { "只读" } else { "读写" };
                let file = if ws._scratch.is_some() {
                    ws.label.clone()
                } else {
                    clean(&file_name(&db.path))
                };
                let transaction = if ws.transaction {
                    "手动事务进行中"
                } else {
                    "无打开的手动事务"
                };
                let writable = !db.read_only;
                (
                    format!("SQLite {version} · {mode}\n文件　{file}\n事务　{transaction}"),
                    [true, true, true, writable, writable, true],
                )
            }
            Database::Server(db) => {
                let info = db.connection_info();
                let c = info.capabilities;
                let status = if info.connected {
                    "已连接"
                } else {
                    "已断开"
                };
                let route = if info.ssh { "SSH 隧道" } else { "直连" };
                let tls = if info.tls {
                    "验证 TLS 证书"
                } else {
                    "未启用 TLS"
                };
                (
                    format!(
                        "{} {} · {status}\n连接时数据库　{}\n传输　{route} · {tls}\n事务　当前驱动未报告会话事务状态",
                        ws.db.name(),
                        clean(info.version),
                        clean(info.database)
                    ),
                    [
                        c.query,
                        c.browse,
                        c.transactions,
                        c.editable_rows,
                        c.schema_designer,
                        c.explain,
                    ],
                )
            }
        };
        let mut enabled = Vec::new();
        let mut unavailable = Vec::new();
        for (label, supported) in [
            "SQL 查询",
            "表浏览",
            "事务",
            "数据编辑",
            "结构设计",
            "执行计划",
        ]
        .into_iter()
        .zip(flags)
        {
            if supported {
                enabled.push(label)
            } else {
                unavailable.push(label)
            }
        }
        let mut details = format!(
            "{description}\n\n{counts}\n\n驱动支持　{}",
            enabled.join("、")
        );
        if !unavailable.is_empty() {
            details.push_str(&format!("\n不可用　{}", unavailable.join("、")));
        }
        details.push_str("\n具体操作还受账号权限、表结构和事务状态限制。");
        self.info("连接详情与驱动能力", details, win, cx);
    }

    pub(in crate::workbench) fn connection_form(
        &mut self,
        dialect: Dialect,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remote_form(dialect, None, win, cx)
    }

    pub(super) fn remote_form(
        &mut self,
        dialect: Dialect,
        profile: Option<&Profile>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut fields = common(profile);
        let pg = dialect == Dialect::PostgreSql;
        let (db, jump) = match profile.map(|p| &p.endpoint) {
            Some(Endpoint::Remote { config, ssh, .. }) => (config.clone(), ssh.as_ref()),
            _ => (
                ConnectionConfig {
                    host: "localhost".into(),
                    port: if pg { 5432 } else { 3306 },
                    database: if pg { "postgres" } else { "" }.into(),
                    username: if pg { "postgres" } else { "" }.into(),
                    tls: true,
                    connect_timeout_ms: 10_000,
                },
                None,
            ),
        };
        fields.extend([
            Field::Text("主机", db.host),
            Field::Text("端口", db.port.to_string()),
            Field::Text("数据库", db.database),
            Field::Text("用户名", db.username),
            Field::Secret("数据库密码"),
            Field::Choice("TLS", vec!["验证证书", "关闭"], usize::from(!db.tls)),
            Field::Choice("密码使用", vec!["仅本次", "登录后保存", "读取已存密码"], 0),
            Field::Text(
                "连接超时（秒）",
                db.connect_timeout_ms.div_ceil(1000).to_string(),
            ),
            Field::Choice(
                "连接方式",
                vec!["直连", "SSH 密码", "SSH 私钥"],
                jump.map_or(0, |j| if j.private_key { 2 } else { 1 }),
            ),
            Field::Text("SSH 主机", jump.map(|j| j.host.clone()).unwrap_or_default()),
            Field::Text("SSH 端口", jump.map_or(22, |j| j.port).to_string()),
            Field::Text(
                "SSH 用户",
                jump.map(|j| j.username.clone()).unwrap_or_default(),
            ),
            Field::Choice(
                "主机密钥校验",
                vec!["默认 known_hosts", "指定文件"],
                usize::from(jump.is_some_and(|j| j.custom_hosts)),
            ),
            Field::File("known_hosts"),
            Field::File("SSH 私钥"),
            Field::Secret("SSH 密码 / 口令"),
        ]);
        let engine = engine(dialect);
        let message = "保存配置只记录连接参数。密码可在登录后写入系统凭据库，测试不会保存密码。SSH 文件每次需重新选择，默认主机密钥文件为 ~/.ssh/known_hosts。";
        self.form(
            format!("连接 {engine}"),
            message,
            fields,
            (
                "连接",
                Form::Connect(dialect, profile.cloned().map(Box::new)),
            ),
            win,
            cx,
        );
    }

    pub(super) fn local_profile(
        &mut self,
        path: PathBuf,
        read_only: bool,
        profile: Option<&Profile>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut fields = common(profile);
        if profile.is_none() {
            fields[0] = Field::Text("配置名称", file_name(&path));
        }
        fields.push(Field::Choice(
            "打开模式",
            vec!["读写", "只读"],
            usize::from(read_only),
        ));
        self.form(
            "SQLite 连接配置",
            format!("打开现有文件，不会新建或覆盖文件。\n{}", path.display()),
            fields,
            (
                "打开",
                Form::LocalProfile(path, profile.cloned().map(Box::new)),
            ),
            win,
            cx,
        );
    }

    pub(super) fn open_profile_file(
        &mut self,
        path: PathBuf,
        v: &[String],
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read_only = v[3] == "只读";
        let label = if v[0].trim().is_empty() {
            file_name(&path)
        } else {
            v[0].trim().to_owned()
        };
        self.connect(
            move || {
                if !path.is_file() {
                    return Err("找不到已保存的 SQLite 文件，未创建新文件".into());
                }
                Ok((
                    Database::Local(Arc::new(Sqlite::open(path, read_only, false)?)),
                    label,
                    None,
                ))
            },
            win,
            cx,
        );
    }

    pub(super) fn ssh_file(&self, ix: usize, entry: &Entry, cx: &Context<Self>) -> Div {
        let field = entry.input.entity_id();
        let name = entry
            .selected
            .as_deref()
            .map(file_name)
            .unwrap_or_else(|| "未选择".into());
        h_flex()
            .gap_2()
            .flex_1()
            .min_w_0()
            .child(
                Button::new(("pick-ssh", ix))
                    .small()
                    .outline()
                    .label("选择文件")
                    .on_click(cx.listener(move |this, _, win, cx| {
                        this.pick_file(
                            rfd::AsyncFileDialog::new(),
                            false,
                            move |this, path, _, _| {
                                if let Some(d) = this.dialog.as_mut()
                                    && let Some(entry) = d.fields.get_mut(ix)
                                    && entry.input.entity_id() == field
                                {
                                    entry.selected = Some(path);
                                    d.notice = None;
                                }
                            },
                            win,
                            cx,
                        );
                    })),
            )
            .child(div().truncate().flex_1().child(name))
    }

    fn credential_action(
        &mut self,
        forget: bool,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome<()> {
        let d = self.dialog.as_ref().ok_or("没有连接窗口")?;
        let Form::Connect(dialect, _) = d.form else {
            return Err("请选择远程连接".into());
        };
        let mut values = d.values(cx, !forget);
        if forget {
            let config = configuration(&values)?;
            let previous = self.dialog.take();
            let description = format!(
                "将从系统凭据库移除 {} 用户 {} 在 {}:{}/{} 的登录密码。已打开的连接不受影响。",
                engine(dialect),
                config.username,
                config.host,
                config.port,
                config.database
            );
            self.confirm(
                "移除系统凭据",
                description,
                "移除密码",
                move |this, win, cx| {
                    this.task(
                        "移除系统凭据",
                        move || Remote::forget(dialect, &config),
                        |this, msg, _, _| this.status = msg,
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
            let req = request(dialect, d, &mut values)?;
            self.task(
                "测试连接",
                move || Remote::test(req),
                |this, version, _, _| {
                    if let Some(d) = this.dialog.as_mut() {
                        d.notice = Some(format!("连接测试成功 · {version}"));
                    }
                },
                win,
                cx,
            );
        }
        Ok(())
    }

    pub(super) fn connection_actions(&self, d: &Dialog, cx: &Context<Self>) -> Div {
        let row = h_flex().gap_2();
        match d.form {
            Form::Choose => row.child(
                Button::new("profiles")
                    .small()
                    .outline()
                    .label("已保存的连接")
                    .on_click(cx.listener(|this, _, win, cx| this.profiles(win, cx))),
            ),
            Form::Profiles(_) => {
                let current = self.active().and_then(|ws| match &ws.db {
                    Database::Local(db) if ws._scratch.is_none() => {
                        Some((db.path.clone(), db.read_only))
                    }
                    _ => None,
                });
                row.child(
                    Button::new("add-file")
                        .small()
                        .outline()
                        .label("选择 SQLite 文件")
                        .on_click(cx.listener(|this, _, win, cx| {
                            this.pick_file(
                                rfd::AsyncFileDialog::new()
                                    .add_filter("SQLite", &["sqlite", "db", "sqlite3", "db3"])
                                    .add_filter("All", &["*"]),
                                false,
                                |this, path, win, cx| this.local_profile(path, true, None, win, cx),
                                win,
                                cx,
                            );
                        })),
                )
                .when_some(current, |r, (path, ro)| {
                    r.child(
                        Button::new("add-active")
                            .small()
                            .outline()
                            .label("添加当前 SQLite")
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.local_profile(path.clone(), ro, None, win, cx)
                            })),
                    )
                })
            }
            _ => row
                .child(
                    Button::new("save-profile")
                        .small()
                        .outline()
                        .label("保存配置")
                        .on_click(cx.listener(|this, _, win, cx| {
                            if let Err(e) = this.save_profile(win, cx) {
                                this.error(e);
                                cx.notify();
                            }
                        })),
                )
                .when(matches!(d.form, Form::Connect(..)), |mut row| {
                    for (id, title, forget) in [
                        ("test-conn", "测试连接", false),
                        ("forget-password", "移除系统密码", true),
                    ] {
                        row = row.child(Button::new(id).small().outline().label(title).on_click(
                            cx.listener(move |this, _, win, cx| {
                                if let Err(e) = this.credential_action(forget, win, cx) {
                                    this.error(e);
                                    cx.notify();
                                }
                            }),
                        ));
                    }
                    row
                }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values() -> Vec<String> {
        [
            "name",
            "group",
            "收藏",
            "db.example",
            "5432",
            "demo",
            "user",
            "fake-db-secret",
            "验证证书",
            "登录后保存",
            "30",
            "SSH 私钥",
            "jump.example",
            "22",
            "remote",
            "指定文件",
            "hosts-path",
            "private-key-path",
            "fake-key-secret",
        ]
        .map(String::from)
        .to_vec()
    }

    #[::core::prelude::v1::test]
    fn saved_jump_host_retains_only_non_secret_fields() {
        let fields = values();
        let endpoint = profile_endpoint(Dialect::PostgreSql, &fields).unwrap();
        let json = serde_json::to_string(&endpoint).unwrap();
        for ix in [PASSWORD, HOSTS, KEY, SSH_SECRET] {
            assert!(!json.contains(&fields[ix]));
        }
        let Endpoint::Remote {
            config,
            ssh: Some(jump),
            ..
        } = serde_json::from_str(&json).unwrap()
        else {
            unreachable!()
        };
        assert!(jump.private_key && jump.custom_hosts && config.tls);
        assert_eq!(config.connect_timeout_ms, 30_000);
    }

    #[::core::prelude::v1::test]
    fn key_and_custom_host_file_must_be_selected_each_time() {
        let dialect = Dialect::PostgreSql;
        let mut v = values();
        assert!(build_request(dialect, &mut v, None, None).is_err());
        assert!(build_request(dialect, &mut v, Some("hosts".into()), None).is_err());
        let mut v = values();
        let req = build_request(dialect, &mut v, Some("hosts".into()), Some("key".into())).unwrap();
        assert!(req.remember && !req.use_saved);
        assert!(v[PASSWORD].is_empty() && v[SSH_SECRET].is_empty());
        let ssh = req.ssh.unwrap();
        assert_eq!(ssh.known_hosts, PathBuf::from("hosts"));
        assert!(matches!(
            ssh.authentication,
            SshAuthentication::PrivateKey {
                passphrase: Some(_),
                ..
            }
        ));
    }

    #[::core::prelude::v1::test]
    fn direct_login_ignores_hidden_ssh_fields_and_rejects_invalid_timeouts() {
        let mut v = values();
        v[SSH] = "直连".into();
        v[13] = "bad_port".into();
        for timeout in ["0", "61", "-1", "18446744073709551615"] {
            v[10] = timeout.into();
            assert!(configuration(&v).is_err());
        }
        v[10] = "1".into();
        let req = build_request(Dialect::MySql, &mut v, None, None).unwrap();
        assert!(req.ssh.is_none());
    }
}
