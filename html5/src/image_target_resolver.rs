//! Mapping of image targets to URLs through a caller's
//! [`ImageTargetResolver`].
//!
//! * Block images are rendered by this crate's own renderer, which asks the
//!   resolver itself.
//! * Inline images (`image:…[]`) are rendered by `asciidoc-parser`, which
//!   offers no such seam except its [`InlineRenderer`]. This module supplies
//!   one, [`ImageTargetRenderer`], that wraps another.

use std::{
    borrow::Cow,
    fmt::Debug,
    sync::{Arc, LazyLock},
};

use asciidoc_parser::{
    attributes::Attrlist,
    blocks::{Block, FindBlocks, IsBlock, MediaBlock},
    inlines::{Anchor, Callout, Footnote, Image, IndexTerm, InlineNode, Ref, Stem, Styled, Ui},
    parser::{
        CharacterReplacementType, InlineRenderer, RenderContext, SpecialCharacter, XrefRenderParams,
    },
    Parser, SafeMode,
};

use crate::{html::escape_quote, renderer::looks_like_uri};

/// Maps the targets of images to the URLs to write for them.
///
/// Install one with
/// [`Options::image_target_resolver`](crate::Options::image_target_resolver),
/// for example to resolve the resource IDs of an Antora-style site
/// (`image::api:pic.png[]`) through its content catalog.
///
/// Both methods are given the target with its attribute references resolved,
/// and without `imagesdir`. It is plain text: an `&` in it is not escaped.
///
/// # Example
///
/// ```
/// use asciidoc_html5::{convert_with, ImageTargetResolver, Options};
///
/// #[derive(Debug)]
/// struct Catalog;
///
/// impl ImageTargetResolver for Catalog {
///     fn resolve_image_target(&self, target: &str) -> Option<String> {
///         let (module, file) = target.split_once(':')?;
///         Some(format!("/{module}/_images/{file}"))
///     }
///
///     fn default_alt(&self, target: &str) -> Option<String> {
///         let (_, file) = target.split_once(':')?;
///         Some(file.split('.').next()?.to_string())
///     }
/// }
///
/// let html = convert_with(
///     "image::api:pic.png[]",
///     &Options::new().image_target_resolver(Catalog),
/// );
/// assert!(html.contains(r#"<img src="/api/_images/pic.png" alt="pic">"#));
/// ```
pub trait ImageTargetResolver: Debug + Send + Sync {
    /// Returns the URL to write for the image at `target`, or `None` to treat
    /// the target as if there were no resolver.
    ///
    /// The URL is used without `imagesdir`, and the image is linked even if the
    /// `data-uri` attribute asks to embed it. Return it unescaped: characters
    /// that are special in HTML are escaped here. As when a browser reads a
    /// URL, control characters and surrounding spaces are dropped, and other
    /// spaces are written as `%20`.
    fn resolve_image_target(&self, target: &str) -> Option<String>;

    /// Returns the alt text for the image at `target` when the document gives
    /// none, or `None` for the usual one, which derives from the file name.
    ///
    /// Return it unescaped. It is used whether or not
    /// [`resolve_image_target`](Self::resolve_image_target) knows the target.
    /// The default implementation returns `None`.
    fn default_alt(&self, target: &str) -> Option<String> {
        let _ = target;
        None
    }
}

/// Asks `resolver` for the URL of `target`, given as plain text, and returns it
/// with `&`, `<` and `>` escaped.
pub(crate) fn resolve_url(resolver: &dyn ImageTargetResolver, target: &str) -> Option<String> {
    let url = resolver.resolve_image_target(target)?;

    // A browser ignores these characters too. Without them, a scheme in the URL
    // is always at its start, where the check on `link=self` looks for it.
    let url: String = url.chars().filter(|c| !c.is_control()).collect();
    Some(escape(url.trim()).replace(' ', "%20"))
}

/// Asks `resolver` for the default alt text of `target`, given as plain text,
/// and returns it with `&`, `<` and `>` escaped.
pub(crate) fn default_alt(resolver: &dyn ImageTargetResolver, target: &str) -> Option<String> {
    resolver.default_alt(target).map(|alt| escape(&alt))
}

