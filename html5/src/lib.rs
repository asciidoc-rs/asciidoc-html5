//! HTML5 renderer for [AsciiDoc](https://asciidoc.org).
//!
//! This crate converts AsciiDoc source (as parsed by [`asciidoc_parser`]) into
//! an HTML5 document. The goal is output that is compatible with the default
//! `html5` backend of [Asciidoctor], so that documents render identically
//! whether they are processed by Asciidoctor or by this crate.
//!
//! The library deliberately depends only on [`asciidoc_parser`] and the
//! standard library. It carries no CLI or argument-parsing dependencies so that
//! it stays lean enough to embed in larger tools (for example, a future
//! Antora-style static site generator) that need HTML conversion as one step of
//! a bigger pipeline.
//!
//! # Examples
//!
//! ```
//! let html = asciidoc_html5::convert("= Hello\n\nWorld.");
//! assert!(html.contains("<p>World.</p>"));
//! ```
//!
//! To convert an AsciiDoc file on disk, use [`convert_file`]:
//!
//! ```no_run
//! let html = asciidoc_html5::convert_file("document.adoc")?;
//! println!("{html}");
//! # Ok::<(), asciidoc_html5::Error>(())
//! ```
//!
//! To *load* a document — parse it without converting — use [`load`] (or
//! [`load_file`]), inspect or transform the returned [`Document`], then render
//! it with [`convert_document`]:
//!
//! ```
//! let doc = asciidoc_html5::load("= Hello\n\nWorld.");
//! assert_eq!(doc.doctitle(), Some("Hello"));
//! let html = asciidoc_html5::convert_document(&doc);
//! ```
//!
//! # The parser's types
//!
//! Much of what you find in a [`Document`] is a type from [`asciidoc_parser`],
//! as are the file handlers that [`Options`] accepts. This crate re-exports
//! that crate, so `asciidoc_html5::asciidoc_parser::blocks::Block`, for
//! example, is always the version of the type that matches. A direct dependency
//! on `asciidoc-parser` works too, but its version must be compatible with the
//! one this crate uses.
//!
//! # Security
//!
//! **The output is not sanitized.** AsciiDoc lets a document put raw HTML into
//! the output, and no [`SafeMode`] changes that. Before you serve the HTML of a
//! document that you do not trust, run it through an HTML sanitizer.
//!
//! The safe mode limits the files that a document can read and write. The
//! default here is [`SafeMode::Secure`], which is the one to use for documents
//! that you do not trust. (The default of the `adoc` command is
//! [`SafeMode::Unsafe`].) No mode reads over the network.
//!
//! For the files that each mode can read and write, and for limits on time and
//! memory, see [Safe Modes].
//!
//! # Stability
//!
//! The HTML for a given document can change in any release, to bring it closer
//! to that of Asciidoctor. See [Stability and versioning] for what the version
//! number covers.
//!
//! [Stability and versioning]: https://github.com/asciidoc-rs/asciidoc-html5#stability-and-versioning
//! [Safe Modes]: https://github.com/asciidoc-rs/asciidoc-html5/blob/main/docs/modules/ROOT/pages/safe-modes.adoc
//! [Asciidoctor]: https://asciidoctor.org

#![deny(missing_docs)]
#![forbid(unsafe_code)]
// No input may make the renderer panic. These lints reject the constructs that
// could, including string slices, which panic if an index falls inside a
// character. The unit tests are exempt, because a panic there is a failed test.
#![cfg_attr(
    not(test),
    deny(
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::string_slice,
        clippy::unwrap_used
    )
)]

use std::{fs, path::Path, sync::Arc};

mod asset_writer;
mod attributes;
mod base64;
mod copycss;
mod docinfo_handler;
mod document;
mod error;
mod file_reader;
mod html;
mod image_file_handler;
mod image_target_resolver;
mod include_handler;
mod options;
mod outline;
mod render_warning;
mod renderer;
mod svg_file_handler;

pub use asciidoc_parser::{self, Parser, ReferenceTime, SafeMode};
pub use asset_writer::{Asset, AssetKind, AssetWriter, DirAssetWriter};
use attributes::HeaderState;
pub use document::Document;
pub use error::Error;
use file_reader::FileReader;
pub use image_target_resolver::ImageTargetResolver;
pub use options::{Doctype, Options};
pub use outline::OutlineOptions;
pub use render_warning::{RenderFileKind, RenderWarning};

#[cfg(test)]
mod tests;

/// Runs the examples in the README as tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

/// Parses `source` as AsciiDoc and renders it to *embedded*, body-only HTML5.
///
/// This is the convenience entry point for callers that start from raw
/// AsciiDoc text. It parses the source with a default [`Parser`] and then hands
/// the resulting [`Document`] to [`convert_document`].
///
/// Like Asciidoctor's string `convert`, this returns embedded output — the
/// converted body with no `<!DOCTYPE>`/`<head>`/`<body>` shell — suitable for
/// dropping into a surrounding template. To render a complete standalone
/// document from a string, convert with [`convert_with`] under
/// [`Options::standalone(true)`](Options::standalone); the file entry point
/// [`convert_file`] is standalone by default.
///
/// As in Asciidoctor, the renderer adds no final line feed, but keeps a line
/// feed that belongs to the content. This applies to every function in this
/// crate that returns HTML.
///
/// For callers that already hold a parsed [`Document`] (for example, to inspect
/// or transform it first), call [`convert_document`] directly; produce that
/// document with [`load`]/[`load_file`], which parse under [`Options`] the way
/// this function does. To supply document attributes from outside the source
/// (Asciidoctor's `-a name=value`), or to embed a custom stylesheet, use
/// [`convert_with`].
#[must_use]
pub fn convert(source: &str) -> String {
    convert_with(source, &Options::default())
}

/// Parses `source` as AsciiDoc and renders it to HTML5, seeding the parser with
/// the document attributes carried by `options`.
///
/// Like [`convert`], this returns *embedded*, body-only output by default;
/// pass [`Options::standalone(true)`](Options::standalone) for a complete
/// standalone document.
///
/// This is the attribute-aware counterpart to [`convert`]: the attributes in
/// `options` are the equivalent of Asciidoctor's `-a name=value` CLI option and
/// the `attributes` API option, supplying (and, for overrides, locking) values
/// from outside the document source. See [`Options`] for override vs. soft-set
/// precedence.
///
/// Unlike [`convert_document`], this path also honors a custom stylesheet when
/// the document selects one and it is *embedded* (rather than linked): the CSS
/// comes from [`Options::stylesheet_content`] when the caller supplied it,
/// otherwise it is read from disk relative to the base directory (see
/// [`Options::base_dir`]/[`Options::input_file`]) under the same safe-mode jail
/// as `include::` targets. Without a base directory — the plain [`convert`]
/// case — an embedded custom stylesheet has no source to read, so its
/// `<style>` element is empty.
///
/// # Examples
///
/// ```
/// use asciidoc_html5::{convert_with, Options};
///
/// // A standalone document links the default stylesheet under `linkcss`.
/// let opts = Options::new().standalone(true).set_attribute("linkcss");
/// let html = convert_with("= Doc\n\nBody.", &opts);
/// assert!(html.contains(r#"<link rel="stylesheet" href="./asciidoctor.css">"#));
/// ```
#[must_use]
pub fn convert_with(source: &str, options: &Options) -> String {
    convert_document(&load_with(source, options))
}

