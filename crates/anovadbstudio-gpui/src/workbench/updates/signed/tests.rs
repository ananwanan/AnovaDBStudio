use super::*;
use serde_json::{Value, json};

// Produced with the repository's Tauri CLI and a throwaway key. Only the
// public key and signature are retained. The payload is inert text.
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDNENkMzRTAyNDUyOUU1N0YKUldSLzVTbEZBajVzUFlGa2FHUVhNQlVGQUVEazBNOTA2NkdlSEh5c3k1WWtzS3h4ZWlEbXhDVmMK";
const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSLzVTbEZBajVzUFFRUS85Nng3ZWJEM2FPbk81d0dDS3lpYmFxUjc4azVQUUFGR1NlVHlnVjdXZDBCejM1WHJEcmh5RlpZaDB4UUowZTFES2pITmtYYWUweWlkR3R0U1FvPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4Mzg3Njk1CWZpbGU6YW5vdmFkYnN0dWRpby1ncHVpLTEuMi4zLXdpbmRvd3MteDg2XzY0LmV4ZQl2ZXJzaW9uOjEuMi4zCmRkdUI3NnZHRWVMOC9jaXY2aWtnUWEwU1JlNmFBY1JuQWtrS0E2SkVFdHpmRm5sWnVDMGc0Si9IdndDcTA5TkhzZW0yOFUrNVlJVjl6N3hMWTUwdUR3PT0K";
const PAYLOAD: &[u8] = b"AnovaDBStudio signed test fixture";
const BASE: &str =
    "https://github.com/ananwanan/AnovaDBStudio/releases/latest/download/latest.json";

fn config() -> Config {
    Config::new(BASE, PUBLIC_KEY, "windows-x86_64".into()).unwrap()
}
fn manifest() -> Value {
    json!({"version":"1.2.3","signature":SIGNATURE,"size":PAYLOAD.len()})
}
fn parse(m: Value) -> Outcome<Option<Release>> {
    config().parse(&serde_json::to_vec(&m).unwrap())
}
fn release() -> Release {
    config()
        .package(&serde_json::to_vec(&manifest()).unwrap())
        .unwrap()
}

#[test]
fn restricts_endpoints_and_redirects() {
    let cfg = config();
    assert!(cfg.endpoint.path().ends_with("/gpui-windows-x86_64.json"));
    assert!(
        release()
            .url
            .path()
            .ends_with("/anovadbstudio-gpui-1.2.3-windows-x86_64.exe")
    );
    for bad in [
        "http://example.com",
        "https://example.com:8443",
        "https://a@github.com/",
        "https://github.com/#fragment",
        "https://github.com/?token=x",
    ] {
        assert!(Config::new(bad, PUBLIC_KEY, "windows-x86_64".into()).is_none());
    }
    assert!(Config::new(BASE, "not a public key", "windows-x86_64".into()).is_none());
    let cdn = Url::parse("https://release-assets.githubusercontent.com/asset").unwrap();
    assert!(allowed_redirect(&cfg.endpoint, &cdn));
    assert!(!allowed_redirect(
        &Url::parse("https://other.invalid/").unwrap(),
        &cdn
    ));
    assert!(!allowed_redirect(
        &cfg.endpoint,
        &Url::parse("https://github.com.example.org/").unwrap()
    ));
    assert!(!allowed_redirect(
        &cfg.endpoint,
        &Url::parse("http://github.com/").unwrap()
    ));
}

#[test]
fn rejects_extra_fields_oversize_rollback_and_missing_signatures() {
    for (field, value) in [
        ("version", json!("2.0.0")),
        ("version", json!("2.0.0-beta.1")),
        ("size", json!(0)),
        ("size", json!(MAX_PACKAGE + 1)),
        ("signature", json!("")),
        ("url", json!("https://github.com/other")),
        ("signature", json!(null)),
    ] {
        let mut m = manifest();
        m[field] = value;
        assert!(parse(m).is_err());
    }
    for version in [VERSION, "0.0.0"] {
        let mut m = manifest();
        m["version"] = json!(version);
        let adjusted = String::from_utf8(STANDARD.decode(SIGNATURE).unwrap())
            .unwrap()
            .replace("1.2.3", version);
        m["signature"] = json!(STANDARD.encode(adjusted));
        assert!(parse(m).unwrap().is_none());
    }
    assert!(config().parse(&vec![b' '; MAX_MANIFEST + 1]).is_err());
    let mut wrong = config();
    wrong.platform = "linux-x86_64".into();
    assert!(
        wrong
            .parse(&serde_json::to_vec(&manifest()).unwrap())
            .is_err()
    );
}

