use std::process::ExitCode;

fn main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();

    if let Err(error) = depbolt::registry::trust::operator(&args) {
        eprintln!("Trust error: {error}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
