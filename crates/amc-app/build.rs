//! Build script for `amc-app`.
//!
//! On Apple Silicon macOS, can optionally build and cache a self-contained `libmpv.2.dylib`
//! (from `MPVKit-GPL`) when `AMC_AUTO_BUILD_LIBMPV=1` (or `AMC_FORCE_BUILD_LIBMPV=1`) is set.
//! By default, `cargo build`/`cargo check` never performs network downloads or writes outside
//! `OUT_DIR` — if `libmpv.2.dylib` is not installed yet, a concise warning points to the setup script.
//!
//! Controls:
//! - `AMC_AUTO_BUILD_LIBMPV=1`: opt-in automatic macOS `libmpv` bootstrap during build
//! - `AMC_FORCE_BUILD_LIBMPV=1`: force rebuilding `libmpv.2.dylib` from MPVKit even if installed
//! - `AMC_SKIP_LIBMPV_BUILD=1`: explicitly suppress automatic macOS `libmpv` bootstrap
//! - `AMC_LIBMPV_PATH=/path/to/libmpv.2.dylib`: use a custom `libmpv` path

fn ensure_macos_libmpv() {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    println!("cargo:rerun-if-env-changed=AMC_LIBMPV_PATH");
    println!("cargo:rerun-if-env-changed=AMC_AUTO_BUILD_LIBMPV");
    println!("cargo:rerun-if-env-changed=AMC_SKIP_LIBMPV_BUILD");
    println!("cargo:rerun-if-env-changed=AMC_FORCE_BUILD_LIBMPV");
    println!("cargo:rerun-if-env-changed=CARGO_NET_OFFLINE");

    let manifest_dir = match std::env::var_os("CARGO_MANIFEST_DIR") {
        Some(d) => PathBuf::from(d),
        None => return,
    };
    let Some(repo_root) = manifest_dir.parent().and_then(Path::parent) else {
        return;
    };
    let script_path = repo_root.join("packaging/macos/build-libmpv-from-mpvkit.sh");
    let repo_dylib = repo_root.join("packaging/macos/dist/lib/libmpv.2.dylib");

    println!("cargo:rerun-if-changed={}", script_path.display());
    if repo_dylib.exists() {
        println!("cargo:rerun-if-changed={}", repo_dylib.display());
    }

    let skip = std::env::var("AMC_SKIP_LIBMPV_BUILD")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(false);
    if skip {
        return;
    }

    let force = std::env::var("AMC_FORCE_BUILD_LIBMPV")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(false);
    let auto_build = force
        || std::env::var("AMC_AUTO_BUILD_LIBMPV")
            .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
            .unwrap_or(false);

    let home = std::env::var_os("HOME").map(PathBuf::from);
    let user_dylib = home.as_ref().map(|h| {
        h.join("Library/Application Support/com.aagedal.AagedalMediaConverter/lib/libmpv.2.dylib")
    });

    if !force {
        if let Ok(explicit) = std::env::var("AMC_LIBMPV_PATH") {
            let p = PathBuf::from(explicit.trim());
            if p.is_file() {
                return;
            }
        }
        if repo_dylib.is_file() {
            return;
        }
        if user_dylib.as_ref().is_some_and(|p| p.is_file()) {
            return;
        }
        if Path::new("/opt/homebrew/lib/libmpv.2.dylib").is_file()
            || Path::new("/usr/local/lib/libmpv.2.dylib").is_file()
        {
            return;
        }
    }

    if !auto_build {
        println!(
            "cargo:warning=libmpv.2.dylib not found; run `packaging/macos/build-libmpv-from-mpvkit.sh --install-user` (or set AMC_AUTO_BUILD_LIBMPV=1 / `brew install mpv`) for embedded preview playback."
        );
        return;
    }

    // Respect Cargo's offline mode (e.g. `cargo check --offline` or sandboxed CI).
    if std::env::var("CARGO_NET_OFFLINE")
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(false)
    {
        println!(
            "cargo:warning=libmpv.2.dylib not found (offline build); run packaging/macos/build-libmpv-from-mpvkit.sh --install-user for embedded preview playback."
        );
        return;
    }

    // MPVKit-GPL release artifacts target Apple Silicon (arm64).
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_arch != "aarch64" {
        println!(
            "cargo:warning=libmpv.2.dylib not found for macOS {}; install via `brew install mpv` or set AMC_LIBMPV_PATH for embedded preview playback.",
            target_arch
        );
        return;
    }

    if !script_path.is_file() {
        return;
    }

    println!("cargo:warning=libmpv.2.dylib not found — building self-contained libmpv from MPVKit-GPL (one-time setup)...");

    let mut cmd = Command::new("bash");
    cmd.arg(&script_path).arg("--install-user");
    if let Some(h) = &home {
        let shared_cache = h.join("Library/Caches/com.aagedal.AagedalMediaConverter/mpvkit-cache");
        let user_lib_dir =
            h.join("Library/Application Support/com.aagedal.AagedalMediaConverter/lib");
        cmd.env("AMC_MPVKIT_CACHE_DIR", shared_cache);
        cmd.env("AMC_LIBMPV_OUT_DIR", user_lib_dir);
    }

    match cmd.output() {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let first_line = stderr.lines().last().unwrap_or("unknown error").trim();
            println!(
                "cargo:warning=Automatic libmpv.2.dylib build did not succeed ({first_line}). Run `packaging/macos/build-libmpv-from-mpvkit.sh --install-user` (or `brew install mpv`) for video preview playback."
            );
        }
        Err(err) => {
            println!(
                "cargo:warning=Failed to launch packaging/macos/build-libmpv-from-mpvkit.sh ({err}). Run it manually (or `brew install mpv`) for video preview playback."
            );
        }
    }
}

fn main() {
    ensure_macos_libmpv();
}
