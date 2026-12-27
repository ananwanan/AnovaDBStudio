//! Portable GPUI executables have a separate, platform-specific release channel.
//! Never accept an installer URL, file name, key or executable path from a manifest.
use super::Outcome;
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use reqwest::{Client, StatusCode, Url, redirect::Policy};
use semver::Version;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{env, fs, io::Write, path::Path, time::Duration};

const MAX_PACKAGE: usize = 128 * 1024 * 1024;
const MAX_MANIFEST: usize = 16 * 1024;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const INVALID: &str = "更新清单无效，或签名缺失、版本或平台不匹配。";
const NETWORK: &str = "无法获取更新，请检查网络或稍后重试。";
const INSTALL: &str = "安装失败。请检查程序目录写权限、可用空间和已有的版本备份。";

pub(super) struct Config {
    endpoint: Url,
    key: PublicKey,
    platform: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    size: usize,
    signature: String,
}

pub(super) struct Release {
    key: PublicKey,
    url: Url,
    signature: Signature,
    version: String,
    size: usize,
}

pub(super) struct Verified {
    version: String,
    bytes: Vec<u8>,
}

fn https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

fn allowed_redirect(source: &Url, dest: &Url) -> bool {
    https(dest)
        && (source.host() == dest.host()
            || (source.host_str() == Some("github.com")
                && matches!(
                    dest.host_str(),
                    Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )))
}

fn fetch(url: Url, limit: usize, seconds: u64, cancel: &AtomicBool) -> Outcome<Vec<u8>> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| NETWORK)?
        .block_on(async move {
            let mut request = std::pin::pin!(request(url, limit, seconds));
            while !cancel.load(Ordering::Acquire) {
                if let Ok(result) =
                    tokio::time::timeout(Duration::from_millis(150), &mut request).await
                {
                    return result;
                }
            }
            Err("已取消更新下载。".into())
        })
}

