/// The libpipewire functions libwebrtc statically stubs (a null pointer until
/// libwebrtc starts its own capturer). `src/linux_pipewire_shim.rs` forwards
/// each to the real library; keep the two lists the same.
const PIPEWIRE_STUBBED: [&str; 17] = [
    "pw_context_connect",
    "pw_context_connect_fd",
    "pw_context_destroy",
    "pw_context_new",
    "pw_core_disconnect",
    "pw_init",
    "pw_proxy_add_listener",
    "pw_proxy_destroy",
    "pw_stream_add_listener",
    "pw_stream_connect",
    "pw_stream_dequeue_buffer",
    "pw_stream_destroy",
    "pw_stream_disconnect",
    "pw_stream_get_node_id",
    "pw_stream_new",
    "pw_stream_queue_buffer",
    "pw_stream_update_params",
];

/// The name Windows shows for this program and who made it. The backend is
/// the one that listens for Phone remote, so the firewall asks about
/// `videorc-backend.exe`: without a VERSIONINFO it had no name to show and
/// said "Publisher: Unknown", though the file is signed (W118).
const WINDOWS_PRODUCT_NAME: &str = "Videorc";
const WINDOWS_COMPANY_NAME: &str = "TheOrcDev";

/// Compiles the VERSIONINFO into `videorc-backend.exe`, with the release's
/// version, as `apps/videorc/build.rs` does for `Videorc.exe`. No icon.
fn embed_windows_version_info() {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("cargo sets {name}"));
    let package =
        std::path::Path::new(&env("CARGO_MANIFEST_DIR")).join("../../apps/desktop/package.json");
    println!("cargo:rerun-if-changed={}", package.display());
    println!("cargo:rerun-if-changed=build.rs");
    let version = std::fs::read_to_string(&package)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| json["version"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("{} has no version", package.display()));
    let numbers: Vec<&str> = version
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .collect();
    assert!(
        numbers.len() == 3 && numbers.iter().all(|part| part.parse::<u16>().is_ok()),
        "{} has no x.y.z version: {version}",
        package.display()
    );
    let numbers = format!("{},0", numbers.join(","));
    let script = std::path::Path::new(&env("OUT_DIR")).join("videorc-backend.rc");
    let text = format!(
        r#"1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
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
            VALUE "FileDescription", "{WINDOWS_PRODUCT_NAME}"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "videorc-backend"
            VALUE "LegalCopyright", "Copyright (C) {WINDOWS_COMPANY_NAME}"
            VALUE "OriginalFilename", "videorc-backend.exe"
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
    );
    std::fs::write(&script, text).unwrap_or_else(|error| panic!("{}: {error}", script.display()));
    embed_resource::compile_for(&script, ["videorc-backend"], embed_resource::NONE)
        .manifest_required()
        .unwrap_or_else(|error| panic!("the backend's VERSIONINFO: {error}"));
}

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        embed_windows_version_info();
    }
    // Plan 260 S1.8 (D9): `backend_room` marks the platforms where the backend
    // holds the talk show's room itself (the LiveKit dependency in Cargo.toml
    // is on the same list). Elsewhere `cloud.room.owner` answers
    // `backend: false`.
    println!("cargo::rustc-check-cfg=cfg(backend_room)");
    // Windows only with the `windows-room` feature (the LiveKit dependency is
    // optional there).
    let windows_room =
        target_os == "windows" && std::env::var_os("CARGO_FEATURE_WINDOWS_ROOM").is_some();
    if matches!(target_os.as_str(), "macos" | "linux") || windows_room {
        println!("cargo::rustc-cfg=backend_room");
    }
    let static_crt = std::env::var("CARGO_CFG_TARGET_FEATURE")
        .unwrap_or_default()
        .split(',')
        .any(|feature| feature == "crt-static");
    if windows_room && !static_crt {
        println!(
            "cargo::warning=the windows-room feature needs the static CRT (-C target-feature=+crt-static), which .cargo/config.toml sets for x86_64-pc-windows-msvc; a RUSTFLAGS or CARGO_ENCODED_RUSTFLAGS in the environment replaces it, and the link fails with LNK2038"
        );
    }
    // Plan 260 S1.8 (S0.8's finding): libwebrtc's Objective-C categories (for
    // example +[NSString stringForStdString:]) load only with -ObjC; without
    // it the first PeerConnectionFactory throws an NSException on macOS.
    if target_os == "macos" {
        println!("cargo:rustc-link-arg=-ObjC");
        println!("cargo:rustc-link-lib=framework=IOKit");
    }
    // Linux: libwebrtc's PipeWire stubs would take the backend's own PipeWire
    // calls (the Sounds monitor, the portal stream) and jump through null
    // pointers. Send every reference to a forwarder that calls the real
    // libpipewire (`linux_pipewire_shim.rs`).
    if target_os == "linux" {
        for name in PIPEWIRE_STUBBED {
            println!("cargo:rustc-link-arg=-Wl,--wrap={name}");
        }
    }
}