/// The target of the block image `media` as plain text.
///
/// The parser escapes the value of an attribute entry but not the target
/// itself. So an `&` that the author writes in the target is left alone: an
/// `&amp;` there is part of the name.
pub(crate) fn plain_block_target<'a>(media: &'a MediaBlock<'_>) -> Cow<'a, str> {
    let target = media.resolved_target();
    if media.target().is_some_and(|raw| raw.data().contains('&')) {
        Cow::Borrowed(target)
    } else {
        unescape(target)
    }
}

/// Whether a line above `block`, the image `media`, gives its alt text with its
/// first positional attribute (`[Tiger]`), which can also hold only shorthand
/// (`[#id.role]`).
pub(crate) fn has_alt_above(block: &Block<'_>, media: &MediaBlock<'_>) -> bool {
    // An alt text that the target would not give must come from the document.
    let target = media.resolved_target();
    let name = target.rsplit('/').next().unwrap_or(target);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    if media.alt() != Some(&escape(&stem.replace(['-', '_'], " "))) {
        return true;
    }

    // Even one that it would give can come from there. A value with a space in
    // it is not a style, and has no shorthand.
    let above = block.attrlist().and_then(|above| above.nth_attribute(1));
    above.is_some_and(|first| {
        first.block_style().is_some()
            || first.value().contains(' ')
            || !first.value().starts_with(['.', '#', '%'])
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Undoes the special character substitution. The parser has applied it to the
/// target of an inline image, and to a value from an attribute entry.
fn unescape(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }

    Cow::Owned(
        text.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

/// An [`InlineRenderer`] that leaves everything to `inner`, except that it
/// gives an image the URL and the default alt text from `resolver`.
#[derive(Debug)]
pub(crate) struct ImageTargetRenderer<'a> {
    pub(crate) resolver: Arc<dyn ImageTargetResolver>,
    pub(crate) inner: &'a dyn InlineRenderer,
}

/// Stands in for the URL of an image while the inner renderer renders it.
///
/// The parser reads this as a URI, so it neither prepends `imagesdir` nor
/// embeds the image. The private-use character keeps it from being anything
/// that a document contains.
const PLACEHOLDER: &str = "x-image-target:\u{E000}";

/// A document with one inline image, between other content.
static PLAIN_IMAGE: LazyLock<asciidoc_parser::Document> =
    LazyLock::new(|| Parser::default().parse("An image:plain.png[] image.\n\n'''"));

/// Returns a copy of `image` with another target.
///
/// An [`Image`] privately records which parts of its target come from an inline
/// passthrough. That would be wrong for the new target, and it can't be reset,
/// so the copy is made from an image that has no such parts.
fn with_target<'a>(image: &Image<'a>, target: String) -> Image<'a> {
    let mut copy = image.clone();
    for block in PLAIN_IMAGE.child_blocks() {
        if let Block::Simple(paragraph) = block {
            for node in paragraph.content().inlines() {
                if let InlineNode::Image(plain) = node {
                    copy = plain.as_ref().clone();
                }
            }
        }
    }

    copy.is_icon = image.is_icon;
    copy.target = target.into();
    copy.alt.clone_from(&image.alt);
    copy.width.clone_from(&image.width);
    copy.height.clone_from(&image.height);
    copy.attrs.clone_from(&image.attrs);
    copy.location = image.location;
    copy
}

/// Whether the parser embeds the contents of the SVG file at the image's
/// target, as opposed to writing its URL.
fn embeds_svg(image: &Image<'_>, context: &RenderContext) -> bool {
    let format = image.attrs.named_attribute("format");
    let is_svg = format.is_some_and(|format| format.value() == "svg")
        || image.target.as_ref().contains(".svg");

    is_svg && image.attrs.has_option("inline") && context.safe_mode() < SafeMode::Secure
}

impl InlineRenderer for ImageTargetRenderer<'_> {
    fn render_image(&self, image: &Image<'_>, context: &RenderContext, dest: &mut String) {
        let resolver = self.resolver.as_ref();
        let target = image.target.as_ref();
        let plain_target = unescape(target);
        let mut image = Cow::Borrowed(image);

        if image
            .attrs
            .named_or_positional_attribute("alt", 1)
            .is_none()
        {
            if let Some(alt) = default_alt(resolver, &plain_target) {
                image.to_mut().alt = Some(alt.into());
            }
        }

        let url = if embeds_svg(&image, context) {
            None
        } else {
            resolve_url(resolver, &plain_target)
        };
        let Some(url) = url else {
            self.inner.render_image(&image, context, dest);
            return;
        };

        // With `link=self` the URL becomes that of a link too, and the parser
        // drops such a link if its scheme can run a script. Let it see the URL
        // then. It keeps a URL with a scheme as it is.
        let links_to_self = image
            .attrs
            .named_attribute("link")
            .is_some_and(|link| link.value() == "self");
        if links_to_self && looks_like_uri(&url) {
            self.inner
                .render_image(&with_target(&image, url), context, dest);
            return;
        }

        // The target also tells the parser whether the image is an SVG.
        let suffix = if target.contains(".svg") { ".svg" } else { "" };
        let placeholder = format!("{PLACEHOLDER}{suffix}");
        let mut html = String::new();
        self.inner.render_image(
            &with_target(&image, placeholder.clone()),
            context,
            &mut html,
        );
        dest.push_str(&html.replace(&placeholder, &escape_quote(&url)));
    }

    fn render_special_character(
        &self,
        type_: SpecialCharacter,
        context: &RenderContext,
        dest: &mut String,
    ) {
        self.inner.render_special_character(type_, context, dest);
    }

    fn render_styled(
        &self,
        styled: &Styled<'_>,
        body: &str,
        context: &RenderContext,
        dest: &mut String,
    ) {
        self.inner.render_styled(styled, body, context, dest);
    }

    fn render_stem(&self, stem: &Stem<'_>, context: &RenderContext, dest: &mut String) {
        self.inner.render_stem(stem, context, dest);
    }

    fn render_character_replacement(
        &self,
        type_: CharacterReplacementType,
        context: &RenderContext,
        dest: &mut String,
    ) {
        self.inner
            .render_character_replacement(type_, context, dest);
    }

    fn render_line_break(&self, context: &RenderContext, dest: &mut String) {
        self.inner.render_line_break(context, dest);
    }

    fn image_uri(
        &self,
        target_image_path: &str,
        asset_dir_key: Option<&str>,
        context: &RenderContext,
    ) -> String {
        self.inner
            .image_uri(target_image_path, asset_dir_key, context)
    }

    fn render_icon(&self, icon: &Image<'_>, context: &RenderContext, dest: &mut String) {
        self.inner.render_icon(icon, context, dest);
    }

    fn icon_uri(&self, name: &str, attrlist: &Attrlist, context: &RenderContext) -> String {
        self.inner.icon_uri(name, attrlist, context)
    }

    fn render_link(
        &self,
        link: &Ref<'_>,
        link_text: &str,
        context: &RenderContext,
        dest: &mut String,
    ) {
        self.inner.render_link(link, link_text, context, dest);
    }

    fn render_anchor(
        &self,
        anchor: &Anchor<'_>,
        reftext: Option<&str>,
        context: &RenderContext,
        dest: &mut String,
    ) {
        self.inner.render_anchor(anchor, reftext, context, dest);
    }

    fn render_xref(&self, params: &XrefRenderParams, context: &RenderContext, dest: &mut String) {
        self.inner.render_xref(params, context, dest);
    }

    fn render_xref_in_link(
        &self,
        params: &XrefRenderParams,
        context: &RenderContext,
        dest: &mut String,
    ) {
        self.inner.render_xref_in_link(params, context, dest);
    }

    fn render_callout(&self, callout: &Callout<'_>, context: &RenderContext, dest: &mut String) {
        self.inner.render_callout(callout, context, dest);
    }

    fn render_index_term(
        &self,
        index_term: &IndexTerm<'_>,
        visible_term: Option<&str>,
        context: &RenderContext,
        dest: &mut String,
    ) {
        self.inner
            .render_index_term(index_term, visible_term, context, dest);
    }

    fn render_ui(&self, ui: &Ui<'_>, context: &RenderContext, dest: &mut String) {
        self.inner.render_ui(ui, context, dest);
    }

    fn render_footnote(&self, footnote: &Footnote<'_>, context: &RenderContext, dest: &mut String) {
        self.inner.render_footnote(footnote, context, dest);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use asciidoc_parser::{
        inlines::Image,
        parser::{
            CatalogResolver, HtmlInlineRenderer, ImageContext, ImageFileHandler, InlineRenderer,
            RenderContext, SvgContext, SvgFileHandler,
        },
        Parser,
    };

    use super::{ImageTargetRenderer, ImageTargetResolver};
    use crate::{convert_document, convert_with, load_deferred_with, Options, SafeMode};

    /// Knows any target with a `:` and takes what is after the last one as the
    /// file name, except that `url=` gives the URL itself.
    #[derive(Debug)]
    struct Catalog;

    impl ImageTargetResolver for Catalog {
        fn resolve_image_target(&self, target: &str) -> Option<String> {
            if let Some(url) = target.strip_prefix("url=") {
                return Some(url.to_string());
            }

            let (module, file) = target.rsplit_once(':')?;
            Some(format!("../{}/_images/{file}", module.replace(':', "/")))
        }

        fn default_alt(&self, target: &str) -> Option<String> {
            let (_, file) = target.rsplit_once(':')?;
            Some(file.split('.').next()?.to_string())
        }
    }

    fn options() -> Options {
        Options::new().image_target_resolver(Catalog)
    }

    #[track_caller]
    fn check(source: &str, options: &Options, expected: &str) {
        let html = convert_with(source, options);
        assert!(html.contains(expected), "no {expected}\nin {html}");
    }

    #[test]
    fn resolves_block_and_inline_images() {
        for colons in ["::", ":"] {
            check(
                &format!(":imagesdir: img\n:m: api\n\nimage{colons}{{m}}:my_pic.png[]"),
                &options(),
                r#"<img src="../api/_images/my_pic.png" alt="my_pic">"#,
            );
            check(
                &format!("image{colons}2.0@other:api:pic.png[A pic,20,role=r]"),
                &options(),
                r#"<img src="../2.0@other/api/_images/pic.png" alt="A pic" width="20">"#,
            );

            // An unknown target keeps the default behavior.
            check(
                &format!(":imagesdir: img\n\nimage{colons}my_pic.png[]"),
                &options(),
                r#"<img src="img/my_pic.png" alt="my pic">"#,
            );
        }
    }

    #[derive(Debug)]
    struct UrlOnly;

    impl ImageTargetResolver for UrlOnly {
        fn resolve_image_target(&self, target: &str) -> Option<String> {
            Some(format!("/{target}"))
        }
    }

    #[test]
    fn the_default_alt_text_is_optional() {
        for colons in ["::", ":"] {
            check(
                &format!("image{colons}my_pic.png[]"),
                &Options::new().image_target_resolver(UrlOnly),
                r#"<img src="/my_pic.png" alt="my pic">"#,
            );
        }
    }

    #[test]
    fn an_explicit_alt_text_wins() {
        for source in [
            "image::api:pic.png[alt=Mine]",
            "[alt=Mine]\nimage::api:pic.png[]",
            "[Mine]\nimage::api:pic.png[]",
            "[Mine#id.role]\nimage::api:pic.png[]",
            "[Mine]\n[.role]\nimage::api:pic.png[]",
            "[.role]\n[Mine]\nimage::api:pic.png[]",
            "image:api:pic.png[alt=Mine]",
        ] {
            check(source, &options(), r#"pic.png" alt="Mine""#);
        }

        check(
            "[My own]\nimage::api:pic.png[]",
            &options(),
            r#"pic.png" alt="My own""#,
        );

        check(
            "[My own]\n[.role]\nimage::api:pic.png[]",
            &options(),
            r#"pic.png" alt="My own""#,
        );
        check(
            "[.role]\n[My own]\nimage::api:pic.png[]",
            &options(),
            r#"pic.png" alt="My own""#,
        );

        // An empty one counts as given.
        check(
            "image::api:pic.png[alt=\"\"]",
            &options(),
            r#"pic.png" alt="""#,
        );

        // It wins even if it is what the target would give.
        for alt in ["api:pic", "api:my pic"] {
            check(
                &format!("[{alt}]\nimage::{}.png[]", alt.replace(' ', "_")),
                &options(),
                &format!(r#"alt="{alt}""#),
            );
        }

        // Lines above that have only shorthand or named attributes give none.
        for above in ["[.wide]", "[#a%b]", "[caption=x]", "[width=20]\n[.wide]"] {
            check(
                &format!("{above}\nimage::api:pic.png[]"),
                &options(),
                r#"pic.png" alt="pic""#,
            );
        }
    }

    // The resolver sees and returns plain text, whether or not the parser has
    // escaped the target.
    #[test]
    fn escapes_what_the_resolver_returns() {
        for source in [
            "image::api:a&b<c.png[]",
            "image:api:a&b<c.png[]",
            ":t: api:a&b<c.png\n\nimage::{t}[]",
            ":t: api:a&b<c.png\n\nimage:{t}[]",
        ] {
            check(
                source,
                &options(),
                r#"<img src="../api/_images/a&amp;b&lt;c.png" alt="a&amp;b&lt;c">"#,
            );
        }

        // What looks escaped in the target of a block image is part of the
        // name.
        check(
            "image::api:a&amp;b.png[]",
            &options(),
            r#"<img src="../api/_images/a&amp;amp;b.png" alt="a&amp;amp;b">"#,
        );

        for colons in ["::", ":"] {
            check(
                &format!("image{colons}url=a b\"c.png[X]"),
                &options(),
                r#"<img src="a%20b&quot;c.png" alt="X">"#,
            );
        }
    }

    // An `imagesdir` on the macro, and a passthrough in the target, do not get
    // in the way.
    #[test]
    fn uses_the_url_as_is_for_an_inline_image() {
        for source in [
            "image:api:pic.png[X,imagesdir=other]",
            ":imagesdir: img\n\nimage:++api:pic.png++[X]",
            ":imagesdir: img\n\nimage:++api:++pic.png[X]",
        ] {
            for safe_mode in [SafeMode::Safe, SafeMode::Secure] {
                check(
                    source,
                    &options().safe_mode(safe_mode).set_attribute("data-uri"),
                    r#"<img src="../api/_images/pic.png" alt="X">"#,
                );
            }
        }
    }

    #[test]
    fn link_self_uses_the_url() {
        for url in ["a/b.png", "https://example.org/a.png?b=1"] {
            check(
                &format!("image:url={url}[X,link=self]"),
                &options(),
                &format!(r#"<a class="image" href="{url}"><img src="{url}" alt="X"></a>"#),
            );
        }

        // As without a resolver, it makes no link that runs a script.
        for url in ["javascript:alert(1)", "\u{1}javascript:alert(1)"] {
            let html = convert_with(&format!("image:url={url}[X,link=self]"), &options());
            assert!(!html.contains("href=\"javascript"), "{html}");
        }
    }

    #[derive(Debug)]
    struct Files;

    impl SvgFileHandler for Files {
        fn resolve_svg(&self, context: &SvgContext<'_>) -> Option<String> {
            Some(format!("<svg><desc>{}</desc></svg>", context.target()))
        }
    }

    impl ImageFileHandler for Files {
        fn resolve_image(&self, _context: &ImageContext<'_>) -> Option<Vec<u8>> {
            Some(b"foo".to_vec())
        }
    }

    // An image that the resolver knows is linked even under `data-uri`. The
    // contents of an SVG are still read from its target.
    #[test]
    fn does_not_change_which_files_are_read() {
        let options = options()
            .safe_mode(SafeMode::Safe)
            .set_attribute("data-uri")
            .svg_file_handler(Files)
            .image_file_handler(Files);

        check(
            "image:api:pic.png[]",
            &options,
            r#"<img src="../api/_images/pic.png""#,
        );
        check(
            "image::api:pic.png[]",
            &options,
            r#"<img src="../api/_images/pic.png""#,
        );
        check(
            "image:pic.png[]",
            &options,
            r#"<img src="data:image/png;base64,Zm9v""#,
        );
        check(
            "image:api:pic.svg[opts=inline]",
            &options,
            "<desc>api:pic.svg</desc>",
        );
        for colons in ["::", ":"] {
            check(
                &format!("image{colons}api:pic.svg[X,opts=interactive]"),
                &options,
                r#"<object type="image/svg+xml" data="../api/_images/pic.svg"><span class="alt">X</span></object>"#,
            );
        }

        // At `Secure` an SVG is an ordinary image.
        for colons in ["::", ":"] {
            check(
                &format!("image{colons}api:pic.svg[opts=inline]"),
                &options.clone().safe_mode(SafeMode::Secure),
                r#"<img src="../api/_images/pic.svg" alt="pic">"#,
            );
        }
    }

    #[test]
    fn resolves_images_wherever_they_are() {
        let source = "= Doc\n\n== S image:api:a.png[]\n\n|===\n|image:api:b.png[]\na|\n\
                      image::api:c.png[]\n\nimage:api:d.png[]\n|===\n\n\
                      Note.footnote:[image:api:e.png[]] link:x[image:api:f.png[]] *image:api:g.png[]*\n";
        let html = convert_with(source, &options());
        for name in ["a", "b", "c", "d", "e", "f", "g"] {
            let expected = format!(r#"<img src="../api/_images/{name}.png" alt="{name}">"#);
            assert!(html.contains(&expected), "no {name} in {html}");
        }
    }

    // Resolving references renders the content again, with a renderer that
    // knows nothing of the resolver.
    #[test]
    fn deferred_loading_honors_the_resolver() {
        let source = "[#t]\n== Section\n\nSee <<t>> image:api:a.png[].\n\nimage::api:b.png[]\n";
        let mut document = load_deferred_with(source, &options());
        let catalog = document.catalog().clone();

        for _ in 0..2 {
            document
                .resolve_references(&CatalogResolver::new(&catalog), &HtmlInlineRenderer::new());
            let html = convert_document(&document);
            assert_eq!(html, convert_with(source, &options()));
            assert!(html.contains(r##"<a href="#t">Section</a>"##), "{html}");
            assert!(html.contains(r#"src="../api/_images/a.png""#), "{html}");
            assert!(html.contains(r#"src="../api/_images/b.png""#), "{html}");
        }
    }

    // A renderer in between must not change the output of anything else.
    #[test]
    fn leaves_other_inline_content_alone() {
        let source = ":experimental:\n:icons: font\n:stem:\n\n\
                      [[a]]*b* _i_ (C) stem:[x] icon:heart[] kbd:[A] https://example.org[l] <<a>> link:x[<<a>>] \
                      ((term)) x +\ny footnote:[n] < & image:p.png[]\n\n----\nx <1>\n----\n<1> c\n";
        assert_eq!(
            convert_with(source, &options()),
            convert_with(source, &Options::new())
        );
    }

    /// Writes its own URIs, and shows those that a wrapper of it gives.
    #[derive(Debug)]
    struct OwnUris;

    impl InlineRenderer for OwnUris {
        fn image_uri(
            &self,
            target_image_path: &str,
            _asset_dir_key: Option<&str>,
            _context: &RenderContext,
        ) -> String {
            format!("own:{target_image_path}")
        }

        fn render_image(&self, image: &Image<'_>, context: &RenderContext, dest: &mut String) {
            let wrapper = ImageTargetRenderer {
                resolver: Arc::new(Catalog),
                inner: &OwnUris,
            };
            dest.push_str(&wrapper.image_uri(&image.target, None, context));
            dest.push(' ');
            dest.push_str(&wrapper.icon_uri(&image.target, &image.attrs, context));
        }
    }

    #[test]
    fn leaves_uris_to_the_inner_renderer() {
        let parsed = Parser::default()
            .with_inline_renderer(OwnUris)
            .parse("image:tip[]");
        let html = convert_document(&parsed.into());
        assert!(html.contains("<p>own:tip own:tip.png</p>"), "{html}");
    }
}
