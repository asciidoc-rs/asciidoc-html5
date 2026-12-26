//! Problems found while rendering a document, and their delivery to the
//! caller's [handler](crate::Options::render_warning_handler).

use std::{
    collections::HashSet,
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

/// What a file that the conversion reads is for.
///
/// More kinds may be added, so a `match` on this needs a wildcard arm.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum RenderFileKind {
    /// A custom stylesheet to embed in the page.
    Stylesheet,

    /// A custom stylesheet to copy next to the page, under the `copycss`
    /// attribute.
    StylesheetCopy,

    /// An image or icon to embed as a `data:` URI, under the `data-uri`
    /// attribute.
    Image,

    /// An SVG image to embed as an `<svg>` element (`opts=inline`).
    Svg,

    /// A docinfo file.
    Docinfo,

    /// The target of an `include::` directive.
    Include,
}

impl RenderFileKind {
    /// The name Asciidoctor gives this kind of file in a message about its
    /// contents.
    fn name(self) -> &'static str {
        match self {
            Self::Stylesheet | Self::StylesheetCopy => "stylesheet",
            Self::Image => "image",
            Self::Svg => "SVG",
            Self::Docinfo => "file",
            Self::Include => "include file",
        }
    }

    /// The name Asciidoctor gives this kind of file in a message about its
    /// path.
    fn path_name(self) -> &'static str {
        match self {
            Self::StylesheetCopy | Self::Docinfo => "path",
            _ => self.name(),
        }
    }
}

/// A problem found while rendering a document, as given to the
/// [`Options::render_warning_handler`](crate::Options::render_warning_handler).
///
/// None of these stops the conversion. Asciidoctor logs each of them as a
/// warning, and [`Display`](fmt::Display) gives the text of its message, without
/// the name of the document that some of its messages start with. The text
/// differs where this crate does something else than Asciidoctor.
///
/// More problems may be added, and more fields to each, so a `match` on this
/// needs a wildcard arm and a `..` in each pattern.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum RenderWarning {
    /// A file does not exist, or can't be read. This includes a symbolic link
    /// that the safe mode forbids to follow, and text that is not UTF-8.
    #[non_exhaustive]
    NotReadable {
        /// What the file is for.
        kind: RenderFileKind,

        /// The path that was tried. It is as the document gives it if there is
        /// no [base directory](crate::Options::base_dir) to resolve it against.
        path: PathBuf,
    },

    /// The custom stylesheet that the page links to could not be read, and so
    /// was not copied next to the page.
    ///
    /// This does not matter if the stylesheet is at its destination already,
    /// which only the owner of the output directory can tell.
    #[non_exhaustive]
    StylesheetNotCopied {
        /// The path that was tried, as in [`NotReadable`](Self::NotReadable).
        path: PathBuf,

        /// Where the copy would have gone, relative to the output directory.
        dest: PathBuf,
    },

    /// The stylesheet that the page links to was not copied, because its
    /// destination is an absolute path or climbs out of the output directory,
    /// which the safe mode does not allow.
    ///
    /// Asciidoctor copies it to somewhere in the output directory instead,
    /// where the page does not link to.
    #[non_exhaustive]
    StylesheetOutsideOutputDir {
        /// The path that the page links to, relative to the output directory
        /// unless it is absolute.
        dest: PathBuf,
    },

    /// An SVG file has no contents.
    #[non_exhaustive]
    Empty {
        /// What the file is for.
        kind: RenderFileKind,

        /// The path of the file.
        path: PathBuf,
    },

    /// A file is at a URI, which this crate does not read from.
    #[non_exhaustive]
    Remote {
        /// What the file is for.
        kind: RenderFileKind,

        /// The URI.
        uri: String,

        /// Whether the caller set the `allow-uri-read` attribute, which has no
        /// effect in this crate.
        allow_uri_read: bool,
    },

    /// A path climbs out of the base directory, which the safe mode does not
    /// allow. The part that climbs was ignored.
    #[non_exhaustive]
    ClimbsOutOfBaseDir {
        /// What the file is for.
        kind: RenderFileKind,

        /// The path as the document gives it. In an included file, the target
        /// of an `include::` directive has the directory of that file in
        /// front.
        target: String,
    },

    /// An absolute path is outside the base directory, which the safe mode does
    /// not allow. It was taken as relative to the base directory instead.
    #[non_exhaustive]
    OutsideBaseDir {
        /// What the file is for.
        kind: RenderFileKind,

        /// The path as the document gives it.
        target: String,
    },
}