// Release preflight uses exactly the same parser, target and trust anchor as
// the app. This does not install or execute the file.
#[test]
#[ignore = "requires a locally signed GPUI distribution and a build-time public key"]
fn verify_signed_distribution() {
    let config = Config::compiled().expect("Missing build-time signing configuration");
    let directory = std::path::PathBuf::from(env::var_os("GPUI_DISTRIBUTION").unwrap());
    let manifest = directory.join(format!("gpui-{}.json", config.platform));
    let release = config.package(&fs::read(manifest).unwrap()).unwrap();
    assert_eq!(release.version, VERSION);
    let path = directory.join(release.url.path_segments().unwrap().next_back().unwrap());
    assert_eq!(fs::metadata(&path).unwrap().len(), release.size as u64);
    release.verify(fs::read(path).unwrap()).unwrap();
}

#[test]
fn authenticates_payload_and_trusted_comment() {
    assert!(release().verify(PAYLOAD.to_vec()).is_ok());
    assert!(release().verify(PAYLOAD[1..].to_vec()).is_err());
    let mut bytes = PAYLOAD.to_vec();
    bytes[0] ^= 1;
    assert!(release().verify(bytes).is_err());
    let mut m = manifest();
    let altered = String::from_utf8(STANDARD.decode(SIGNATURE).unwrap())
        .unwrap()
        .replace("1.2.3", "9.9.9");
    m["signature"] = json!(STANDARD.encode(altered));
    m["version"] = json!("9.9.9");
    assert!(parse(m).unwrap().unwrap().verify(PAYLOAD.to_vec()).is_err());
}

#[test]
fn cancellation_prevents_the_request() {
    let result = release().download(&AtomicBool::new(true));
    assert!(matches!(result, Err(message) if message.contains("取消")));
}

#[test]
fn replacing_a_running_portable_image_preserves_the_original() {
    // Execute a copy of this test runner from a temporary installation. Never
    // touch the developer's application or execute the inert signed fixture.
    let current = env::current_exe().unwrap();
    let name = format!("anovadbstudio-gpui{}", env::consts::EXE_SUFFIX);
    if current.file_name() == Some(name.as_ref()) {
        assert_eq!(
            env::var_os("GPUI_TEST_CHILD").as_deref(),
            Some(
                current
                    .parent()
                    .unwrap()
                    .canonicalize()
                    .unwrap()
                    .as_os_str()
            )
        );
        release()
            .verify(PAYLOAD.to_vec())
            .unwrap()
            .install()
            .unwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join(&name);
    let original_size = fs::copy(current, &copy).unwrap();
    let status = std::process::Command::new(&copy)
        .env("GPUI_TEST_CHILD", dir.path().canonicalize().unwrap())
        .arg("replacing_a_running_portable_image_preserves_the_original")
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(fs::metadata(&copy).unwrap().len(), PAYLOAD.len() as u64);
    let backup = dir
        .path()
        .join(format!("anovadbstudio-gpui-backup-{VERSION}"))
        .join(name);
    assert_eq!(fs::metadata(backup).unwrap().len(), original_size);
}

#[test]
fn keeps_recoverable_old_file_without_clobbering_backup() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir
        .path()
        .join(format!("anovadbstudio-gpui{}", env::consts::EXE_SUFFIX));
    fs::write(&exe, b"old").unwrap();
    let verified = || release().verify(PAYLOAD.to_vec()).unwrap();
    let folder = verified().replace(&exe).unwrap();
    let backup = dir.path().join(folder).join(exe.file_name().unwrap());
    assert_eq!(fs::read(&exe).unwrap(), PAYLOAD);
    assert!(verified().replace(&exe).is_err());
    assert_eq!(fs::read(&backup).unwrap(), b"old");
    assert!(verified().replace(&backup.with_file_name("other")).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
}
