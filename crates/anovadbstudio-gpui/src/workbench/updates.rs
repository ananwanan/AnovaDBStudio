//! Only a verified package can reach the separate install confirmation.
use super::*;

#[cfg(feature = "signed-updater")]
mod signed;

impl Workbench {
    pub(super) fn check_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "signed-updater")]
        if let Some(config) = signed::Config::compiled() {
            self.task(
                "检查签名更新",
                move || config.check(),
                Self::offer_update,
                window,
                cx,
            );
            return;
        }
        self.info(
            "GPUI 签名更新",
            format!(
                "当前版本 {}。此构建未启用签名更新或未配置可信更新源。请通过原安装渠道升级。",
                env!("CARGO_PKG_VERSION")
            ),
            window,
            cx,
        );
    }

    #[cfg(feature = "signed-updater")]
    fn offer_update(
        &mut self,
        release: Option<signed::Release>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(release) = release else {
            self.info("检查更新", "当前版本已是最新稳定版。", win, cx);
            return;
        };
        self.confirm(
            "发现 GPUI 更新",
            format!(
                "当前版本 {} · 公告版本 {}\n下载约 {:.1} MiB，可按 Esc 取消。下载后将验证签名、平台和版本，安装前还需确认。",
                env!("CARGO_PKG_VERSION"), release.version(), release.size_mib()
            ),
            "下载并验签",
            move |this, win, cx| {
                let cancel = Arc::new(AtomicBool::new(false));
                this.cancel = Some(cancel.clone());
                this.task(
                    "下载并验证 GPUI 更新",
                    move || release.download(&cancel),
                    Self::confirm_install, win, cx,
                );
            },
            win, cx,
        );
    }

    #[cfg(feature = "signed-updater")]
    fn confirm_install(
        &mut self,
        verified: signed::Verified,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm(
            "签名验证通过",
            format!("将安装 GPUI {}，保留旧程序备份，不更改数据库或配置。当前窗口不会退出，保存工作并手动重启后生效。", verified.version()),
            "安装更新",
            move |this, win, cx| {
                this.task(
                    "安装 GPUI 更新",
                    move || verified.install(),
                    |this, backup, win, cx| this.info(
                        "已安装更新",
                        format!("请保存工作，退出后重新启动。原程序保存在程序目录下的 {backup} 文件夹。"),
                        win, cx,
                    ),
                    win, cx,
                );
            },
            win, cx,
        );
    }
}
