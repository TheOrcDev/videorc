//! Which macOS an update needs, and which one this is.
//!
//! The feed's `minimumSystemVersion` is electron-builder's field, and
//! `electron-updater` compares it with Node's `os.release()`: the version of
//! the system's kernel (22 on macOS 13), not of macOS. It is read the same way
//! here, so one line in the feed holds for the Electron builds still out there
//! and for this app.

use semver::Version;

/// The running macOS's kernel version. `None` off macOS, where no feed names
/// one, and when the system does not say.
pub fn running_kernel() -> Option<Version> {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: `uname` fills the struct it is given and returns 0; every
        // field is then text that ends in a zero.
        let release = unsafe {
            let mut name: libc::utsname = std::mem::zeroed();
            if libc::uname(&mut name) != 0 {
                return None;
            }
            std::ffi::CStr::from_ptr(name.release.as_ptr()).to_owned()
        };
        Version::parse(release.to_str().ok()?).ok()
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// The macOS a kernel version belongs to, as people know it: "macOS 13". Apple
/// went from macOS 15 (kernel 24) to macOS 26 (kernel 25).
pub fn macos_name(kernel: &Version) -> String {
    let macos = match kernel.major {
        25.. => kernel.major + 1,
        older => older.saturating_sub(9),
    };
    format!("macOS {macos}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_macos_of_a_kernel() {
        for (kernel, macos) in [
            ("21.6.0", "macOS 12"),
            ("22.0.0", "macOS 13"),
            ("24.6.0", "macOS 15"),
            ("25.0.0", "macOS 26"),
        ] {
            assert_eq!(macos_name(&Version::parse(kernel).unwrap()), macos);
        }
    }

    #[test]
    fn a_mac_says_which_kernel_it_runs() {
        let kernel = running_kernel();
        assert_eq!(kernel.is_some(), cfg!(target_os = "macos"), "{kernel:?}");
        assert!(kernel.is_none_or(|kernel| kernel.major >= 21));
    }
}
