//! Captures on this machine for a `RemoteBackend` on another one.

use std::io::{self, BufReader};
use std::process::ExitCode;

const USAGE: &str = "\
usage:
  jacana-agent <backend>         capture for whoever is on stdin and stdout
  jacana-agent listen <backend>  capture for whoever joins, in this desktop session
  jacana-agent join              connect stdin and stdout to the one that listens
  jacana-agent list              list the backends of this machine";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let outcome = match args[..] {
        ["list"] => {
            list();
            Ok(())
        }
        ["join"] => jacana::agent::join(),
        ["listen", id] => backend(id).and_then(|backend| jacana::agent::listen(backend.as_ref())),
        [id] if !id.starts_with('-') => backend(id).and_then(|backend| {
            jacana::agent::serve(
                backend.as_ref(),
                BufReader::new(io::stdin()),
                io::stdout().lock(),
            )
        }),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(error) = outcome {
        eprintln!("jacana-agent: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn backend(id: &str) -> io::Result<Box<dyn jacana::CaptureBackend>> {
    jacana::backend_named(id).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("this machine has no backend `{id}`; see `jacana-agent list`"),
        )
    })
}

fn list() {
    for report in jacana::probe_environment() {
        if report.available {
            println!("{}", report.id);
        } else {
            let missing = report.missing_dependencies.join(", ");
            println!("{} (missing: {missing})", report.id);
        }
    }
}
