//! The error a conversion or load can fail with.

use std::{
    fmt, io,
    path::{Path, PathBuf},
};

/// Why a document could not be loaded or converted.
///
/// Parsing and rendering never fail, so every error is a file that could not be
/// read or written. Each variant names the file, and [`io_error`] gives the
/// underlying cause.
///
/// The [`Display`](fmt::Display) text holds both, for example `cannot read
/// guide.adoc: No such file or directory (os error 2)`. An `Error` converts to
/// an [`io::Error`] with the same text and [kind](io::Error::kind), so `?`
/// works in a function that returns [`io::Result`].
///
/// # Examples
///
/// ```
/// use asciidoc_html5::{convert_file, Error};
///
/// match convert_file("no-such-file.adoc") {
///     Err(Error::ReadInput { path, .. }) => {
///         assert_eq!(path.to_str(), Some("no-such-file.adoc"));
///     }
///     _ => unreachable!(),
/// }
/// ```
///
/// [`io_error`]: Self::io_error
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The input file could not be read, or is not valid UTF-8 (which has the
    /// kind [`io::ErrorKind::InvalidData`]).
    #[non_exhaustive]
    ReadInput {
        /// The input file, as the caller gave it.
        path: PathBuf,

        /// The cause.
        error: io::Error,
    },

    /// An [`AssetWriter`](crate::AssetWriter) could not write a companion file.
    #[non_exhaustive]
    WriteAsset {
        /// The path of the companion file, as the writer received it: normally
        /// relative to the output directory.
        path: PathBuf,

        /// The cause.
        error: io::Error,
    },
}

impl Error {
    /// The file that could not be read or written.
    pub fn path(&self) -> &Path {
        match self {
            Self::ReadInput { path, .. } | Self::WriteAsset { path, .. } => path,
        }
    }

    /// The underlying cause.
    pub fn io_error(&self) -> &io::Error {
        match self {
            Self::ReadInput { error, .. } | Self::WriteAsset { error, .. } => error,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let action = match self {
            Self::ReadInput { .. } => "read",
            Self::WriteAsset { .. } => "write",
        };
        write!(
            f,
            "cannot {action} {}: {}",
            self.path().display(),
            self.io_error()
        )
    }
}

// The text already includes the cause, so `source` does not repeat it.
impl std::error::Error for Error {}

impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        Self::new(error.io_error().kind(), error)
    }
}

#[cfg(test)]
mod tests {
    use std::{io, path::Path};

    use crate::{
        convert_file, convert_with_writer, load_file, load_file_deferred, Asset, AssetWriter,
        Error, Options, SafeMode,
    };

    // Every entry point that reads a file says which one it could not read.
    #[test]
    fn names_an_unreadable_input() {
        let path = "no-such-dir/no-such-file.adoc";
        for error in [
            convert_file(path).expect_err("missing"),
            load_file(path).expect_err("missing"),
            load_file_deferred(path).expect_err("missing"),
        ] {
            assert!(matches!(error, Error::ReadInput { .. }));
            assert_eq!(error.path(), Path::new(path));
            assert_eq!(error.io_error().kind(), io::ErrorKind::NotFound);
            assert!(error
                .to_string()
                .starts_with("cannot read no-such-dir/no-such-file.adoc: "));

            let text = error.to_string();
            let error = io::Error::from(error);
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert_eq!(error.to_string(), text);
        }
    }

    // A failed companion file is told apart from a failed input, and named.
    #[test]
    fn names_an_unwritable_companion_file() {
        struct FailingWriter;

        impl AssetWriter for FailingWriter {
            fn write_asset(&mut self, _asset: &Asset<'_>) -> io::Result<()> {
                Err(io::Error::other("disk full"))
            }
        }

        let options = Options::new()
            .standalone(true)
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss");
        let error =
            convert_with_writer("= Doc", &options, &mut FailingWriter).expect_err("refused");

        assert!(matches!(error, Error::WriteAsset { .. }));
        assert_eq!(error.path(), Path::new("asciidoctor.css"));
        assert_eq!(error.to_string(), "cannot write asciidoctor.css: disk full");
    }
}
