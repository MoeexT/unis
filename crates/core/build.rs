fn main() {
    println!("cargo:rerun-if-env-changed=UNIS_VERSION");
    println!("cargo:rerun-if-env-changed=UNIS_BUILD_CHANNEL");
    println!("cargo:rerun-if-env-changed=UNIS_BUILD_COMMIT");
    println!("cargo:rerun-if-env-changed=UNIS_RELEASES_REPO");

    let version = env_or("UNIS_VERSION", || env!("CARGO_PKG_VERSION").to_string());
    let channel = env_or("UNIS_BUILD_CHANNEL", || "dev".to_string());
    let commit = env_or("UNIS_BUILD_COMMIT", git_short_commit);
    let repo = env_or("UNIS_RELEASES_REPO", || "MoeexT/unis".to_string());
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let arch = match target_arch.as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "" => "unknown",
        other => other,
    };

    println!("cargo:rustc-env=UNIS_VERSION={version}");
    println!("cargo:rustc-env=UNIS_BUILD_CHANNEL={channel}");
    println!("cargo:rustc-env=UNIS_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=UNIS_BUILD_ARCH={arch}");
    println!("cargo:rustc-env=UNIS_RELEASES_REPO={repo}");
}

fn env_or(name: &str, default: impl FnOnce() -> String) -> String {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(default)
}

fn git_short_commit() -> String {
    std::process::Command::new("git")
        .args(["-c", "safe.directory=*", "rev-parse", "--short=8", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_default()
}