/// Parses and renders `source` like [`convert_with`], and additionally emits
/// the companion files the conversion calls for through `writer`.
///
/// Today the only companion file is the stylesheet copied under the `copycss`
/// attribute: when the stylesheet is *linked* and `copycss` is enabled (its
/// default under the `unsafe` and `safe` modes; under `server` only the caller
/// can enable it, and under `secure` nothing is copied), the linked stylesheet
/// is written through `writer` at its path relative to the output directory —
/// the default stylesheet as `asciidoctor.css` (under `stylesdir` when set), a
/// custom stylesheet at its `stylesdir` web path, the same location the head
/// links. A path outside the output directory is written only under `unsafe`,
/// and only when `writer` [accepts such paths](AssetWriter::accepts_outside_paths).
/// This is the piece [`convert_with`] cannot do on its own: the library
/// renders text to text and does not own the output directory, so a caller that
/// wants `copycss` to take effect supplies an [`AssetWriter`] (for the
/// filesystem, [`DirAssetWriter`] rooted at the output directory) to receive
/// the write.
///
/// The returned HTML is byte-identical to [`convert_with`]'s; `copycss` is a
/// pure file side effect and never changes the document. A custom stylesheet's
/// bytes are read from disk under the same base directory and safe-mode jail as
/// an embedded stylesheet, so a copy happens only when a base directory anchors
/// the read (see [`Options::base_dir`]/[`Options::input_file`]).
///
/// # Errors
///
/// Returns an [`Error::WriteAsset`] if `writer` fails to write a companion
/// file.
pub fn convert_with_writer(
    source: &str,
    options: &Options,
    writer: &mut (impl AssetWriter + ?Sized),
) -> Result<String, Error> {
    render_with_writer(&load_with(source, options), None, writer)
}

/// Renders `document` to HTML under `options`, those that it gives for the
/// rendering.
fn render_with(document: &Document, options: &Options) -> String {
    let files = options.file_reader(options.warning_log());
    render(document, &document.header_state(options), options, &files)
}

/// Renders `document` to HTML, reading the files it needs through `files`.
/// Shared by the entry points with and without an [`AssetWriter`].
fn render(
    document: &Document,
    header: &HeaderState<'_>,
    options: &Options,
    files: &FileReader,
) -> String {
    // A custom, embedded stylesheet takes its CSS from the caller when
    // supplied, otherwise from disk. Keeping this a separate binding keeps
    // the borrow of `document` from the read helper separate from the
    // render call. Embedded output emits no stylesheet, so none is read there.
    let stylesheet = options.custom_stylesheet().map(str::to_owned).or_else(|| {
        let target = renderer::embeddable_stylesheet_target(&header.attributes)
            .filter(|_| options.is_standalone())?;
        files.read_stylesheet(&target)
    });

    // Report what the parser could not read as well. It resolves the docinfo of
    // embedded output too, though that has none.
    for warning in document.load_warnings() {
        if options.is_standalone() || warning.file_kind() != RenderFileKind::Docinfo {
            files.report(warning);
        }
    }

    renderer::render_document(
        header,
        stylesheet.as_deref(),
        options.is_standalone(),
        files,
        options.image_targets().map(AsRef::as_ref),
        options.source_locations_enabled(),
    )
}

/// Writes the `copycss` stylesheet copy through `writer`, when the document
/// calls for it: the primary stylesheet. A no-op when it does not apply.
///
/// Asciidoctor also copies the active syntax highlighter's stylesheet (e.g.
/// CodeRay's), but the server-side highlighters are not supported here (see the
/// project README), so there is no highlighter stylesheet to copy.
fn emit_stylesheet_copy(
    header: &HeaderState<'_>,
    options: &Options,
    files: &FileReader,
    writer: &mut (impl AssetWriter + ?Sized),
) -> Result<(), Error> {
    if let Some(copy) = copycss::stylesheet_copy(&header.attributes, options, files) {
        match &copy.dest {
            // Leave the path to the writer only if it has opted in to paths
            // that leave the output directory.
            copycss::StylesheetDest::Outside(_) if !writer.accepts_outside_paths() => {}

            copycss::StylesheetDest::Inside(path) | copycss::StylesheetDest::Outside(path) => {
                let asset = Asset::new(AssetKind::Stylesheet, path, copy.content.as_bytes());
                writer
                    .write_asset(&asset)
                    .map_err(|error| Error::WriteAsset {
                        path: path.clone(),
                        error,
                    })?;
            }
        }
    }

    Ok(())
}

/// Reads the AsciiDoc file at `path` and renders it to a complete HTML5
/// document.
///
/// This is the file-based counterpart to [`convert`]: it reads `path` as UTF-8
/// and renders the contents. Unlike [`convert`], it returns a complete document
/// rather than only the body, and it knows the name and directory of the file.
/// It mirrors Asciidoctor's `convert_file`.
///
/// # Errors
///
/// Returns an [`Error::ReadInput`] if `path` cannot be read or is not valid
/// UTF-8.
///
/// # Examples
///
/// ```no_run
/// let html = asciidoc_html5::convert_file("document.adoc")?;
/// println!("{html}");
/// # Ok::<(), asciidoc_html5::Error>(())
/// ```
pub fn convert_file<P: AsRef<Path>>(path: P) -> Result<String, Error> {
    convert_file_with(path, &Options::default())
}

/// Reads the AsciiDoc file at `path` and renders it to a complete HTML5
/// document, seeding the parser with the document attributes carried by
/// `options`.
///
/// This is the attribute-aware counterpart to [`convert_file`], the file-based
/// counterpart to [`convert_with`]. See [`Options`] for the attributes it
/// accepts and their override vs. soft-set precedence.
///
/// The `path` is recorded as the primary document (see
/// [`Options::input_file`]), so — unless the caller sets one with
/// [`Options::base_dir`] — the file's own directory becomes the base directory
/// that anchors its `include::` directives and (under a jailed safe mode)
/// confines include resolution.
///
/// # Errors
///
/// Returns an [`Error::ReadInput`] if `path` cannot be read or is not valid
/// UTF-8.
pub fn convert_file_with<P: AsRef<Path>>(path: P, options: &Options) -> Result<String, Error> {
    let path = path.as_ref();
    let source = read_input(path)?;
    Ok(convert_with(
        &source,
        &options.clone().input_file(path).default_standalone(),
    ))
}

/// Reads the AsciiDoc file at `path`, renders it like [`convert_file_with`],
/// and emits the conversion's companion files through `writer`.
///
/// This is the file-based counterpart to [`convert_with_writer`] and the
/// [`AssetWriter`]-aware counterpart to [`convert_file_with`]: reading `path`
/// records it as the primary document (anchoring its `include::` resolution
/// and, absent an explicit [`base_dir`](Options::base_dir), the base
/// directory), so a custom stylesheet copied under `copycss` is read relative
/// to the file's own directory. See [`convert_with_writer`] for what `copycss`
/// writes.
///
/// # Errors
///
/// Returns an [`Error::ReadInput`] if `path` cannot be read or is not valid
/// UTF-8, or an [`Error::WriteAsset`] if `writer` fails to write a companion
/// file.
pub fn convert_file_with_writer<P: AsRef<Path>>(
    path: P,
    options: &Options,
    writer: &mut (impl AssetWriter + ?Sized),
) -> Result<String, Error> {
    let path = path.as_ref();
    let source = read_input(path)?;
    convert_with_writer(
        &source,
        &options.clone().input_file(path).default_standalone(),
        writer,
    )
}

