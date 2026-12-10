//! `proofread-github-standin`: serve the stand-in GitHub's built-in scenario
//! on a local port, for a development session. See `--help`.

use std::io::Write as _;
use std::process::ExitCode;

use proofread_github_standin::scenario::{self, NUMBER, OWNER, REPO, TOKEN, WAITING};

const NAME: &str = "proofread-github-standin";

fn help() -> String {
    let [first, second] = WAITING;
    format!(
        "\
{NAME}: a stand-in for GitHub's REST API, for development only.

Serves one built-in scenario on 127.0.0.1 (never another interface). Prints
the base URL it listens on as the first line, then one line per request that
says which credential it carried: \"made-up token\", \"none\" or \"another
credential (not shown)\"; a credential itself is never printed. Point
Proofread at it with PROOFREAD_GITHUB_API_URL=<the printed URL>. Stop it
with Ctrl+C or a signal.

Usage: {NAME} [--port <port>]

Options:
  --port <port>  Listen on this port of 127.0.0.1 (default 0: any free port)
  -h, --help     Print this help

Scenario:
  Owner:       {OWNER}
  Repository:  {REPO}
  Pull request {NUMBER}, with one thread on its diff:
               https://github.com/{OWNER}/{REPO}/pull/{NUMBER}
  Waiting for the account's review: {first} and {second}
  Token:       {TOKEN}
               Made up: it is no GitHub credential and unlocks nothing but
               this stand-in. Without it the repository answers 404, as a
               private one does on GitHub.
"
    )
}

/// What a request's `Authorization` header was, without printing it: a real
/// token sent here by mistake must not land in a log.
fn credential(authorization: Option<&str>) -> &'static str {
    let Some(value) = authorization else {
        return "none";
    };
    let token = ["Bearer ", "token "]
        .into_iter()
        .find_map(|scheme| value.strip_prefix(scheme))
        .unwrap_or(value);
    if token == TOKEN {
        "made-up token"
    } else {
        "another credential (not shown)"
    }
}

fn main() -> ExitCode {
    let mut port = 0;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "-h" | "--help" => {
                print!("{}", help());
                return ExitCode::SUCCESS;
            }
            "--port" => match arguments.next().and_then(|value| value.parse().ok()) {
                Some(value) => port = value,
                None => {
                    eprintln!("{NAME}: --port needs a port number");
                    return ExitCode::from(2);
                }
            },
            other => {
                eprintln!("{NAME}: unknown argument {other:?}; see --help");
                return ExitCode::from(2);
            }
        }
    }
    let github = match scenario::serve(port) {
        Ok(github) => github,
        Err(error) => {
            eprintln!("{NAME}: cannot listen on 127.0.0.1:{port}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let github = github.reporting(|request, status| {
        let status = status.map_or_else(|| "no answer".to_owned(), |status| status.to_string());
        let credential = credential(request.authorization.as_deref());
        // A closed stdout must not stop the server.
        let _ = writeln!(
            std::io::stdout(),
            "{} {} -> {status}; credential: {credential}",
            request.method,
            request.target
        );
    });
    if writeln!(std::io::stdout(), "{}", github.url()).is_err() {
        return ExitCode::FAILURE;
    }
    loop {
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::{TOKEN, credential};

    #[test]
    fn a_credential_is_named_never_printed() {
        assert_eq!(credential(None), "none");
        assert_eq!(
            credential(Some(&format!("Bearer {TOKEN}"))),
            "made-up token"
        );
        assert_eq!(credential(Some(&format!("token {TOKEN}"))), "made-up token");
        assert_eq!(credential(Some(TOKEN)), "made-up token");
        assert_eq!(
            credential(Some("Bearer ghp_real")),
            "another credential (not shown)"
        );
        assert_eq!(credential(Some("")), "another credential (not shown)");
    }
}
