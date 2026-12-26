//! Reading the files that rendering needs, and reporting those that can't be
//! read.
//!
//! [`FileReader`] serves both the handlers that `asciidoc-parser` calls while
//! it renders inline content and this crate's own renderer. So a file is read,
//! or refused, identically whichever of the two asks for it.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use asciidoc_parser::SafeMode;

use crate::{
    include_handler::{
        jail_breach, read_confined, read_confined_bytes, resolve_in_dir, JailBreach,
        ReadBytesOutcome, ReadOutcome,
    },
    render_warning::{RenderFileKind, RenderWarning, WarningLog},
    renderer::looks_like_uri,
    svg_file_handler::normalize_source,
};

/// Reads files from the filesystem, anchored at a base directory and confined
/// by the safe mode, with the same jail as the
/// [include handler](crate::include_handler).
#[derive(Clone, Debug)]
pub(crate) struct FileReader {
    /// The base directory: the anchor for paths and, when jailed, the boundary
    /// reads may not cross. Expected to be absolute. Without one, no file can
    /// be read.
    base_dir: Option<PathBuf>,

    /// The safe mode in force, which decides whether reads are jailed.
    safe: SafeMode,

    /// Whether the caller set `allow-uri-read`.
    allow_uri_read: bool,

    /// Where to report files that can't be read.
    log: Arc<WarningLog>,
}

impl FileReader {
    pub(crate) fn new(
        base_dir: Option<PathBuf>,
        safe: SafeMode,
        allow_uri_read: bool,
        log: Arc<WarningLog>,
    ) -> Self {
        Self {
            base_dir,
            safe,
            allow_uri_read,
            log,
        }
    }

    /// Reads the SVG at `target`, a web path that already has any `imagesdir`
    /// prefix, to embed its contents. Returns `None` if they can't be read or
    /// are empty.
    ///
    /// The contents are [normalized](normalize_source), as in Asciidoctor.
    pub(crate) fn read_svg(&self, target: &str) -> Option<String> {
        let kind = RenderFileKind::Svg;
        if self.is_remote(kind, target) {
            return None;
        }

        let (path, content) = self.read_at_web_path(kind, target, Self::read_text);
        let Some(content) = content else {
            self.report(RenderWarning::NotReadable { kind, path });
            return None;
        };

        let content = normalize_source(&content);
        if content.is_empty() {
            self.report(RenderWarning::Empty { kind, path });
            return None;
        }

        Some(content)
    }

    /// Reads the image at `target` in the directory `asset_dir`, to embed it as
    /// a `data:` URI.
    pub(crate) fn read_image(&self, asset_dir: &str, target: &str) -> Option<Vec<u8>> {
        let kind = RenderFileKind::Image;
        let path = self.locate(kind, asset_dir, target);
        let bytes = self.read_bytes(&path);
        if bytes.is_none() {
            self.report(RenderWarning::NotReadable { kind, path });
        }
        bytes
    }

    /// Reads the image at the web path `target`, as [`read_image`] does.
    ///
    /// [`read_image`]: Self::read_image
    pub(crate) fn read_image_at_web_path(&self, target: &str) -> Option<Vec<u8>> {
        let kind = RenderFileKind::Image;
        let (path, bytes) = self.read_at_web_path(kind, target, Self::read_bytes);
        if bytes.is_none() {
            self.report(RenderWarning::NotReadable { kind, path });
        }
        bytes
    }

    /// Reads the docinfo file at `target`, and [normalizes](normalize_source)
    /// its contents, as in Asciidoctor.
    ///
    /// A document need not have all the docinfo files that it could, so a file
    /// that can't be read is not reported. Only a refused path is.
    pub(crate) fn read_docinfo(&self, target: &str) -> Option<String> {
        let path = self.locate(RenderFileKind::Docinfo, "", target);
        self.read_text(&path)
            .map(|content| normalize_source(&content))
    }

    /// Reads the custom stylesheet at `target`, to embed it.
    pub(crate) fn read_stylesheet(&self, target: &str) -> Option<String> {
        let kind = RenderFileKind::Stylesheet;
        if self.is_remote(kind, target) {
            return None;
        }

        let path = self.locate(kind, "", target);
        let content = self.read_text(&path);
        if content.is_none() {
            self.report(RenderWarning::NotReadable { kind, path });
        }
        content
    }