/// Parses `source` as AsciiDoc into a [`Document`] — the *load* step on its
/// own, without converting.
///
/// This is the parse-only counterpart to [`convert`]: where `convert` parses
/// and renders in one call, `load` stops at the parsed [`Document`], the
/// in-memory model you can inspect (its title, attributes, and block structure)
/// or transform before rendering it with [`convert_document`]. It mirrors
/// Asciidoctor's `load` entry point.
///
/// The returned document is fully owned (`Document`): the parser
/// copies what it needs from `source`, so the document does not borrow from it
/// and can be returned, stored, or moved freely.
///
/// `load` parses under the default [`Options`] — the same configuration
/// [`convert`] uses — so `convert_document(&load(source))` equals
/// `convert(source)`. To parse under externally-supplied attributes or a chosen
/// safe mode, use [`load_with`].
///
/// # Examples
///
/// ```
/// let doc = asciidoc_html5::load("= Hello\n\nWorld.");
/// assert_eq!(doc.doctitle(), Some("Hello"));
/// ```
pub fn load(source: &str) -> Document {
    load_with(source, &Options::default())
}

/// Parses `source` as AsciiDoc into a [`Document`], applying the parse-time
/// settings carried by `options` — the *load* step with [`Options`].
///
/// This is the parse-only counterpart to [`convert_with`] and the
/// [`Options`]-aware counterpart to [`load`]. `options` seeds the parser
/// exactly as [`convert_with`] does: the externally-supplied document
/// attributes (with override vs. soft-default precedence), the [safe
/// mode](Options::safe_mode), and — when the caller names a base directory or
/// primary file — `include::` and docinfo resolution confined by the safe
/// mode's jail. These settings live across several lower-level
/// `asciidoc-parser` [`Parser`] builder methods; `load_with` is the single call
/// that applies the whole [`Options`] bundle.
///
/// The returned document keeps `options`, and [`convert_document`] renders it
/// under them, so `convert_document(&load_with(source, options))` equals
/// `convert_with(source, options)`.
pub fn load_with(source: &str, options: &Options) -> Document {
    let options = options.anchored();
    let log = Arc::default();
    let parsed = options.parser_for(source, &log).parse(source);
    Document::new(parsed, options, log)
}

/// Parses `source` as AsciiDoc into a [`Document`] with cross-references left
/// **unresolved** — the *deferred* counterpart to [`load`] for multi-document
/// pipelines.
///
/// See [`load_deferred_with`], which this calls with the default [`Options`].
pub fn load_deferred(source: &str) -> Document {
    load_deferred_with(source, &Options::default())
}

/// Parses `source` as AsciiDoc into a [`Document`] with cross-references left
/// **unresolved**, applying `options` like [`load_with`] — the *deferred*
/// counterpart to [`load_with`] for multi-document pipelines.
///
/// [`load_with`] (and [`load`]) resolve cross-references (`<<id>>`,
/// `xref:id[…]`) against the document's own catalog as part of parsing —
/// exactly right for a single, self-contained document, but too early for a
/// site-wide pipeline (e.g. an Antora-style generator, per
/// `html5/ARCHITECTURE.md`'s multi-document story) that needs to parse every
/// page first, build a combined cross-reference index, and only then resolve
/// each page against it. `load_deferred_with` applies the same [`Options`]
/// bundle `load_with` does — attributes, safe mode, and the
/// include/docinfo/SVG/image handlers it installs — but calls
/// `asciidoc-parser`'s [`Parser::parse_deferred`] instead of [`Parser::parse`],
/// so the returned [`Document`] carries its cross-references unresolved.
///
/// Resolving a cross-reference re-renders the content around it. The
/// [`Document`] retains everything that re-rendering needs (the document
/// attributes in force where each block was written, and the path resolver and
/// image/SVG file handlers [`Options`] installed for the parse), so
/// [`Document::resolve_references`] needs no `Parser`, and a deferred document
/// can be resolved at any later point, on any thread.
///
/// The typical flow: call `load_deferred_with` (or [`load_file_deferred_with`])
/// for every page, merge the pages'
/// [`catalog`](asciidoc_parser::Document::catalog)s into a combined index, then for each page
/// call `document.resolve_references(&resolver, &renderer)` with a resolver
/// backed by that index (and an [`HtmlInlineRenderer`], the [`InlineRenderer`]
/// whose output this crate produces) before rendering with
/// [`convert_document`].
///
/// `load_deferred_with` plus resolving with a default,
/// [`CatalogResolver`] backed by the document's own catalog reproduces
/// [`load_with`]'s auto-resolution — `load_deferred_with` is a strict superset
/// of what `load_with` does, deferring only the resolution step.
///
/// # Examples
///
/// ```
/// use asciidoc_html5::{
///     asciidoc_parser::parser::{CatalogResolver, HtmlInlineRenderer},
///     convert_document, load_deferred_with, Options,
/// };
///
/// let mut doc = load_deferred_with(
///     "[#target]\n== Section\n\nSee <<target>>.",
///     &Options::default(),
/// );
///
/// // Resolve against this document's own catalog, standing in for a
/// // site-wide index in a real multi-document pipeline.
/// let catalog = doc.catalog().clone();
/// let resolver = CatalogResolver::new(&catalog);
/// doc.resolve_references(&resolver, &HtmlInlineRenderer::new());
///
/// let html = convert_document(&doc);
/// assert!(html.contains("<a href=\"#target\">Section</a>"));
/// ```
///
/// [`Parser::parse_deferred`]: asciidoc_parser::Parser::parse_deferred
/// [`CatalogResolver`]: asciidoc_parser::parser::CatalogResolver
/// [`HtmlInlineRenderer`]: asciidoc_parser::parser::HtmlInlineRenderer
/// [`InlineRenderer`]: asciidoc_parser::parser::InlineRenderer
pub fn load_deferred_with(source: &str, options: &Options) -> Document {
    let options = options.anchored();
    let log = Arc::default();
    let parsed = options.parser_for(source, &log).parse_deferred(source);
    Document::new(parsed, options, log)
}

/// Reads the AsciiDoc file at `path` and parses it into a [`Document`] with
/// cross-references left **unresolved** — the file-based counterpart to
/// [`load_deferred`].
///
/// # Errors
///
/// Returns an [`Error::ReadInput`] if `path` cannot be read or is not valid
/// UTF-8.
pub fn load_file_deferred<P: AsRef<Path>>(path: P) -> Result<Document, Error> {
    load_file_deferred_with(path, &Options::default())
}

