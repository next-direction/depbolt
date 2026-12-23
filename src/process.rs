use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::process::{Command, Output};

/// Distinguishes operating-system errors from unsuccessful process exits.
#[derive(Debug)]
pub enum ProcessError {
    Io {
        program: OsString,
        source: io::Error,
    },
    Unsuccessful {
        program: OsString,
        output: Output,
    },
}

impl fmt::Display for ProcessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { program, source } => {
                write!(formatter, "could not run {program:?}: {source}")
            }
            Self::Unsuccessful { program, output } => {
                write!(formatter, "{program:?} failed with {}", output.status)
            }
        }
    }
}

impl Error for ProcessError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Unsuccessful { .. } => None,
        }
    }
}

/// Runs a command without a shell and captures its stdout and stderr.
///
/// An unsuccessful exit retains the captured output in [`ProcessError::Unsuccessful`].
pub fn run(command: &mut Command) -> Result<Output, ProcessError> {
    let output = command.output().map_err(|source| ProcessError::Io {
        program: command.get_program().to_owned(),
        source,
    })?;

    if output.status.success() {
        Ok(output)
    } else {
        Err(ProcessError::Unsuccessful {
            program: command.get_program().to_owned(),
            output,
        })
    }
}
