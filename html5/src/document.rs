//! A parsed document together with the options it was parsed under.

use std::{borrow::Cow, ops::Deref, sync::Arc};

use asciidoc_parser::parser::{InlineRenderer, ReferenceResolver, ReferenceWarning};

use crate::{
    attributes::HeaderState,
    image_target_resolver::ImageTargetRenderer,
    render_warning::{RenderWarning, WarningLog},
    Options,
};

/// A parsed document, ready to inspect and to render.
///
/// The `load` functions, such as [`load`](crate::load), return one, and
/// [`convert_document`](crate::convert_document) renders it. It dereferences to
/// the [`asciidoc_parser::Document`] it holds, so all of that type's methods
/// for reading a document (its title, attributes, blocks, warnings and so on)
/// are available on this one. (A generic function that wants a block or a
/// document, such as one over [`IsBlock`], needs an explicit `&*document`.)
///
/// It also keeps the [`Options`] it was loaded with. Rendering reads images and
/// stylesheets from disk, and takes the safe mode and the base directory for
/// that from the document, so a document can't be rendered under a laxer safe
/// mode than it was parsed under. A relative base directory or input file is
/// resolved against the current directory when the document is loaded.
///
/// [`IsBlock`]: asciidoc_parser::blocks::IsBlock
///
/// # Documents from your own parser
///
/// To render a document that you parsed with your own
/// [`Parser`](crate::Parser), convert it with [`From`]. Such a document has the
/// safe mode that its parser was given, but no base directory, so images and
/// stylesheets that would be read while rendering are not. It also lacks
/// everything that this crate sets up for a parse, including what it locks
/// against the document in the stricter safe modes. Prefer the `load` functions
/// unless you need a parser setting that [`Options`] does not cover.
///
/// ```
/// use asciidoc_html5::{convert_document, Document, Parser};
///
/// let parsed = Parser::default().parse("Hello, *world*.");
/// let html = convert_document(&Document::from(parsed));
/// assert!(html.contains("<strong>world</strong>"));
/// ```
#[derive(Debug)]
#[must_use]
pub struct Document {
    parsed: asciidoc_parser::Document,

    /// The options that `parsed` was loaded with.
    options: Options,

    /// The problems with files that the parser read to render inline content.
    load_warnings: Arc<WarningLog>,

    /// Whether `options` only stand in for unknown ones.
    assumed: bool,
}

impl Document {
    /// Pairs `parsed` with the `options` it was loaded with, and the log that
    /// its parser reports to.
    pub(crate) fn new(
        parsed: asciidoc_parser::Document,
        options: Options,
        load_warnings: Arc<WarningLog>,
    ) -> Self {
        Self {
            parsed,
            options,
            load_warnings,
            assumed: false,
        }
    }

    /// Resolves the cross-references that
    /// [`load_deferred`](crate::load_deferred) left unresolved, and returns a
    /// warning for each one that `resolver` does not know.
    ///
    /// This may be repeated, for example to render the document for more than
    /// one target. See
    /// [`asciidoc_parser::Document::resolve_references`].
    ///
    /// If the document was loaded with an
    /// [`Options::image_target_resolver`](crate::Options::image_target_resolver),
    /// `renderer` need not know about it. For an image that the resolver knows,
    /// `renderer` is given a stand-in for the target, which is replaced by the
    /// URL in what it writes.
    pub fn resolve_references(
        &mut self,
        resolver: &dyn ReferenceResolver,
        renderer: &dyn InlineRenderer,
    ) -> Vec<ReferenceWarning> {
        match self.options.image_targets() {
            Some(image_targets) => {
                let renderer = ImageTargetRenderer {
                    resolver: image_targets.clone(),
                    inner: renderer,
                };
                self.parsed.resolve_references(resolver, &renderer)
            }
            None => self.parsed.resolve_references(resolver, renderer),
        }
    }

    /// The problems found in the files that loading the document has read.
    pub(crate) fn load_warnings(&self) -> Vec<RenderWarning> {
        self.load_warnings.warnings()
    }

    /// The options to render this document under when the caller asks for
    /// `overrides`: its own, except for the settings that concern only
    /// rendering.
    pub(crate) fn render_options(&self, overrides: Option<&Options>) -> Cow<'_, Options> {
        match overrides {
            Some(overrides) => Cow::Owned(self.options.with_render_settings_of(overrides)),
            None => Cow::Borrowed(&self.options),
        }
    }

    /// The state at the end of the header, for rendering under `options` from
    /// [`render_options`](Self::render_options).
    pub(crate) fn header_state<'a>(&'a self, options: &'a Options) -> HeaderState<'a> {
        if self.assumed {
            HeaderState::without_options(&self.parsed, options)
        } else {
            HeaderState::new(&self.parsed, options)
        }
    }
}

impl Deref for Document {
    type Target = asciidoc_parser::Document;

    fn deref(&self) -> &Self::Target {
        &self.parsed
    }
}