/// Reads the AsciiDoc file at `path` and parses it into a [`Document`] with
/// cross-references left **unresolved**, applying `options` — the file-based
/// counterpart to [`load_deferred_with`].
///
/// Like [`load_file_with`], it records `path` as the primary document (see
/// [`Options::input_file`]).
///
/// # Errors
///
/// Returns an [`Error::ReadInput`] if `path` cannot be read or is not valid
/// UTF-8.
pub fn load_file_deferred_with<P: AsRef<Path>>(
    path: P,
    options: &Options,
) -> Result<Document, Error> {
    let path = path.as_ref();
    let source = read_input(path)?;
    Ok(load_deferred_with(
        &source,
        &options.clone().input_file(path),
    ))
}

/// Reads the AsciiDoc file at `path` and parses it into a [`Document`] — the
/// *load* step for a file on disk.
///
/// This is the file-based counterpart to [`load`] and the parse-only
/// counterpart to [`convert_file`]: it reads `path` as UTF-8 and parses the
/// contents, returning the owned [`Document`]. It mirrors Asciidoctor's
/// `load_file` entry point.
///
/// # Errors
///
/// Returns an [`Error::ReadInput`] if `path` cannot be read or is not valid
/// UTF-8.
///
/// # Examples
///
/// ```no_run
/// let doc = asciidoc_html5::load_file("document.adoc")?;
/// println!("{:?}", doc.doctitle());
/// # Ok::<(), asciidoc_html5::Error>(())
/// ```
pub fn load_file<P: AsRef<Path>>(path: P) -> Result<Document, Error> {
    load_file_with(path, &Options::default())
}

/// Reads the AsciiDoc file at `path` and parses it into a [`Document`],
/// applying the parse-time settings carried by `options` — the *load* step for
/// a file, with [`Options`].
///
/// This is the file-based counterpart to [`load_with`] and the parse-only
/// counterpart to [`convert_file_with`]. Like [`convert_file_with`], it records
/// `path` as the primary document (see [`Options::input_file`]), so — absent an
/// explicit [`base_dir`](Options::base_dir) — the file's own directory anchors
/// and (under a jailed safe mode) confines include and docinfo resolution.
///
/// As in Asciidoctor, the document renders to embedded output unless `options`
/// asks for a [standalone](Options::standalone) document, even though
/// [`convert_file_with`] defaults to one. Once `options` gives the output mode,
/// `convert_document(&load_file_with(path, options)?)` equals
/// `convert_file_with(path, options)?`.
///
/// # Errors
///
/// Returns an [`Error::ReadInput`] if `path` cannot be read or is not valid
/// UTF-8.
pub fn load_file_with<P: AsRef<Path>>(path: P, options: &Options) -> Result<Document, Error> {
    let path = path.as_ref();
    let source = read_input(path)?;
    Ok(load_with(&source, &options.clone().input_file(path)))
}

/// Reads the input file at `path`.
fn read_input(path: &Path) -> Result<String, Error> {
    fs::read_to_string(path).map_err(|error| Error::ReadInput {
        path: path.to_path_buf(),
        error,
    })
}

/// Renders an already-parsed [`Document`] to HTML5.
///
/// This is the render-only half of the load-and-convert split: pair it with
/// [`load`]/[`load_file`] (which parse under [`Options`]) to run the load and
/// convert steps separately, capturing or transforming the [`Document`] in
/// between.
///
/// The document is rendered under the [`Options`] it was loaded with, so
/// `convert_document(&load(source))` equals `convert(source)`, and
/// `convert_document(&load_with(source, options))` equals
/// `convert_with(source, options)`. The output is therefore *embedded*,
/// body-only HTML — with no `<!DOCTYPE>`/`<head>`/`<body>` shell — unless the
/// document was loaded under
/// [`Options::standalone(true)`](Options::standalone). To change the output mode
/// or another setting that concerns only rendering, use
/// [`convert_document_with`].
///
/// The renderer walks the document in block order, wrapping the HTML fragments
/// the parser has already produced (see the note on inline substitution below)
/// in Asciidoctor's block-level scaffolding. The traversal is described in
/// `src/renderer.rs` and in `ARCHITECTURE.md`.
///
/// # Inline substitution is the parser's job
///
/// `asciidoc-parser` parses each block's inline content (quotes, replacements,
/// macros, cross references, attribute references) into an inline AST and
/// exposes its built-in HTML fold — the work of its default
/// [`InlineRenderer`] — as the block's [`rendered_content`] and
/// [`title`]: each is already an Asciidoctor-compatible inline HTML fragment.
/// This crate does not re-implement inline formatting; it only assembles block
/// structure around those fragments.
///
/// # Coverage
///
/// Every kind of block that `asciidoc-parser` produces is rendered. If a later
/// version of it adds one that this crate does not know, the output has a
/// visible `<!-- asciidoc-html5: unsupported … -->` comment in its place.
///
/// # Files read while rendering
///
/// A *block* image's inline-embedded SVG (`image::…[opts=inline]`), a block
/// image or image-mode icon under `data-uri`, and an embedded custom stylesheet
/// are read from disk by this step. They are read under the safe mode and base
/// directory that the document was loaded with. A document loaded from a string
/// has no base directory unless its [`Options`] name one
/// ([`Options::base_dir`]) or the file the string came from
/// ([`Options::input_file`]). Without one, such an SVG falls back to its alt
/// text (a `<span class="alt">`), and a `data-uri` image embeds as an empty
/// data URI — the same results Asciidoctor produces when it cannot read the
/// file.
///
/// The images in inline content are read when the document is loaded instead.
///
/// To find out about files that can't be read, use
/// [`Options::render_warning_handler`].
///
/// [`InlineRenderer`]: asciidoc_parser::parser::InlineRenderer
/// [`rendered_content`]: asciidoc_parser::blocks::IsBlock::rendered_content
/// [`title`]: asciidoc_parser::blocks::IsBlock::title
#[must_use]
pub fn convert_document(document: &Document) -> String {
    render_with(document, &document.render_options(None))
}

/// Renders an already-parsed [`Document`] to HTML5, with the settings that
/// concern only rendering changed to those in `options`.
///
/// Those settings are the output mode ([`Options::standalone`]), the contents
/// of a custom stylesheet ([`Options::stylesheet_content`]),
/// [`Options::source_locations`] and [`Options::render_warning_handler`]. One
/// that `options` leaves unset keeps the
/// value the document was loaded with.
///
/// **Everything else in `options` is ignored**, because it took effect when the
/// document was loaded. In particular, the safe mode and base directory that
/// apply to files read while rendering are always those of the document. To
/// render under the options the document was loaded with, use
/// [`convert_document`].
///
/// If the output mode differs from the one the document was loaded with, the
/// page still has the default stylesheet and title, but the content of
/// `document` stays as it was parsed: `ifdef::embedded[]` sees the mode at load
/// time.
///
/// This does not emit the `copycss` companion file; for that, render with
/// [`convert_document_with_writer`].
///
/// # Examples
///
/// ```
/// use asciidoc_html5::{convert_document, convert_document_with, load, Options};
///
/// let doc = load("= Hello\n\nWorld.");
/// let body = convert_document(&doc);
/// let page = convert_document_with(&doc, &Options::new().standalone(true));
/// assert!(!body.contains("<html"));
/// assert!(page.contains("<html"));
/// ```
#[must_use]
pub fn convert_document_with(document: &Document, options: &Options) -> String {
    render_with(document, &document.render_options(Some(options)))
}

