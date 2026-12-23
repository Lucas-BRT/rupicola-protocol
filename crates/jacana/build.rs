//! Fetches the `ffmpeg` that the `ffmpeg-vendored` feature provides; does nothing without it.
//!
//! It uses the host's `curl`, `tar` and checksum tool, so the feature adds no build dependency.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

/// Where the builds come from: a monthly build, which `BtbN` keeps. The CI script
/// `.github/scripts/install-ffmpeg.sh` pins the same one and says how to bump it.
const RELEASE: &str =
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-10-31-12-59";
const VERSION: &str = "ffmpeg-n9.0.2-39-g7adfbe40dc";

/// `(target OS, target architecture, archive suffix, archive extension, SHA-256)`.
const BUILDS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "linux",
        "x86_64",
        "linux64-gpl-9.0",
        "tar.xz",
        "73e29a56974ae5a651133a04584c7483b21afe941e17dc91d79814a758b608d3",
    ),
    (
        "linux",
        "aarch64",
        "linuxarm64-gpl-9.0",
        "tar.xz",
        "6cad88ae5bcec356cfc5d7979a036cc4007128201928a0cf243df3db483276cc",
    ),
    (
        "windows",
        "x86_64",
        "win64-gpl-9.0",
        "zip",
        "693f3e224bc184b40524a62ca47526cfebaf2504414021b92fe75f677ad868b9",
    ),
    (
        "windows",
        "aarch64",
        "winarm64-gpl-9.0",
        "zip",
        "8b3c394762f26716ccef03ac1b7ac76430759080e1255aa9bc01d74db590bcb5",
    ),
];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if env::var_os("CARGO_FEATURE_FFMPEG_VENDORED").is_none() {
        return;
    }
    // docs.rs builds without a network, and runs nothing.
    let ffmpeg = if env::var_os("DOCS_RS").is_some() {
        Ok(PathBuf::from("ffmpeg"))
    } else {
        vendor()
    };
    match ffmpeg {
        Ok(path) => println!("cargo::rustc-env=JACANA_VENDORED_FFMPEG={}", path.display()),
        Err(why) => println!(
            "cargo::error=ffmpeg-vendored: {why}. Use the `ffmpeg` feature to run an installed ffmpeg instead"
        ),
    }
}

/// Puts the target's `ffmpeg` and its licence in `OUT_DIR`; returns the program's path.
fn vendor() -> Result<PathBuf, String> {
    let var = |name: &str| env::var(name).map_err(|e| format!("{name}: {e}"));
    let (os, arch) = (var("CARGO_CFG_TARGET_OS")?, var("CARGO_CFG_TARGET_ARCH")?);
    let &(_, _, suffix, extension, sha256) = BUILDS
        .iter()
        .find(|build| build.0 == os && build.1 == arch)
        .ok_or_else(|| format!("there is no build for {os} on {arch}"))?;
    let program = if os == "windows" {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let name = format!("{VERSION}-{suffix}");
    let out = PathBuf::from(var("OUT_DIR")?);
    let member = format!("{name}/bin/{program}");
    let ffmpeg = out.join(&member);
    let archive = out.join(format!("{name}.{extension}"));
    // The archive goes last, so a program without one was unpacked completely.
    if ffmpeg.is_file() && !archive.exists() {
        return Ok(ffmpeg);
    }

    run(Command::new("curl")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(["--retry", "3", "--output"])
        .arg(&archive)
        .arg(format!("{RELEASE}/{name}.{extension}")))?;
    let found = checksum(&archive)?;
    if found != sha256 {
        let _ = fs::remove_file(&archive);
        return Err(format!(
            "{name}.{extension} has SHA-256 {found}, expected {sha256}"
        ));
    }
    let members = [member, format!("{name}/LICENSE.txt")];
    // GNU tar reads no zip files; the tar of Windows and of macOS does.
    if extension == "zip" && cfg!(target_os = "linux") {
        run(Command::new("unzip")
            .arg("-qo")
            .arg(&archive)
            .args(&members)
            .arg("-d")
            .arg(&out))?;
    } else {
        run(Command::new(tar())
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&out)
            .args(&members))?;
    }
    fs::remove_file(&archive).map_err(|e| format!("remove {}: {e}", archive.display()))?;
    Ok(ffmpeg)
}

/// The `tar` that unpacks the archive. On Windows, the system's own: another one, which may
/// read no zip files, can come first on `PATH`.
fn tar() -> PathBuf {
    match env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => Path::new(&root).join("System32").join("tar.exe"),
        _ => PathBuf::from("tar"),
    }
}

/// The SHA-256 of `file`, in lowercase hexadecimal.
fn checksum(file: &Path) -> Result<String, String> {
    let output = if cfg!(windows) {
        run(Command::new("certutil")
            .arg("-hashfile")
            .arg(file)
            .arg("SHA256"))?
    } else if cfg!(target_os = "macos") {
        run(Command::new("shasum").args(["-a", "256"]).arg(file))?
    } else {
        run(Command::new("sha256sum").arg(file))?
    };
    output
        .split_whitespace()
        .find(|word| word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "the checksum tool printed no SHA-256".to_owned())
}

/// Runs `command`; returns what it printed.
fn run(command: &mut Command) -> Result<String, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    // A build script message is one line.
    let why = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    Err(format!("{program} failed ({}): {why}", output.status))
}
