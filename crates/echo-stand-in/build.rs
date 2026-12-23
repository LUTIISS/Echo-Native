//! Compiles `src/main.rs` into a program of its own and tells the library where it is.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=build.rs");
    let variable = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("Cargo sets {name}"));
    let (target, host) = (variable("TARGET"), variable("HOST"));
    let suffix = if target.contains("windows") { ".exe" } else { "" };
    let program = PathBuf::from(variable("OUT_DIR")).join(format!("stand-in{suffix}"));
    println!("cargo:rustc-env=ECHO_STAND_IN={}", program.display());
    if target != host {
        // `cargo check` for another system runs nothing, and there is no linker for that system here.
        return;
    }
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut build = Command::new(rustc);
    build.args(["--edition=2024", "--crate-name=stand_in", "--crate-type=bin", "--cap-lints=allow"]);
    build.args(["-C", "opt-level=1", "-C", "debuginfo=0", "-o"]).arg(&program).arg("src/main.rs");
    let status = build.status().expect("the compiler can be started");
    assert!(status.success(), "the stand-in does not compile");
}