/// Renders an already-parsed [`Document`] like [`convert_document_with`], and
/// additionally emits the companion files the conversion calls for through
/// `writer` — the render step of [`convert_with_writer`] split out from its
/// parse step.
///
/// This lets a caller that has already [`load`]ed the [`Document`] render it
/// without parsing the source again. See [`convert_with_writer`] for what
/// `copycss` writes through `writer`. As in [`convert_document_with`], the safe
/// mode and base directory are those that the document was loaded with.
///
/// # Errors
///
/// Returns an [`Error::WriteAsset`] if `writer` fails to write a companion
/// file.
pub fn convert_document_with_writer(
    document: &Document,
    options: &Options,
    writer: &mut (impl AssetWriter + ?Sized),
) -> Result<String, Error> {
    render_with_writer(document, Some(options), writer)
}

/// Renders `document` under its own options, changed by `overrides`, and emits
/// the companion files through `writer`.
fn render_with_writer(
    document: &Document,
    overrides: Option<&Options>,
    writer: &mut (impl AssetWriter + ?Sized),
) -> Result<String, Error> {
    let options = document.render_options(overrides);
    let header = document.header_state(&options);
    let files = options.file_reader(options.warning_log());
    let html = render(document, &header, &options, &files);

    // Embedded output emits no stylesheet, so there is nothing to copy
    // alongside it — matching Asciidoctor, which skips the `copycss` copy
    // for embeddable output. Only a standalone document can reference a
    // copied stylesheet.
    if options.is_standalone() {
        emit_stylesheet_copy(&header, &options, &files, writer)?;
    }

    Ok(html)
}

/// Generates the HTML table of contents (the *outline*) for `document`.
///
/// This is the standalone TOC generator: give it a [`Document`] you have
/// already [`load`]ed and it returns the nested `<ul class="sectlevel1">…</ul>`
/// list of section links on its own — not a full document — so you can build a
/// table of contents to embed in a page template. The returned `String` is
/// empty when the document has no sections (there is then no TOC to build). The
/// depth follows the document's own `toclevels` attribute (default `2`); to
/// override it — or the `sectnumlevels` used for numbered sections — pass
/// [`OutlineOptions`] to [`convert_outline_with`].
///
/// Each section becomes a `<li><a href="#id">title</a></li>`, and a section
/// with subsections within the depth nests a child `<ul class="sectlevelN">`
/// before its closing `</li>`. Discrete (floating) headings are not sections
/// and do not appear. The markup matches Asciidoctor's default `html5` backend
/// exactly.
///
/// # Examples
///
/// ```
/// let doc = asciidoc_html5::load("= Doc\n\n== One\n\n== Two");
/// let toc = asciidoc_html5::convert_outline(&doc);
/// assert!(toc.starts_with("<ul class=\"sectlevel1\">"));
/// ```
#[must_use]
pub fn convert_outline(document: &Document) -> String {
    outline::render_outline(document, &OutlineOptions::default())
}

/// Generates the HTML TOC for `document` under `options` — the
/// [`OutlineOptions`]-aware counterpart to [`convert_outline`].
///
/// `options` overrides the depth (`toclevels`) and the numbered-section depth
/// (`sectnumlevels`) that [`convert_outline`] takes from the document's
/// attributes; any option left unset falls back to the document's own value.
/// See [`convert_outline`] for the shape of the returned list.
///
/// # Examples
///
/// ```
/// use asciidoc_html5::OutlineOptions;
///
/// let doc = asciidoc_html5::load("= Doc\n\n== One\n\n=== Nested\n\n== Two");
///
/// // Limit the TOC to top-level sections; the nested section is dropped.
/// let toc = asciidoc_html5::convert_outline_with(&doc, &OutlineOptions::new().toclevels(1));
/// assert!(!toc.contains("sectlevel2"));
/// ```
#[must_use]
pub fn convert_outline_with(document: &Document, options: &OutlineOptions) -> String {
    outline::render_outline(document, options)
}

#[cfg(test)]
mod writer_tests {
    use std::{
        io,
        path::{Path, PathBuf},
    };

    use crate::{
        asset_writer::RecordingAssetWriter, convert_file_with_writer, convert_with,
        convert_with_writer, Asset, AssetKind, AssetWriter, Options, ReferenceTime, SafeMode,
    };

    /// An [`AssetWriter`] whose every write fails, so a test can check that a
    /// companion-file I/O error is propagated by the `_with_writer` entry
    /// points.
    struct FailingAssetWriter;

    impl AssetWriter for FailingAssetWriter {
        fn write_asset(&mut self, _asset: &Asset<'_>) -> io::Result<()> {
            Err(io::Error::other("asset write failed"))
        }
    }

    // The HTML `convert_with_writer` returns is identical to `convert_with`'s —
    // `copycss` is a side effect that never changes the document — and the
    // default stylesheet is offered to the writer as `asciidoctor.css`.
    #[test]
    fn writer_copies_the_default_stylesheet_without_changing_the_html() {
        let source = "= Doc\n\nBody.";

        // A copied stylesheet accompanies a standalone document (the string API
        // is embedded by default, which emits no stylesheet to copy). The
        // pinned reference time keeps the footer's "Last updated" line the same
        // across the two conversions compared below.
        let options = Options::new()
            .standalone(true)
            .safe_mode(SafeMode::Safe)
            .reference_time(ReferenceTime::from_unix_timestamp(0))
            .set_attribute("linkcss");

        let mut writer = RecordingAssetWriter::default();
        let html = convert_with_writer(source, &options, &mut writer).expect("convert");

        assert_eq!(html, convert_with(source, &options));
        assert_eq!(writer.written.len(), 1);
        let (path, content) = &writer.written[0];
        assert_eq!(path, &PathBuf::from("asciidoctor.css"));
        assert!(content.starts_with(b"/*"));

        // Asciidoctor `rstrip`s the stylesheet, so the copied `asciidoctor.css`
        // ends without a trailing newline; the written bytes must match.
        assert!(!content.ends_with(b"\n"));
    }

    // A server-side highlighter (`coderay`) draws no companion stylesheet: with
    // `linkcss` and a source block, the writer still receives only the primary
    // stylesheet. Asciidoctor would also copy `coderay-asciidoctor.css`, but
    // server-side syntax highlighting is not supported here.
    #[test]
    fn writer_copies_only_the_primary_stylesheet_with_a_server_side_highlighter() {
        let source = "= Doc\n\n[source,ruby]\n----\nputs 1\n----";
        let options = Options::new()
            .standalone(true)
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss")
            .attribute("source-highlighter", "coderay");

        let mut writer = RecordingAssetWriter::default();
        convert_with_writer(source, &options, &mut writer).expect("convert");

        let names: Vec<&str> = writer
            .written
            .iter()
            .filter_map(|(p, _)| p.to_str())
            .collect();
        assert_eq!(names, ["asciidoctor.css"]);
    }