impl RenderWarning {
    /// What the file that this is about is for.
    #[must_use]
    pub fn file_kind(&self) -> RenderFileKind {
        match self {
            Self::StylesheetNotCopied { .. } | Self::StylesheetOutsideOutputDir { .. } => {
                RenderFileKind::StylesheetCopy
            }

            Self::NotReadable { kind, .. }
            | Self::Empty { kind, .. }
            | Self::Remote { kind, .. }
            | Self::ClimbsOutOfBaseDir { kind, .. }
            | Self::OutsideBaseDir { kind, .. } => *kind,
        }
    }
}

impl fmt::Display for RenderWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = self.file_kind();
        match self {
            Self::NotReadable {
                kind: RenderFileKind::Image,
                path,
            } => write!(
                f,
                "image to embed not found or not readable: {}",
                path.display()
            ),

            Self::NotReadable { path, .. } | Self::StylesheetNotCopied { path, .. } => write!(
                f,
                "{} does not exist or cannot be read: {}",
                kind.name(),
                path.display()
            ),

            Self::StylesheetOutsideOutputDir { dest } => write!(
                f,
                "stylesheet not copied to {}: the safe mode only allows a relative path within \
                 the output directory",
                dest.display()
            ),

            Self::Empty { path, .. } => {
                write!(
                    f,
                    "contents of {} is empty: {}",
                    kind.name(),
                    path.display()
                )
            }

            Self::Remote {
                uri,
                allow_uri_read,
                ..
            } => {
                let reason = if *allow_uri_read {
                    "allow-uri-read attribute not supported"
                } else {
                    "allow-uri-read attribute not enabled"
                };
                write!(
                    f,
                    "cannot retrieve contents of {} at URI: {uri} ({reason})",
                    kind.name()
                )
            }

            Self::ClimbsOutOfBaseDir { .. } => write!(
                f,
                "{} has illegal reference to ancestor of jail; recovering automatically",
                kind.path_name()
            ),

            Self::OutsideBaseDir { .. } => write!(
                f,
                "{} is outside of jail; recovering automatically",
                kind.path_name()
            ),
        }
    }
}

/// The caller's handler for a [`RenderWarning`].
#[derive(Clone)]
pub(crate) struct RenderWarningHandler(pub(crate) Arc<dyn Fn(&RenderWarning) + Send + Sync>);

impl fmt::Debug for RenderWarningHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RenderWarningHandler")
    }
}

/// Collects warnings, keeping the first of any that are the same.
///
/// The parser may render the same inline content more than once, so the number
/// of times that it asks for a file says nothing about the document.
#[derive(Debug, Default)]
pub(crate) struct WarningLog {
    /// Called with each new warning as it is reported.
    handler: Option<RenderWarningHandler>,

    entries: Mutex<Entries>,
}

#[derive(Debug, Default)]
struct Entries {
    seen: HashSet<RenderWarning>,

    /// The warnings in `seen`, in the order they were reported.
    ordered: Vec<RenderWarning>,
}

impl WarningLog {
    /// Creates a log that passes each new warning on to `handler`.
    pub(crate) fn with_handler(handler: Option<RenderWarningHandler>) -> Self {
        Self {
            handler,
            entries: Mutex::default(),
        }
    }

    /// Adds `warning`, unless the log already has it.
    pub(crate) fn report(&self, warning: RenderWarning) {
        {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if !entries.seen.insert(warning.clone()) {
                return;
            }
            entries.ordered.push(warning.clone());
        }

        // The lock is released by now, so the handler may do as it likes.
        if let Some(handler) = &self.handler {
            (handler.0)(&warning);
        }
    }

    /// The warnings so far, in the order they were reported.
    pub(crate) fn warnings(&self) -> Vec<RenderWarning> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ordered
            .clone()
    }
}