    /// Reads the custom stylesheet at `target`, to copy it to `dest` in the
    /// output directory.
    pub(crate) fn read_stylesheet_to_copy(&self, target: &str, dest: &Path) -> Option<String> {
        let path = self.locate(RenderFileKind::StylesheetCopy, "", target);
        let content = self.read_text(&path);
        if content.is_none() {
            let dest = dest.to_path_buf();
            self.report(RenderWarning::StylesheetNotCopied { path, dest });
        }
        content
    }

    /// Reports `warning` to the log.
    pub(crate) fn report(&self, warning: RenderWarning) {
        self.log.report(warning);
    }

    /// Whether `target` is a URI, which is reported, because it can't be read.
    fn is_remote(&self, kind: RenderFileKind, target: &str) -> bool {
        let remote = looks_like_uri(target);
        if remote {
            self.report(RenderWarning::Remote {
                kind,
                uri: target.to_string(),
                allow_uri_read: self.allow_uri_read,
            });
        }
        remote
    }

    /// Reads the file at the web path `target` with `read`, and returns the
    /// path that was read or, if none could be, the one to report.
    ///
    /// Each space of the file name is written `%20` in a web path. A file whose
    /// name really has `%20` is the rare case, so that is tried last.
    fn read_at_web_path<T>(
        &self,
        kind: RenderFileKind,
        target: &str,
        read: impl Fn(&Self, &Path) -> Option<T>,
    ) -> (PathBuf, Option<T>) {
        let path = self.locate(kind, "", &target.replace("%20", " "));
        let content = read(self, &path);
        if content.is_none() && target.contains("%20") {
            let literal = self.resolve("", target);
            if let Some(content) = read(self, &literal) {
                return (literal, Some(content));
            }
        }

        (path, content)
    }

    /// Resolves `target` in the directory `dir`, reporting it if the safe mode
    /// does not allow the path as given.
    fn locate(&self, kind: RenderFileKind, dir: &str, target: &str) -> PathBuf {
        if let Some(base_dir) = &self.base_dir {
            let breach = jail_breach(base_dir, self.safe, dir, target);
            report_breach(&self.log, kind, breach, dir, target);
        }

        self.resolve(dir, target)
    }

    /// Resolves `target` in the directory `dir`, or only joins the two without
    /// a base directory.
    fn resolve(&self, dir: &str, target: &str) -> PathBuf {
        match &self.base_dir {
            Some(base_dir) => resolve_in_dir(base_dir, self.safe, dir, target),
            None => PathBuf::from(join(dir, target)),
        }
    }

    /// Reads the text file at `path`. A file that is not UTF-8 can't be read.
    fn read_text(&self, path: &Path) -> Option<String> {
        match read_confined(self.base_dir.as_deref()?, self.safe, path) {
            ReadOutcome::Read(content) => Some(content),
            ReadOutcome::NotFound | ReadOutcome::NotReadable | ReadOutcome::NotDecodable => None,
        }
    }

    /// Reads the file at `path`.
    fn read_bytes(&self, path: &Path) -> Option<Vec<u8>> {
        match read_confined_bytes(self.base_dir.as_deref()?, self.safe, path) {
            ReadBytesOutcome::Read(bytes) => Some(bytes),
            ReadBytesOutcome::NotFound | ReadBytesOutcome::NotReadable => None,
        }
    }
}

/// Reports to `log` that `target`, in the directory `dir`, breaks out of the
/// jail, if `breach` says that it does.
pub(crate) fn report_breach(
    log: &WarningLog,
    kind: RenderFileKind,
    breach: JailBreach,
    dir: &str,
    target: &str,
) {
    if breach.climbs {
        log.report(RenderWarning::ClimbsOutOfBaseDir {
            kind,
            target: join(dir, target),
        });
    }

    if breach.outside {
        log.report(RenderWarning::OutsideBaseDir {
            kind,
            target: join(dir, target),
        });
    }
}

/// Joins `target` onto the directory `dir`, as written.
fn join(dir: &str, target: &str) -> String {
    if dir.is_empty() || crate::include_handler::is_absolute(target) {
        target.to_string()
    } else {
        format!("{}/{target}", dir.trim_end_matches(['/', '\\']))
    }
}
