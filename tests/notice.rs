use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

fn manifest(version: &str) -> String {
    let url = format!("https://github.com/cardoskydweller/tool-releases/releases/download/regesta-v{version}/regesta-{version}-aarch64-apple-darwin");
    format!(
        r#"{{"format":1,"tools":{{"regesta":{{"assets":{{"aarch64-apple-darwin":{{"sha256":"{}","url":"{url}"}}}},"commit":"0000000","kind":"binary","version":"{version}"}}}}}}"#,
        "0".repeat(64)
    )
}

/// `regesta --version` with `TOOLS_CACHE_DIR` holding a manifest that lists regesta at `cached`, or no manifest.
fn version_with(cached: Option<&str>) -> String {
    let dir = std::env::temp_dir().join(format!("regesta-notice-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir(&dir).unwrap();
    if let Some(v) = cached {
        std::fs::write(dir.join("latest.json"), manifest(v)).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_regesta")).arg("--version").env("TOOLS_CACHE_DIR", &dir).output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim_end().to_string()
}

#[test]
fn the_version_line_gets_a_notice_only_when_the_cached_manifest_lists_a_newer_regesta() {
    assert!(version_with(Some("99.0.0")).ends_with(" (99.0.0 available: tools update)"));
    assert!(!version_with(Some(env!("CARGO_PKG_VERSION"))).contains("available"));
    assert!(!version_with(None).contains("available"));
}