    // A write error on the primary stylesheet copy is propagated by the
    // `_with_writer` entry point rather than swallowed.
    #[test]
    fn a_write_error_on_the_primary_stylesheet_propagates() {
        let options = Options::new()
            .standalone(true)
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss");

        let mut writer = FailingAssetWriter;
        let err = convert_with_writer("= Doc\n\nBody.", &options, &mut writer)
            .expect_err("the failing writer aborts the conversion");
        assert_eq!(err.io_error().kind(), io::ErrorKind::Other);
    }

    // With no `linkcss` (the stylesheet is embedded), the writer is never
    // called.
    #[test]
    fn writer_is_untouched_when_the_stylesheet_is_embedded() {
        let mut writer = RecordingAssetWriter::default();
        let options = Options::new().safe_mode(SafeMode::Safe);
        convert_with_writer("= Doc\n\nBody.", &options, &mut writer).expect("convert");
        assert!(writer.written.is_empty());
    }

    // `convert_file_with_writer` anchors the custom stylesheet read at the
    // input file's own directory, so a linked custom stylesheet is copied
    // to its web path with the on-disk contents.
    #[test]
    fn file_writer_copies_a_custom_stylesheet_from_the_input_directory() {
        let dir = std::env::temp_dir().join(format!("adoc-lib-copycss-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(dir.join("main.adoc"), "= Doc\n\nBody.").expect("write adoc");
        std::fs::write(dir.join("theme.css"), "body { color: teal; }").expect("write css");

        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss")
            .attribute("stylesdir", "css")
            .attribute("stylesheet", "theme.css");

        let mut writer = RecordingAssetWriter::default();
        convert_file_with_writer(dir.join("main.adoc"), &options, &mut writer).expect("convert");

        assert_eq!(writer.written.len(), 1);
        let (path, content) = &writer.written[0];
        assert_eq!(path.to_string_lossy().replace('\\', "/"), "css/theme.css");
        assert_eq!(content, b"body { color: teal; }");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // A writer chosen at run time is a trait object. It learns what each file
    // is for.
    #[test]
    fn writer_can_be_a_trait_object() {
        #[derive(Default)]
        struct Kinds(Vec<AssetKind>);

        impl AssetWriter for Kinds {
            fn write_asset(&mut self, asset: &Asset<'_>) -> io::Result<()> {
                self.0.push(asset.kind());
                Ok(())
            }
        }

        let options = Options::new()
            .standalone(true)
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss");
        let mut kinds = Kinds::default();
        let writer: &mut dyn AssetWriter = &mut kinds;
        convert_with_writer("= Doc", &options, writer).expect("convert");
        assert_eq!(kinds.0, [AssetKind::Stylesheet]);
    }

    // A destination outside the output directory reaches only a writer that
    // accepts one, so an existing `AssetWriter` never sees such a path.
    #[test]
    fn writer_receives_outside_paths_only_when_it_accepts_them() {
        struct AcceptingWriter(RecordingAssetWriter);

        impl AssetWriter for AcceptingWriter {
            fn write_asset(&mut self, asset: &Asset<'_>) -> std::io::Result<()> {
                self.0.write_asset(asset)
            }

            fn accepts_outside_paths(&self) -> bool {
                true
            }
        }

        let options = Options::new()
            .safe_mode(SafeMode::Unsafe)
            .standalone(true)
            .set_attribute("linkcss")
            .attribute("stylesdir", "../up");

        let mut writer = RecordingAssetWriter::default();
        convert_with_writer("= Doc", &options, &mut writer).expect("convert");
        assert!(writer.written.is_empty());

        let mut writer = AcceptingWriter(writer);
        convert_with_writer("= Doc", &options, &mut writer).expect("convert");
        assert_eq!(writer.0.written.len(), 1);
        assert_eq!(writer.0.written[0].0, Path::new("../up/asciidoctor.css"));

        // The writer's consent does not override the safe mode.
        writer.0.written.clear();
        let options = options.safe_mode(SafeMode::Safe);
        convert_with_writer("= Doc", &options, &mut writer).expect("convert");
        assert!(writer.0.written.is_empty());
    }

    // An absolute `stylesheet` is embedded from where it is, rather than being
    // joined to `stylesdir`.
    #[test]
    fn embeds_a_stylesheet_given_as_an_absolute_path() {
        let dir = std::env::temp_dir().join(format!("adoc-lib-abscss-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(dir.join("main.adoc"), "= Doc\n\nBody.").expect("write adoc");
        let sheet = dir.join("theme.css");
        std::fs::write(&sheet, "body { color: teal; }").expect("write css");

        for mode in [SafeMode::Unsafe, SafeMode::Safe, SafeMode::Server] {
            let options = Options::new()
                .safe_mode(mode)
                .attribute("stylesdir", "css")
                .attribute("stylesheet", sheet.to_string_lossy());
            let html = crate::convert_file_with(dir.join("main.adoc"), &options).expect("convert");
            assert!(html.contains("body { color: teal; }"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // `convert_file_with_writer` honors the `copycss=<path>` read-from override
    // (Asciidoctor's copy/link split): the bytes are read from the `copycss`
    // path, but the copy is written to — and the HTML links — the `stylesheet`
    // web path. This is the API-surface counterpart to the `adoc` copy/link
    // split the CLI crate verifies and the `stylesheet_copy` unit test
    // resolves.
    #[test]
    fn file_writer_honors_the_copycss_read_from_override() {
        let dir =
            std::env::temp_dir().join(format!("adoc-lib-copycss-split-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("vendor")).expect("create dirs");
        std::fs::write(dir.join("main.adoc"), "= Doc\n\nBody.").expect("write adoc");
        std::fs::write(dir.join("vendor/theme.css"), "body { color: maroon; }").expect("write css");

        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss")
            .attribute("copycss", "vendor/theme.css")
            .attribute("stylesheet", "published.css");

        let mut writer = RecordingAssetWriter::default();
        let html = convert_file_with_writer(dir.join("main.adoc"), &options, &mut writer)
            .expect("convert");

        // The HTML links the stylesheet at its own web path, not the copycss
        // one.
        assert!(html.contains(r#"<link rel="stylesheet" href="./published.css">"#));

        // The copy is written to that same web path, but its bytes come from
        // the copycss read-from path.
        assert_eq!(writer.written.len(), 1);
        let (path, content) = &writer.written[0];
        assert_eq!(path.to_string_lossy().replace('\\', "/"), "published.css");
        assert_eq!(content, b"body { color: maroon; }");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod load_tests {
    use asciidoc_parser::{blocks::FindBlocks as _, document::InterpretedValue};

    use crate::{
        convert, convert_document, convert_with, load, load_deferred, load_deferred_with,
        load_file, load_file_deferred, load_file_deferred_with, load_file_with, load_with, Options,
        SafeMode,
    };

    // `load` returns the parsed document, and rendering it with
    // `convert_document` reproduces `convert` — the load and convert steps
    // split apart and reassembled match the combined path.
    #[test]
    fn load_then_convert_document_matches_convert() {
        let source = "= Hello\n\nWorld.";

        let doc = load(source);
        assert_eq!(doc.doctitle(), Some("Hello"));
        assert!(doc.child_blocks().next().is_some());

        assert_eq!(convert_document(&doc), convert(source));
    }

    // `load_with` applies the `Options` at parse time: an externally-supplied
    // attribute lands in the document model, and rendering the loaded document
    // matches `convert_with` for the same options.
    #[test]
    fn load_with_applies_options_at_parse_time() {
        let source = "= Doc\n\nBody.";
        let opts = Options::new()
            .safe_mode(SafeMode::Server)
            .attribute("author", "Ada Lovelace");

        let doc = load_with(source, &opts);
        assert_eq!(
            doc.attribute_value("author"),
            InterpretedValue::Value("Ada Lovelace".to_string())
        );

        // The separately loaded-and-rendered path equals the combined one.
        assert_eq!(convert_document(&doc), convert_with(source, &opts));
    }

    // `load_file` reads and parses a file into an owned document, the
    // file-based counterpart to `load`.
    #[test]
    fn load_file_reads_and_parses() {
        let source = "= From File\n\nBody.";
        let path = std::env::temp_dir().join(format!(
            "asciidoc-html5-load-file-{}.adoc",
            std::process::id()
        ));
        std::fs::write(&path, source).expect("write temp input");

        let doc = load_file(&path).expect("load_file reads and parses");
        let _ = std::fs::remove_file(&path);

        assert_eq!(doc.doctitle(), Some("From File"));
    }

    // `load_file_with` records the file as the primary document, so a relative
    // top-level `include::` resolves against the file's own directory — the
    // same anchoring `convert_file_with` performs.
    #[test]
    fn load_file_with_anchors_includes_at_the_file_directory() {
        let dir = std::env::temp_dir().join(format!("adoc-load-file-inc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(dir.join("main.adoc"), "= Doc\n\ninclude::part.adoc[]\n")
            .expect("write main");
        std::fs::write(dir.join("part.adoc"), "Included body.\n").expect("write part");

        let doc = load_file_with(
            dir.join("main.adoc"),
            &Options::new().safe_mode(SafeMode::Safe),
        )
        .expect("load_file_with reads and parses");

        // The include resolved, so the rendered document carries the included
        // text.
        assert!(convert_document(&doc).contains("Included body."));

        let _ = std::fs::remove_dir_all(&dir);
    }

    // An include file over what `max-include-size` still allows is refused
    // without being read. The file here is not valid UTF-8, so reading it would
    // give a different warning. A directive that asks for only part of a file
    // needs it read, whatever its size.
    #[test]
    fn an_oversized_include_is_refused_without_being_read() {
        use asciidoc_parser::warnings::{WarningKind, WarningSeverity};

        let dir = std::env::temp_dir().join(format!("adoc-inc-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(dir.join("fits.adoc"), "12345678").expect("write fits");
        std::fs::write(dir.join("big.adoc"), b"\xff23456789abc").expect("write big");
        std::fs::write(dir.join("bom.adoc"), "\u{feff}12345678").expect("write bom");
        std::fs::write(dir.join("bom-big.adoc"), "\u{feff}123456789").expect("write bom-big");
        std::fs::write(dir.join("lines.adoc"), "one\ntwo\nthree\n").expect("write lines");

        let load = |input: &str| {
            let options = Options::new()
                .safe_mode(SafeMode::Safe)
                .base_dir(&dir)
                .attribute("max-include-size", "8");
            load_with(input, &options)
        };

        // The directive stays in the text, which a debug message also points
        // out.
        let warnings_of = |doc: &crate::Document| -> Vec<_> {
            doc.warnings()
                .filter(|w| w.severity >= WarningSeverity::Warning)
                .map(|w| w.kind.clone())
                .collect()
        };

        let doc = load("include::fits.adoc[]\n");
        assert_eq!(doc.warnings().count(), 0);
        assert!(convert_document(&doc).contains("12345678"));

        // A byte-order mark is removed, so it doesn't count.
        let doc = load("include::bom.adoc[]\n");
        assert_eq!(doc.warnings().count(), 0);
        assert!(convert_document(&doc).contains("12345678"));

        let doc = load("include::bom-big.adoc[]\n");
        let warnings = warnings_of(&doc);
        assert!(matches!(
            warnings[..],
            [WarningKind::MaxIncludeSizeExceeded { limit: 8, .. }]
        ));

        let doc = load("include::big.adoc[]\n");
        let warnings = warnings_of(&doc);
        assert!(matches!(
            warnings[..],
            [WarningKind::MaxIncludeSizeExceeded { limit: 8, .. }]
        ));

        // The first include leaves too little for the second.
        let doc = load("include::fits.adoc[]\n\ninclude::fits.adoc[]\n");
        let warnings = warnings_of(&doc);
        assert!(matches!(
            warnings[..],
            [WarningKind::MaxIncludeSizeExceeded { limit: 8, .. }]
        ));

        let doc = load("include::lines.adoc[lines=2]\n");
        assert_eq!(doc.warnings().count(), 0);
        assert!(convert_document(&doc).contains("two"));

        // With no limit, a file of any size is read.
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .base_dir(&dir)
            .unset_attribute("max-include-size");
        let doc = load_with("include::lines.adoc[]\n", &options);
        assert_eq!(doc.warnings().count(), 0);
        assert!(convert_document(&doc).contains("three"));

        // A directory is still "not found", even if its size is over the limit.
        std::fs::create_dir_all(dir.join("folder.adoc")).expect("create folder");
        let doc = load("include::folder.adoc[]\n");
        assert!(doc
            .warnings()
            .any(|w| matches!(w.kind, WarningKind::IncludeFileNotFound { .. })));

        let _ = std::fs::remove_dir_all(&dir);
    }

    // A *block* image's inline SVG (`image::…[opts=inline]`) is read at render
    // time, so it needs a base directory. A document loaded from a file has
    // that of the file. One loaded from a string has none unless its options
    // give one, so the image degrades to its alt text.
    #[test]
    fn block_inline_svg_embedding_needs_a_base_directory() {
        let dir = std::env::temp_dir().join(format!("adoc-load-svg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(
            dir.join("sample.svg"),
            "<svg viewBox=\"0 0 4 4\"><circle/></svg>\n",
        )
        .expect("write svg");
        std::fs::write(
            dir.join("main.adoc"),
            "= Doc\n\nimage::sample.svg[Diagram,opts=inline]\n",
        )
        .expect("write main");

        let main = dir.join("main.adoc");
        let opts = Options::new().safe_mode(SafeMode::Unsafe);
        let doc = load_file_with(&main, &opts).expect("load_file_with reads and parses");

        let html = convert_document(&doc);
        assert!(
            html.contains("<svg viewBox=\"0 0 4 4\"><circle/></svg>"),
            "{html}"
        );

        let source = std::fs::read_to_string(&main).expect("read main");
        let html = convert_document(&load_with(&source, &opts));
        assert!(
            html.contains("<span class=\"alt\">Diagram</span>"),
            "{html}"
        );
        assert!(!html.contains("<svg"), "{html}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // `load_file_with` populates the input-file attribute family on the loaded
    // document — `docfile`, `docdir`, `docname`, `docfilesuffix` — the way
    // Asciidoctor's `load_file` does, honoring the safe mode. This is the
    // load-path counterpart to the `Options` unit tests for the same
    // intrinsics: the attributes are observable directly on the returned
    // `Document`.
    #[test]
    fn load_file_with_populates_the_input_file_attributes() {
        let dir = std::env::temp_dir().join(format!("adoc-load-file-attrs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let file = dir.join("guide.adoc");
        std::fs::write(&file, "= Doc\n\nBody.").expect("write file");

        // Below `Server`, `docfile`/`docdir` are the absolute path and
        // directory, matching Asciidoctor's `load_file` under `safe:
        // :safe`.
        let doc = load_file_with(&file, &Options::new().safe_mode(SafeMode::Safe))
            .expect("load_file_with");
        assert_eq!(
            doc.attribute_value("docfile"),
            InterpretedValue::Value(file.to_string_lossy().into_owned())
        );
        assert_eq!(
            doc.attribute_value("docdir"),
            InterpretedValue::Value(dir.to_string_lossy().into_owned())
        );
        assert_eq!(
            doc.attribute_value("docname"),
            InterpretedValue::Value("guide".to_string())
        );
        assert_eq!(
            doc.attribute_value("docfilesuffix"),
            InterpretedValue::Value(".adoc".to_string())
        );

        // `Server` and above conceal the host location: `docfile` is trimmed to
        // its basename and `docdir` is emptied, while `docname`/`docfilesuffix`
        // (which expose no more than the basename) are unchanged.
        let concealed = load_file_with(&file, &Options::new().safe_mode(SafeMode::Server))
            .expect("load_file_with");
        assert_eq!(
            concealed.attribute_value("docfile"),
            InterpretedValue::Value("guide.adoc".to_string())
        );
        assert_eq!(
            concealed.attribute_value("docdir"),
            InterpretedValue::Value(String::new())
        );
        assert_eq!(
            concealed.attribute_value("docfilesuffix"),
            InterpretedValue::Value(".adoc".to_string())
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // A string `load` names no file, so `docfile` is never set — matching
    // Asciidoctor, whose string and IO inputs carry no `docfile`.
    #[test]
    fn load_of_a_string_has_no_docfile() {
        let doc = load("= Doc\n\nBody.");
        assert!(!matches!(
            &*doc.attribute_value("docfile"),
            InterpretedValue::Value(_)
        ));
    }

    // `load_deferred` applies `Options` exactly like `load_with` — the same
    // document attributes land in the parsed document — differing only in
    // leaving cross-references unresolved.
    #[test]
    fn load_deferred_applies_options_like_load_with() {
        let source = "= Doc\n\nBody.";
        let opts = Options::new()
            .safe_mode(SafeMode::Server)
            .attribute("author", "Ada Lovelace");

        let doc = load_deferred_with(source, &opts);
        assert_eq!(
            doc.attribute_value("author"),
            InterpretedValue::Value("Ada Lovelace".to_string())
        );
        assert_eq!(doc.doctitle(), load_with(source, &opts).doctitle());
    }

    // A same-document cross-reference is left unresolved by `load_deferred`.
    // Resolving it back against the document's own catalog with the default
    // `CatalogResolver` reproduces
    // `load`'s auto-resolved output. This is the equivalence the deferred
    // path promises: `load_deferred` + default-resolver `resolve_references`
    // equals `load`.
    #[test]
    fn load_deferred_plus_default_resolver_matches_load() {
        use asciidoc_parser::parser::{CatalogResolver, HtmlInlineRenderer};

        let source = "[#target]\n== Section\n\nSee <<target>>.";

        let mut deferred_doc = load_deferred(source);
        let catalog = deferred_doc.catalog().clone();
        let resolver = CatalogResolver::new(&catalog);
        deferred_doc.resolve_references(&resolver, &HtmlInlineRenderer::new());

        assert_eq!(
            convert_document(&deferred_doc),
            convert_document(&load(source))
        );
    }

    // The file forms of `load_deferred` anchor includes at the file, and leave
    // its cross-references for the caller to resolve.
    #[test]
    fn load_file_deferred_leaves_references_unresolved() {
        use asciidoc_parser::parser::{CatalogResolver, HtmlInlineRenderer};

        let dir = std::env::temp_dir().join(format!("adoc-load-deferred-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let main = dir.join("main.adoc");
        std::fs::write(&main, "See <<target>>.\n\ninclude::part.adoc[]\n").expect("write main");
        std::fs::write(dir.join("part.adoc"), "[#target]\n== Section\n").expect("write part");

        let options = Options::new().safe_mode(SafeMode::Safe);
        let mut doc = load_file_deferred_with(&main, &options).expect("load");
        let resolved = load_file_with(&main, &options).expect("load");
        assert_eq!(
            load_file_deferred(&main).expect("load").doctitle(),
            doc.doctitle()
        );
        let _ = std::fs::remove_dir_all(&dir);

        let expected = convert_document(&resolved);
        assert!(expected.contains("<a href=\"#target\">Section</a>"));
        assert_ne!(convert_document(&doc), expected);

        let catalog = doc.catalog().clone();
        let warnings =
            doc.resolve_references(&CatalogResolver::new(&catalog), &HtmlInlineRenderer::new());
        assert!(warnings.is_empty());
        assert_eq!(convert_document(&doc), expected);
    }

    // Resolving a cross-reference re-renders the whole content it appears in
    // (a *refold* of the inline tree), and that refold consults the file
    // handlers the parse was configured with. Since asciidoc-parser 0.32 the
    // `Document` retains those handlers itself, so `resolve_references` takes
    // no `Parser`. A paragraph mixing an inline `opts=inline` SVG image with a
    // cross-reference exercises exactly that: resolving the reference forces
    // the paragraph to refold, and only the SVG handler `Options::apply`
    // installed for the parse reproduces the embedded `<svg>`. That holds under
    // `data-uri` too, where the image handler must not hide the file's path
    // from the SVG handler (#472).
    #[test]
    fn load_deferred_resolution_reembeds_svg_through_the_retained_handler() {
        use asciidoc_parser::parser::{CatalogResolver, HtmlInlineRenderer};

        let dir =
            std::env::temp_dir().join(format!("adoc-load-deferred-svg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let svg = "<svg viewBox=\"0 0 4 4\"><circle/></svg>";
        std::fs::write(dir.join("sample.svg"), svg).expect("write svg");
        let main = dir.join("main.adoc");
        let source =
            "[#target]\n== Section\n\nimage:sample.svg[Diagram,opts=inline] see <<target>>.\n";
        std::fs::write(&main, source).expect("write main");

        let opts = Options::new().safe_mode(SafeMode::Unsafe).input_file(&main);

        for opts in [opts.clone(), opts.set_attribute("data-uri")] {
            let mut doc = load_deferred_with(source, &opts);
            let catalog = doc.catalog().clone();
            let resolver = CatalogResolver::new(&catalog);
            doc.resolve_references(&resolver, &HtmlInlineRenderer::new());
            let html = convert_document(&doc);
            assert!(html.contains(svg), "{html}");
            assert!(html.contains("<a href=\"#target\">Section</a>"), "{html}");
            assert_eq!(html, crate::convert_with(source, &opts));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
