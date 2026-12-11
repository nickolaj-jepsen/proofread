//! What the integration tests of this crate share.

use std::path::PathBuf;

/// A private copy of the helper binary this checkout builds, built now so it
/// is current.
///
/// Every test process runs `cargo build`, and a build another process runs at
/// the same time can relink or uplift `target/debug/proofread-remote` while it
/// is read. An exclusive lock is held across the build and the copy, and the
/// copy, which nothing else touches, is what the tests read and upload.
pub fn built_helper() -> PathBuf {
    let scratch = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("helpers");
    std::fs::create_dir_all(&scratch).expect("a folder for the helper copies");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(scratch.join("build.lock"))
        .expect("the build lock");
    lock.lock().expect("the exclusive build lock");

    forget_copies_of_ended_processes(&scratch);
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = std::process::Command::new(cargo)
        .args([
            "build",
            "--locked",
            "-p",
            "proofread-remote",
            "--bin",
            "proofread-remote",
        ])
        .arg("--message-format=json")
        .stderr(std::process::Stdio::inherit())
        .output()
        .expect("cargo runs");
    assert!(output.status.success(), "the helper builds");
    // Cargo names each built executable in its messages.
    let built = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|message| {
            let executable = message.get("executable")?.as_str()?;
            executable
                .ends_with("/proofread-remote")
                .then(|| PathBuf::from(executable))
        })
        .expect("cargo names the helper it built");

    let mine = scratch.join(std::process::id().to_string());
    std::fs::create_dir_all(&mine).expect("a folder for this process's copy");
    let copy = mine.join("proofread-remote");
    std::fs::copy(&built, &copy).expect("a private copy of the helper");
    lock.unlock().expect("release the build lock");
    copy
}

/// Remove the copies a process that has ended left behind.
fn forget_copies_of_ended_processes(scratch: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(scratch) else {
        return;
    };
    for entry in entries.flatten() {
        let alive = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
            .is_none_or(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists());
        if !alive && entry.path().is_dir() {
            std::fs::remove_dir_all(entry.path()).ok();
        }
    }
}
