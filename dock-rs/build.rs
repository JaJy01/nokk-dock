//! Impronta della build: la versione mostrata nelle impostazioni e il confronto
//! con il ramo remoto hanno bisogno di sapere da che commit è nato il binario.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../.git/HEAD");
    println!("cargo:rerun-if-changed=../.git/refs/heads");
    let commit = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "sconosciuto".to_owned());
    println!("cargo:rustc-env=NOKK_COMMIT={commit}");
}
