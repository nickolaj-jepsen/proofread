use std::fs::File;

use proofread_remote_protocol::{Hello, build_id};

fn main() {
    let hello = match own_build() {
        Ok(build) => Hello::new(build),
        Err(error) => {
            eprintln!("proofread-remote: its own executable could not be read: {error}");
            std::process::exit(1);
        }
    };
    let stdin = std::io::stdin();
    if let Err(error) = proofread_remote::serve_as(&hello, stdin.lock(), std::io::stdout()) {
        eprintln!("proofread-remote: {error}");
        std::process::exit(1);
    }
}

/// `/proc/self/exe` is read first: it still names the running file when a
/// newer one has been renamed over it.
fn own_build() -> std::io::Result<String> {
    let executable = match File::open("/proc/self/exe") {
        Ok(file) => file,
        Err(_) => File::open(std::env::current_exe()?)?,
    };
    build_id(executable)
}
