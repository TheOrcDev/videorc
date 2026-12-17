//! The app's version is the release's: `apps/desktop/package.json`'s
//! `version`, the one a release bumps and the GPUI packagers stamp into the
//! bundle (`package-gpui-macos.mjs`, `package-gpui-linux.mjs`). It is compiled
//! in as `VIDEORC_APP_VERSION` ([`crate::APP_VERSION`]), never the crate's own
//! `0.1.0`: the backend sends it to videorc.com as `Videorc-Desktop/<version>`,
//! and the site refuses managed shows and hand-off below 0.26.0.
//!
//! On Windows the same version goes into `Videorc.exe`'s VERSIONINFO, beside
//! the app icon (W199): Settings -> Apps shows the icon the installer's
//! `DisplayIcon` names (`Videorc.exe,0`), Explorer and the taskbar show it
//! too, and Task Manager reads the file description.

use std::path::Path;

/// What Settings -> Apps calls the product: `PRODUCT_NAME` in
/// `scripts/lib/gpui-windows-bundle.mjs` (its test keeps the two equal).
const WINDOWS_PRODUCT_NAME: &str = "Videorc Alpha";
const WINDOWS_COMPANY_NAME: &str = "TheOrcDev";

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    // Rebuild when the Windows signing publisher changes (`option_env!` in update_feed.rs).
    println!("cargo:rerun-if-env-changed=VIDEORC_WINDOWS_PUBLISHER_NAME");
    let package = Path::new(&manifest).join("../desktop/package.json");
    println!("cargo:rerun-if-changed={}", package.display());
    let text = std::fs::read_to_string(&package).unwrap_or_else(|error| {
        panic!("the release version source {}: {error}", package.display())
    });
    let json: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{} is not JSON: {error}", package.display()));
    let version = json["version"]
        .as_str()
        .filter(|version| is_release_version(version))
        .unwrap_or_else(|| panic!("{} has no x.y.z version", package.display()));
    println!("cargo:rustc-env=VIDEORC_APP_VERSION={version}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources(Path::new(&manifest), version);
    }
}

/// `x.y.z`, each a number (a prerelease suffix is allowed after `z`).
fn is_release_version(version: &str) -> bool {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

/// The app icon (the one the installer and the Start menu shortcut use) as
/// icon 1, the first in the file, and a VERSIONINFO, compiled by the
/// toolchain's resource compiler (`rc.exe`, or `llvm-rc` under cargo-xwin)
/// with no network. The manifest stays GPUI's.
fn embed_windows_resources(manifest_dir: &Path, version: &str) {
    let icon = manifest_dir.join("../desktop/build-resources/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let icon = icon
        .canonicalize()
        .unwrap_or_else(|error| panic!("the app icon {}: {error}", icon.display()));
    let out_dir = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let rc_file = Path::new(&out_dir).join("videorc-app.rc");
    std::fs::write(&rc_file, windows_resource_script(&icon, version))
        .unwrap_or_else(|error| panic!("{}: {error}", rc_file.display()));
    embed_resource::compile(&rc_file, embed_resource::NONE)
        .manifest_required()
        .unwrap_or_else(|error| panic!("the Windows resources (icon, VERSIONINFO): {error}"));
}

/// The resource script: plain ASCII (resource compilers read it in the ANSI
/// code page), forward slashes in the icon path.
fn windows_resource_script(icon: &Path, version: &str) -> String {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    let numbers: Vec<&str> = core.split('.').collect();
    let binary = format!("{},{},{},0", numbers[0], numbers[1], numbers[2]);
    let icon = icon.display().to_string().replace('\\', "/");
    let icon = icon.strip_prefix("//?/").unwrap_or(&icon).to_owned();
    format!(
        r#"1 ICON "{icon}"

1 VERSIONINFO
FILEVERSION {binary}
PRODUCTVERSION {binary}
FILEFLAGSMASK 0x3F
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "{WINDOWS_COMPANY_NAME}"
            VALUE "FileDescription", "Videorc"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "Videorc"
            VALUE "LegalCopyright", "Copyright (C) {WINDOWS_COMPANY_NAME}"
            VALUE "OriginalFilename", "Videorc.exe"
            VALUE "ProductName", "{WINDOWS_PRODUCT_NAME}"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    )
}