async fn request(url: Url, limit: usize, seconds: u64) -> Outcome<Vec<u8>> {
    let source = url.clone();
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(seconds))
        .redirect(Policy::custom(move |attempt| {
            if attempt.previous().len() < 5 && allowed_redirect(&source, attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("Unexpected redirect")
            }
        }))
        .build()
        .map_err(|_| NETWORK)?;
    let mut response = client.get(url).send().await.map_err(|_| NETWORK)?;
    if response.status() != StatusCode::OK {
        return Err(NETWORK.into());
    }
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(INVALID.into());
    }
    let mut bytes = Vec::with_capacity(response.content_length().unwrap_or(0) as usize);
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if chunk.len() > limit - bytes.len() {
            return Err(INVALID.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

impl Config {
    pub(super) fn compiled() -> Option<Self> {
        let os = env::consts::OS;
        let arch = env::consts::ARCH;
        if !matches!(os, "windows" | "linux" | "macos") || !matches!(arch, "x86_64" | "aarch64") {
            return None;
        }
        Self::new(
            option_env!("ANANDB_UPDATE_URL")?,
            option_env!("ANANDB_UPDATE_PUBLIC_KEY")?,
            format!("{os}-{arch}"),
        )
    }

    fn new(base: &str, key: &str, platform: String) -> Option<Self> {
        let base = Url::parse(base).ok()?;
        if !https(&base) || base.query().is_some() {
            return None;
        }
        let endpoint = base.join(&format!("gpui-{platform}.json")).ok()?;
        let decoded = STANDARD.decode(key.trim()).ok()?;
        let key = PublicKey::decode(std::str::from_utf8(&decoded).ok()?).ok()?;
        Some(Self {
            endpoint,
            key,
            platform,
        })
    }

    pub(super) fn check(self) -> Outcome<Option<Release>> {
        let bytes = fetch(
            self.endpoint.clone(),
            MAX_MANIFEST,
            20,
            &AtomicBool::new(false),
        )?;
        self.parse(&bytes)
    }

    fn parse(self, bytes: &[u8]) -> Outcome<Option<Release>> {
        let release = self.package(bytes)?;
        if Version::parse(&release.version).map_err(|_| INVALID)?
            <= Version::parse(VERSION).map_err(|_| INVALID)?
        {
            return Ok(None);
        }
        Ok(Some(release))
    }

    fn package(self, bytes: &[u8]) -> Outcome<Release> {
        if bytes.len() > MAX_MANIFEST {
            return Err(INVALID.into());
        }
        let Manifest {
            version,
            signature,
            size,
        } = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let available = Version::parse(&version).map_err(|_| INVALID)?;
        if !available.pre.is_empty()
            || !available.build.is_empty()
            || !(1..=MAX_PACKAGE).contains(&size)
        {
            return Err(INVALID.into());
        }
        let suffix = if self.platform.starts_with("windows-") {
            ".exe"
        } else {
            ""
        };
        let filename = format!("anovadbstudio-gpui-{version}-{}{suffix}", self.platform);
        let raw = STANDARD.decode(signature).map_err(|_| INVALID)?;
        let text = std::str::from_utf8(&raw).map_err(|_| INVALID)?;
        if text.lines().count() != 4 {
            return Err(INVALID.into());
        }
        let signature = Signature::decode(text).map_err(|_| INVALID)?;
        // These exact fields are authenticated by minisign's global signature
        // in verify(). The announcement alone never authorizes installation.
        let mut fields = signature.trusted_comment().split('\t');
        if !fields.next().is_some_and(|s| s.starts_with("timestamp:"))
            || fields.next() != Some(format!("file:{filename}").as_str())
            || fields.next() != Some(format!("version:{version}").as_str())
            || fields.next().is_some()
        {
            return Err(INVALID.into());
        }
        let url = self.endpoint.join(&filename).map_err(|_| INVALID)?;
        Ok(Release {
            key: self.key,
            url,
            signature,
            version,
            size,
        })
    }
}

impl Release {
    pub(super) fn version(&self) -> &str {
        &self.version
    }
    pub(super) fn size_mib(&self) -> f64 {
        self.size as f64 / 1_048_576.
    }

    pub(super) fn download(self, cancel: &AtomicBool) -> Outcome<Verified> {
        let bytes = fetch(self.url.clone(), self.size, 600, cancel)?;
        let verified = self.verify(bytes)?;
        if cancel.load(Ordering::Acquire) {
            return Err("已取消更新下载。".into());
        }
        Ok(verified)
    }

    fn verify(self, bytes: Vec<u8>) -> Outcome<Verified> {
        if bytes.len() != self.size {
            return Err("下载不完整，未安装更新。".into());
        }
        self.key
            .verify(&bytes, &self.signature, false)
            .map_err(|_| "更新签名验证失败，未安装更新。")?;
        Ok(Verified {
            version: self.version,
            bytes,
        })
    }
}

impl Verified {
    pub(super) fn version(&self) -> &str {
        &self.version
    }

    pub(super) fn install(self) -> Outcome<String> {
        let exe = env::current_exe().map_err(|_| INSTALL)?;
        self.replace(&exe)
    }

    fn replace(self, exe: &Path) -> Outcome<String> {
        let name = format!("anovadbstudio-gpui{}", env::consts::EXE_SUFFIX);
        if exe.file_name() != Some(name.as_ref())
            || !exe.is_file()
            || exe.is_symlink()
            || exe
                .ancestors()
                .any(|p| p.extension().is_some_and(|ext| ext == "app"))
        {
            return Err(format!(
                "仅支持独立的 {name} 可执行文件，请通过原安装渠道升级。"
            ));
        }
        let directory = exe.parent().ok_or(INSTALL)?;
        let mut staged = tempfile::NamedTempFile::new_in(directory).map_err(|_| INSTALL)?;
        staged.write_all(&self.bytes).map_err(|_| INSTALL)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            staged
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))
                .map_err(|_| INSTALL)?;
        }
        staged.as_file().sync_all().map_err(|_| INSTALL)?;

        // Exclusive creation protects previous backups and prevents a second
        // install from this running version before the user restarts it.
        let folder = format!("anovadbstudio-gpui-backup-{VERSION}");
        let backup_dir = directory.join(&folder);
        fs::create_dir(&backup_dir).map_err(|_| INSTALL)?;
        let backup = backup_dir.join(name);
        let staged = staged.into_temp_path();
        #[cfg(windows)]
        {
            // A running Windows image can be renamed but not overwritten.
            if fs::rename(exe, &backup).is_err() {
                let _ = fs::remove_dir(&backup_dir);
                return Err(INSTALL.into());
            }
            if staged.persist_noclobber(exe).is_err() {
                if !matches!(exe.try_exists(), Ok(false)) || fs::rename(&backup, exe).is_err() {
                    return Err(format!(
                        "无法自动恢复。请退出后从 {folder} 文件夹恢复旧程序。"
                    ));
                }
                let _ = fs::remove_dir(&backup_dir);
                return Err(INSTALL.into());
            }
        }
        #[cfg(unix)]
        {
            if fs::hard_link(exe, &backup).is_err() {
                let _ = fs::remove_dir(&backup_dir);
                return Err(INSTALL.into());
            }
            if staged.persist(exe).is_err() {
                let _ = fs::remove_file(&backup);
                let _ = fs::remove_dir(&backup_dir);
                return Err(INSTALL.into());
            }
        }
        Ok(folder)
    }
}

#[cfg(test)]
mod tests;
