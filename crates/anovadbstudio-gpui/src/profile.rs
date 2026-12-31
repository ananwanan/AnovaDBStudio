//! An explicit profile keeps preview acceptance separate from daily work.
use std::{path::PathBuf, sync::OnceLock};

static PROFILE: OnceLock<PathBuf> = OnceLock::new();

/// Configure once, before starting GPUI. Never fall back after invalid input.
pub fn set_directory(path: PathBuf) -> std::io::Result<()> {
    if !path.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "--profile-dir requires an absolute directory",
        ));
    }
    std::fs::create_dir_all(&path)?;
    let path = path.canonicalize()?;
    if !path.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            "Profile path is not a directory",
        ));
    }
    PROFILE
        .set(path)
        .map_err(|_| std::io::Error::other("Profile is already configured"))
}

pub(crate) fn config_directory() -> Option<PathBuf> {
    PROFILE.get().cloned().or_else(|| {
        directories::BaseDirs::new().map(|base| base.config_dir().join("cc.ananwanan.anandb"))
    })
}

pub(crate) fn log_directory() -> Option<PathBuf> {
    PROFILE.get().map(|path| path.join("logs")).or_else(|| {
        directories::BaseDirs::new().map(|base| {
            base.data_local_dir()
                .join("cc.ananwanan.anandb/native/logs")
        })
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn invalid_profile_does_not_initialize_override() {
        assert!(super::set_directory("relative-profile".into()).is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(super::set_directory(file.path().to_owned()).is_err());
        assert!(super::PROFILE.get().is_none());
    }
}
