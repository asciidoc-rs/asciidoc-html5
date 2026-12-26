//! Filesystem-backed reading of the images that `asciidoc-parser` renders,
//! anchored at a base directory and confined by the [safe mode](crate::SafeMode).
//!
//! With `data-uri` set, below [`SafeMode::Secure`](crate::SafeMode::Secure), each referenced image is
//! embedded as a base64 `data:` URI. Which crate does so depends on where the
//! image is:
//!
//! * Block images, admonition icons, and callout-list icons are rendered by
//!   this crate's own renderer, which reads the files itself.
//! * Inline images (`image:…[]`), `icon:` macros, and the callout numbers
//!   inside a verbatim block are rendered by `asciidoc-parser`, which delegates
//!   reading the file to an [`ImageFileHandler`]. This module supplies one.
//!
//! Both read through a [`FileReader`], so an image is embedded, or
//! refused, identically wherever it appears.

use asciidoc_parser::parser::{ImageContext, ImageFileHandler};

use crate::{file_reader::FileReader, renderer::looks_like_uri};

/// Reads images from the filesystem, anchored at a base directory and honoring
/// the safe mode's jail (the same one
/// [`FsIncludeFileHandler`](crate::include_handler::FsIncludeFileHandler)
/// enforces).
#[derive(Debug)]
pub(crate) struct FsImageFileHandler(pub(crate) FileReader);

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

        Some(self.0.read_image_at_web_path(target).unwrap_or_default())
    }
}
