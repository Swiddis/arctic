//! End-to-end check that `include/arctic.h` compiles and links against the
//! static library, and that `tests/c/smoke.c` runs successfully.
//!
//! Requires a C compiler (`$CC`, or `cc`).

#![cfg(unix)]

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

#[test]
fn c_smoke() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));

    let lib = static_lib();
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join("arctic_ffi_c_smoke");
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".to_owned());
    let mut command = Command::new(&cc);
    command
        .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread"])
        .arg("-I")
        .arg(crate_dir.join("include"))
        .arg(crate_dir.join("tests/c/smoke.c"))
        .arg(&lib)
        .arg("-o")
        .arg(&exe);
    // Native dependencies of the Rust standard library (see `rustc --print native-static-libs`).
    if cfg!(target_os = "linux") {
        command.args(["-ldl", "-lm"]);
    }

    let status = command
        .status()
        .unwrap_or_else(|error| panic!("Failed to run C compiler `{cc}`: {error}"));
    assert!(status.success(), "C compilation failed");

    let output = Command::new(&exe).output().unwrap();
    assert!(
        output.status.success(),
        "C smoke test failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// Locate the static library by asking Cargo, since build directory layout is
/// not a stable interface (and `cargo test` does not copy the staticlib into
/// `target/<profile>`).
fn static_lib() -> PathBuf {
    let mut command = Command::new(env!("CARGO"));
    command.args([
        "build",
        "--package",
        "arctic-ffi",
        "--lib",
        "--message-format=json",
    ]);
    if !cfg!(debug_assertions) {
        command.arg("--release");
    }
    let output = command
        .stderr(std::process::Stdio::inherit())
        .output()
        .expect("Run cargo build");
    assert!(output.status.success(), "cargo build failed");

    output
        .stdout
        .split(|&byte| byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-artifact")
        .filter_map(|message| message["filenames"].as_array().cloned())
        .flatten()
        .filter_map(|filename| filename.as_str().map(PathBuf::from))
        .find(|filename| filename.file_name() == Some("libarctic_ffi.a".as_ref()))
        .expect("No staticlib artifact in cargo output")
}
