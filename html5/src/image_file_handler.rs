//! Filesystem-backed reading of the images that `asciidoc-parser` renders,
//! anchored at a base directory and confined by the [safe mode](SafeMode).
//!
//! With `data-uri` set, below [`SafeMode::Secure`], each referenced image is
//! embedded as a base64 `data:` URI. Which crate does so depends on where the
//! image is:
//!
//! * Block images, admonition icons, and callout-list icons are rendered by
//!   this crate's own renderer, which reads the files itself.
//! * Inline images (`image:…[]`), `icon:` macros, and the callout numbers
//!   inside a verbatim block are rendered by `asciidoc-parser`, which delegates
//!   reading the file to an [`ImageFileHandler`]. This module supplies one.
//!
//! Both read through [`read_confined_bytes`], so an image is embedded, or
//! refused, identically wherever it appears.
//!
//! # Inline SVG
//!
//! An `opts=inline` SVG embeds the *contents* of the file, whether or not
//! `data-uri` is set. The parser asks its SVG handler for the file by the
//! image's `src`, and so, if the image handler has already turned that `src`
//! into a `data:` URI, asks for a file that does not exist.
//! [`InlineSvgRenderer`] prevents this: it holds back the image handler while
//! such an image is rendered, so that the SVG handler is given the path.

use std::{cell::Cell, path::PathBuf, sync::Arc};

use asciidoc_parser::{
    inlines::Image,
    parser::{HtmlInlineRenderer, ImageContext, ImageFileHandler, InlineRenderer, RenderContext},
    SafeMode,
};

use crate::{
    include_handler::{read_confined_bytes, resolve, ReadBytesOutcome},
    renderer::looks_like_uri,
};

/// Reads images from the filesystem, anchored at a base directory and honoring
/// the safe mode's jail (the same one
/// [`FsIncludeFileHandler`](crate::include_handler::FsIncludeFileHandler)
/// enforces).
#[derive(Debug)]
pub(crate) struct FsImageFileHandler {
    /// The base directory: the anchor for image targets and, when jailed, the
    /// boundary reads may not cross. Expected to be absolute.
    base_dir: PathBuf,

    /// The safe mode in force, which decides whether resolution is jailed.
    safe: SafeMode,
}

impl FsImageFileHandler {
    /// Creates a handler anchored at `base_dir` and confined according to
    /// `safe`.
    pub(crate) fn new(base_dir: PathBuf, safe: SafeMode) -> Self {
        Self { base_dir, safe }
    }

    /// Reads the file at `target`, or returns `None` when there is none that
    /// may be read.
    fn read(&self, target: &str) -> Option<Vec<u8>> {
        let path = resolve(&self.base_dir, self.safe, None, target);
        match read_confined_bytes(&self.base_dir, self.safe, &path) {
            ReadBytesOutcome::Read(bytes) => Some(bytes),
            ReadBytesOutcome::NotFound | ReadBytesOutcome::NotReadable => None,
        }
    }
}

impl ImageFileHandler for FsImageFileHandler {
    /// Returns the bytes of the image, or no bytes at all when it cannot be
    /// read, so that it embeds as an empty `data:` URI as in Asciidoctor.
    ///
    /// An image under a URI (such as an `imagesdir` on another host) is left
    /// linked, since this crate does not read from the network.
    fn resolve_image(&self, context: &ImageContext<'_>) -> Option<Vec<u8>> {
        let target = context.target();
        if looks_like_uri(target) {
            return None;
        }

        // The target is a web path, in which each space of the file name is
        // written `%20`. A file whose name really has `%20` is the rare case.
        let bytes = if target.contains("%20") {
            self.read(&target.replace("%20", " "))
                .or_else(|| self.read(target))
        } else {
            self.read(target)
        };

        Some(bytes.unwrap_or_default())
    }
}

thread_local! {
    /// Whether this thread is rendering an inline SVG, for which
    /// [`PausableImageFileHandler`] must not resolve the image.
    static RENDERING_INLINE_SVG: Cell<bool> = const { Cell::new(false) };
}

/// Delegates to another [`ImageFileHandler`], except while
/// [`InlineSvgRenderer`] renders an inline SVG.
#[derive(Clone, Debug)]
pub(crate) struct PausableImageFileHandler(pub(crate) Arc<dyn ImageFileHandler + Send + Sync>);

impl ImageFileHandler for PausableImageFileHandler {
    fn resolve_image(&self, context: &ImageContext<'_>) -> Option<Vec<u8>> {
        if RENDERING_INLINE_SVG.get() {
            return None;
        }

        self.0.resolve_image(context)
    }
}

/// The parser's HTML renderer, except that an `opts=inline` SVG image is
/// rendered with the [`PausableImageFileHandler`] held back. See the
/// [module documentation](self).
#[derive(Debug)]
pub(crate) struct InlineSvgRenderer;

impl InlineRenderer for InlineSvgRenderer {
    fn render_image(&self, image: &Image<'_>, context: &RenderContext, dest: &mut String) {
        // The parser's own test for an SVG image. The option has no effect on
        // any other image, which is embedded as usual.
        let is_svg = image.target.contains(".svg")
            || image
                .attrs
                .named_attribute("format")
                .is_some_and(|format| format.value() == "svg");

        let _paused = (is_svg && image.attrs.has_option("inline")).then(PauseGuard::new);
        HtmlInlineRenderer::default().render_image(image, context, dest);
    }
}

/// Lets the image handler resolve images again on this thread.
///
/// The parser resolves the image's `src` before it asks the SVG handler for the
/// file, so by then the image handler need not be held back. A caller's SVG
/// handler may itself convert a document, whose images must embed as usual.
pub(crate) fn resume_image_file_handler() {
    RENDERING_INLINE_SVG.set(false);
}

/// Holds back the image handler on this thread until dropped, or until
/// [`resume_image_file_handler`].
struct PauseGuard;

impl PauseGuard {
    fn new() -> Self {
        RENDERING_INLINE_SVG.set(true);
        Self
    }
}

impl Drop for PauseGuard {
    fn drop(&mut self) {
        resume_image_file_handler();
    }
}
