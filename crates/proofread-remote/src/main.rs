//! `proofread-remote`: Proofread's helper, started over ssh on the host that
//! holds the repository. It answers on stdout what it reads on stdin, and
//! exits when stdin closes.

fn main() {
    let stdin = std::io::stdin();
    if let Err(error) = proofread_remote::serve(stdin.lock(), std::io::stdout()) {
        eprintln!("proofread-remote: {error}");
        std::process::exit(1);
    }
}
