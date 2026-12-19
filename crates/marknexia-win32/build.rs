//! Embeds two resources into the shell executable:
//!
//! - an application manifest that selects Common Controls v6 (comctl32 6.0):
//!   the sidebar's TreeView, tab and list controls, visual styles, and their
//!   UI Automation providers come from that version;
//! - the brand icon as icon resource 1 (`assets/marknexia.ico`), which
//!   Explorer, shortcuts and the taskbar show, and which the window loads
//!   at runtime (`window::app_icon`).
//!
//! Only the binary gets them (`rustc-link-arg-bins`); library tests never
//! create controls. The icon is compiled with the Windows SDK resource
//! compiler (`rc.exe`), found through `RC`, `PATH` and the installed
//! Windows Kits, so the build needs no extra crate.

use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/marknexia.ico");
    println!("cargo:rerun-if-env-changed=RC");
    let windows = env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc");
    if windows && msvc {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        embed_icon();
    } else if windows {
        // Without the manifest the shell runs on comctl32 5.8: no visual
        // styles, and the sidebar controls lose their v6 behaviour.
        println!(
            "cargo:warning=marknexia-win32: no Common Controls 6.0 manifest or icon is embedded for this non-MSVC Windows target"
        );
    }
}

/// Compiles `assets/marknexia.ico` into a `.res` file and links it. The
/// build fails when the resource compiler is missing: a shell without its
/// icon is a branding defect, not a warning.
fn embed_icon() {
    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let icon = manifest_dir.join("assets").join("marknexia.ico");
    let script = out_dir.join("marknexia.rc");
    let compiled = out_dir.join("marknexia.res");
    // rc.exe reads the path as a string literal: forward slashes avoid
    // escaping backslashes.
    let icon_literal = icon.display().to_string().replace('\\', "/");
    std::fs::write(&script, format!("1 ICON \"{icon_literal}\"\n")).expect("write marknexia.rc");
    let rc = find_rc().expect(
        "rc.exe (Windows SDK resource compiler) not found: install the Windows SDK or set RC",
    );
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg(format!("/fo{}", compiled.display()))
        .arg(&script)
        .status()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", rc.display()));
    assert!(status.success(), "{} failed: {status}", rc.display());
    println!("cargo:rustc-link-arg-bins={}", compiled.display());
}

/// `RC`, then `rc.exe` on `PATH`, then the newest Windows Kits 10 `bin`
/// folder that holds one for the build machine (x64 first, then arm64 and
/// x86: the resource compiler is architecture-neutral output).
fn find_rc() -> Option<PathBuf> {
    if let Some(rc) = env::var_os("RC") {
        let rc = PathBuf::from(rc);
        if rc.is_file() {
            return Some(rc);
        }
    }
    if let Some(path) = env::var_os("PATH")
        && let Some(found) = env::split_paths(&path)
            .map(|folder| folder.join("rc.exe"))
            .find(|candidate| candidate.is_file())
    {
        return Some(found);
    }
    let roots = [
        env::var_os("ProgramFiles(x86)"),
        env::var_os("ProgramFiles"),
    ];
    let hosts: &[&str] = if cfg!(target_arch = "aarch64") {
        &["arm64", "x64", "x86"]
    } else {
        &["x64", "x86", "arm64"]
    };
    for root in roots.into_iter().flatten() {
        let bin = Path::new(&root).join("Windows Kits").join("10").join("bin");
        let mut versions: Vec<PathBuf> = std::fs::read_dir(&bin)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        // Version folders (10.0.26100.0) sort lexically in version order
        // for equal-width components; a numeric key is exact.
        versions.sort_by_key(|path| version_key(path));
        versions.reverse();
        for version in &versions {
            for host in hosts {
                let candidate = version.join(host).join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn version_key(path: &Path) -> Vec<u32> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            name.split('.')
                .map(|part| part.parse().unwrap_or(0))
                .collect()
        })
        .unwrap_or_default()
}