impl From<asciidoc_parser::Document> for Document {
    fn from(parsed: asciidoc_parser::Document) -> Self {
        let options = Options::for_document(&parsed);
        Self {
            parsed,
            options,
            load_warnings: Arc::default(),
            assumed: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::{
        convert_document, convert_document_with, convert_document_with_writer, convert_file_with,
        convert_with, load_file_with, load_with, Document, Options, Parser, SafeMode,
    };

    const SOURCE: &str = "\
= Doc
:data-uri:

image::../secret.svg[opts=inline]

image::../secret.png[]

image::inside.svg[opts=inline]
";

    /// Creates a directory with a file on each side of the base directory
    /// `sub`, and returns it.
    fn tree(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("adoc-document-{name}-{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).expect("create dirs");
        std::fs::write(dir.join("secret.svg"), "<svg><!--outside--></svg>").expect("write");
        std::fs::write(dir.join("secret.png"), "SECRET").expect("write");
        std::fs::write(sub.join("inside.svg"), "<svg><!--inside--></svg>").expect("write");
        std::fs::write(sub.join("main.adoc"), SOURCE).expect("write");
        dir
    }

    // The safe mode and base directory come from the load step, whatever the
    // render step is given.
    #[test]
    fn renders_under_the_safe_mode_and_base_directory_it_was_loaded_with() {
        let dir = tree("jail");
        let sub = dir.join("sub");
        let safe = Options::new().base_dir(&sub).safe_mode(SafeMode::Safe);
        let laxer = Options::new().base_dir(&dir).safe_mode(SafeMode::Unsafe);

        let document = load_with(SOURCE, &safe);
        let html = convert_document(&document);
        assert!(html.contains("<!--inside-->"), "{html}");
        assert!(!html.contains("<!--outside-->"), "{html}");
        assert!(!html.contains("U0VDUkVU"), "{html}");
        assert_eq!(convert_document_with(&document, &laxer), html);

        // Nor does a stricter mode at the render step take anything away.
        let document = load_with(SOURCE, &laxer.clone().base_dir(&sub));
        let html = convert_document(&document);
        assert!(html.contains("<!--outside-->"), "{html}");
        assert!(html.contains("U0VDUkVU"), "{html}");
        assert_eq!(convert_document_with(&document, &Options::new()), html);

        let _ = std::fs::remove_dir_all(&dir);
    }

    // The stylesheet copy follows the mode of the load step too.
    #[test]
    fn copies_a_stylesheet_under_the_safe_mode_it_was_loaded_with() {
        use crate::asset_writer::RecordingAssetWriter;

        let linked = Options::new().standalone(true).set_attribute("linkcss");
        let copies = |loaded: SafeMode, rendered: SafeMode| {
            let document = load_with("= Doc", &linked.clone().safe_mode(loaded));
            let mut writer = RecordingAssetWriter::default();
            let options = Options::new().safe_mode(rendered);
            convert_document_with_writer(&document, &options, &mut writer).expect("convert");
            writer.written.len()
        };

        assert_eq!(copies(SafeMode::Safe, SafeMode::Secure), 1);
        assert_eq!(copies(SafeMode::Secure, SafeMode::Unsafe), 0);
    }

    // Loading and rendering a file gives what converting it does, once the
    // output mode is the same.
    #[test]
    fn loading_and_rendering_a_file_matches_converting_it() {
        let dir = tree("file");
        let main = dir.join("sub/main.adoc");

        for standalone in [false, true] {
            let options = Options::new()
                .safe_mode(SafeMode::Safe)
                .source_locations(true)
                .standalone(standalone);
            let document = load_file_with(&main, &options).expect("load");
            let converted = convert_file_with(&main, &options).expect("convert");
            assert!(converted.contains("<!--inside-->"));
            assert_eq!(convert_document(&document), converted);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    // The settings that concern only rendering can be changed for one render.
    // One that is not given keeps its value from the load step.
    #[test]
    fn render_settings_can_be_overridden() {
        let source = "= Doc\n:stylesheet: my.css\n\nBody.";
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .standalone(true)
            .stylesheet_content("p { color: red }")
            .source_locations(true);
        let document = load_with(source, &options);

        let html = convert_document(&document);
        assert_eq!(html, convert_with(source, &options));
        assert_eq!(convert_document_with(&document, &Options::new()), html);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("color: red"));
        assert!(html.contains("data-source-line"));

        let overrides = Options::new()
            .stylesheet_content("p { color: blue }")
            .source_locations(false);
        let html = convert_document_with(&document, &overrides);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("color: blue"));
        assert!(!html.contains("data-source-line"));

        let html = convert_document_with(&document, &Options::new().standalone(false));
        assert!(html.starts_with("<div"), "{html}");
    }

    // A document from the caller's own parser renders under that parser's safe
    // mode, and without a base directory.
    #[test]
    fn renders_a_document_from_another_parser() {
        let dir = tree("parser");
        let parsed = Parser::default()
            .with_safe_mode(SafeMode::Safe)
            .parse(SOURCE);
        let document = Document::from(parsed);
        let options = Options::new()
            .base_dir(dir.join("sub"))
            .safe_mode(SafeMode::Unsafe);

        let html = convert_document_with(&document, &options);
        assert!(!html.contains("<svg"), "{html}");
        assert_eq!(convert_document(&document), html);

        let _ = std::fs::remove_dir_all(&dir);
    }

    // A document can be loaded on one thread and rendered on another.
    #[test]
    fn is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<Document>();
        check::<Options>();
    }
}
