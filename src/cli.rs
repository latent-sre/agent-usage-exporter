//! Fallible command output. Only fixed, operator-facing diagnostics may
//! cross the CLI boundary. Keep underlying I/O errors out of the terminal.
use std::{
    error::Error,
    fmt::{self, Display},
    io::{self, Write},
};

#[derive(Debug)]
pub(crate) enum Diagnostic {
    Report(&'static str),
    Write(io::Error),
    Confirmation(io::Error),
}

impl Diagnostic {
    fn message(&self) -> &'static str {
        match self {
            Self::Report(reason) => reason,
            Self::Write(_) => "Cannot write to standard output.",
            Self::Confirmation(_) => {
                "Operation committed. Could not write confirmation to standard output. Check the saved state before retrying."
            }
        }
    }
}

impl Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl Error for Diagnostic {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Report(_) => None,
            Self::Write(error) | Self::Confirmation(error) => Some(error),
        }
    }
}

impl From<Diagnostic> for &'static str {
    fn from(error: Diagnostic) -> Self {
        error.message()
    }
}

pub(crate) fn finish(
    result: crate::Result<()>,
    fallback: &'static str,
) -> Result<(), &'static str> {
    result.map_err(|error| {
        error
            .downcast_ref::<Diagnostic>()
            .map_or(fallback, Diagnostic::message)
    })
}

fn output(args: fmt::Arguments<'_>) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_fmt(args)?;
    stdout.flush()
}

pub(crate) fn text(body: &str) -> Result<(), Diagnostic> {
    output(format_args!("{body}")).map_err(Diagnostic::Write)
}

pub(crate) fn line(value: impl Display) -> Result<(), Diagnostic> {
    output(format_args!("{value}\n")).map_err(Diagnostic::Write)
}

pub(crate) fn receipt(applied: bool, value: impl Display) -> Result<(), Diagnostic> {
    if applied {
        output(format_args!("{value}\n")).map_err(Diagnostic::Confirmation)
    } else {
        line(value)
    }
}

pub(crate) fn warn(message: &'static str) {
    // There is no secondary destination if stderr itself is closed.
    let _ = writeln!(io::stderr().lock(), "{message}");
}
