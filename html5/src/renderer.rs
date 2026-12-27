//! The block-structure walker that turns a parsed [`Document`] into HTML5.
//!
//! # How the walk works
//!
//! The parser turns each block's *inline* content into an inline AST and
//! memoizes its built-in HTML fold: by the time we hold a [`Document`], every
//! block's `rendered_content()` and title is already an
//! Asciidoctor-compatible HTML *fragment* (with `<strong>`, `<a href>`, escaped
//! special characters, and so on). This crate therefore never parses inline
//! markup itself — its whole job is to wrap those fragments in the block-level
//! scaffolding (the `<div class="…">` structure) that Asciidoctor's `html5`
//! backend emits, in document order.
//!
//! [`Renderer`] holds the output buffer and exposes one method per structural
//! concern. [`Renderer::block`] is the dispatch point: it drops comment blocks
//! (see [`renders_nothing`]), then matches on the [`Block`] variant (and, for
//! delimited blocks, on [`IsBlock::resolved_context`]) and delegates. Compound
//! blocks recurse back into [`Renderer::blocks`] over their
//! [`FindBlocks::child_blocks`], so the same machinery handles arbitrary
//! nesting.
//!
//! Every block that the parser produces has a method here. A kind of block that
//! a later parser adds falls through to [`Renderer::unsupported`], which emits
//! a visible HTML comment rather than guessing.

use std::{borrow::Cow, collections::HashSet, ops::Range};

use asciidoc_parser::{
    attributes::{Attrlist, ElementAttribute},
    blocks::{
        AdmonitionBlock, Block, Break, BreakType, ColumnStyle, CompoundDelimitedContext,
        ContentModel, FindBlocks, HorizontalAlignment, IsBlock, ListBlock, ListItem,
        ListItemMarker, ListType, MediaBlock, MediaType, QuoteBlock, QuoteBlockType, SectionBlock,
        SectionType, SimpleBlockStyle, TableBlock, TableCell, TableCellContent, TableColumn,
        TableRow, TocBlock, VerticalAlignment,
    },
    content::{SubstitutionGroup, SubstitutionStep},
    document::{Attribute, DocinfoLocation, FootnoteEntry, Header, InterpretedValue, TocMode},
    Document, HasSpan, Parser, SafeMode,
};

use crate::{
    attributes::{entry_name, locked_in_cell, Attributes, HeaderState},
    file_reader::FileReader,
    html::{class_attribute, escape_quote, id_attribute, source_line_attribute, strip_tags},
    image_target_resolver::{self, ImageTargetResolver},
    svg_file_handler,
};

/// Asciidoctor's compiled default stylesheet, embedded verbatim. This is a copy
/// of `ref/asciidoctor/data/stylesheets/asciidoctor-default.css` (Asciidoctor
/// v2.0.26) — the exact CSS Asciidoctor's `html5` backend inlines into a
/// standalone document via `Stylesheets#primary_stylesheet_data`. It carries
/// its own MIT license header; a drift-guard test keeps this copy identical to
/// the reference one.
pub(crate) const DEFAULT_STYLESHEET: &str = include_str!("../assets/asciidoctor-default.css");

/// The public file name Asciidoctor writes (and links) its default stylesheet
/// under — `Stylesheets::DEFAULT_STYLESHEET_NAME`. The linked reference and the
/// `copycss` destination both use it.
pub(crate) const DEFAULT_STYLESHEET_NAME: &str = "asciidoctor.css";

/// The `family` query string Asciidoctor uses for its Google Fonts `<link>`
/// when the `webfonts` attribute carries no explicit value: Open Sans for
/// headings, Noto Serif for body text, Droid Sans Mono for monospaced text.
const DEFAULT_WEBFONTS: &str = "Open+Sans:300,300italic,400,400italic,600,600italic%7CNoto+Serif:400,400italic,700,700italic%7CDroid+Sans+Mono:400,700";

/// The `highlight.js` release Asciidoctor v2.0.26 links from the CDN
/// (`Asciidoctor::HIGHLIGHT_JS_VERSION`).
const HIGHLIGHT_JS_VERSION: &str = "9.18.3";

/// The Font Awesome release Asciidoctor v2.0.26 links from the CDN for
/// font-based icons (`Asciidoctor::FONT_AWESOME_VERSION`).
const FONT_AWESOME_VERSION: &str = "4.7.0";

/// The MathJax release Asciidoctor v2.0.26 loads from the CDN to render STEM
/// expressions client-side (`Asciidoctor::MATHJAX_VERSION`).
const MATHJAX_VERSION: &str = "2.7.9";

/// The active *client-side* syntax highlighter, resolved from the
/// `source-highlighter` document attribute.
///
/// Only the two client-side highlighters are modelled. They perform no
/// server-side tokenizing, so honoring them is purely a matter of the CSS
/// classes on the source block's `<pre>`/`<code>` plus a CDN `<link>` in the
/// `<head>` and a `<script>` before `</body>` — no new dependency, matching the
/// library's "depend only on `asciidoc-parser`" constraint. The server-side
/// highlighters (`coderay`, `pygments`, `rouge`), which emit tokenized `<span>`
/// markup, are **not planned** — reproducing their tokenizer output would need
/// an in-process highlighter that constraint forbids, or a subprocess — so a
/// source block that requests one keeps its default unhighlighted shape here.
#[derive(Clone, Copy, PartialEq)]
enum Highlighter {
    /// `:source-highlighter: highlightjs` (also `highlight.js`).
    HighlightJs,

    /// `:source-highlighter: prettify`.
    Prettify,
}

impl Highlighter {
    /// Resolves the active client-side highlighter from the document's
    /// `source-highlighter` attribute, or `None` when unset or set to a
    /// highlighter this crate does not render client-side (a server-side one,
    /// or an unknown name).
    ///
    /// Asciidoctor's safe-mode gating of a *document-set* `source-highlighter`
    /// (locked to unset at `Server` and above, so an untrusted document cannot
    /// enable a highlighter and steer its asset origin) is applied upstream in
    /// [`Options::apply`](crate::Options), so by the time this reads the
    /// resolved attribute a disallowed value has already been dropped.
    fn from_attributes(attributes: &Attributes<'_>) -> Option<Self> {
        match attribute_str(attributes, "source-highlighter").as_deref() {
            Some("highlightjs" | "highlight.js") => Some(Self::HighlightJs),
            Some("prettify") => Some(Self::Prettify),
            _ => None,
        }
    }
}

/// Whether `block` is one Asciidoctor renders to nothing, so the renderer emits
/// no output for it at all.
///
/// This is how comments are dropped. `asciidoc-parser` keeps them in the parse
/// tree (so other tools can inspect them) and leaves it to the backend to
/// discard them, matching Asciidoctor. Three shapes reach the renderer:
///
/// - the `////` delimited comment block and the `[comment]` open block, which
///   the parser resolves to the `comment` context;
/// - a `[comment]`-styled paragraph, whose declared block style is `comment`
///   (its resolved context is still `paragraph`, so it is matched by style);
/// - a paragraph made up entirely of `//` line comments — the parser retains it
///   with its comment lines stripped to empty content, so it is matched by
///   [`is_line_comment_paragraph`] on the source and dropped, matching
///   Asciidoctor, which emits no block for it.
///
/// The line-comment case keys on the *source* rather than on the rendered
/// content being empty: a paragraph whose content merely *substituted* to
/// nothing — an empty inline passthrough such as `pass:[]` or `$$$$` — is not a
/// comment, so it is kept and rendered as an empty `<p></p>`, matching
/// Asciidoctor.
fn renders_nothing(block: &Block<'_>) -> bool {
    // The `comment` style has a meaning only on a paragraph or an open block.
    // On any other block, Asciidoctor ignores it and renders the content.
    let is_comment = match block {
        Block::RawDelimited(_) => block.raw_context().as_ref() == "comment",
        Block::Simple(_) => block.declared_style() == Some("comment"),
        Block::CompoundDelimited(compound) => {
            compound.context_kind() == CompoundDelimitedContext::Open
                && block.declared_style() == Some("comment")
        }
        _ => false,
    };

    if is_comment {
        return true;
    }

    // A paragraph that is nothing but `//` line comments survives parsing with
    // empty content; Asciidoctor emits no block for it, so drop it. The
    // empty-content guard keeps this from ever dropping a paragraph that
    // actually renders something, while the source check keeps a paragraph
    // whose content merely substituted to nothing (an empty passthrough) —
    // which is not a comment — so it renders as `<p></p>`.
    matches!(block, Block::Simple(simple) if simple.style() == SimpleBlockStyle::Paragraph)
        && block
            .rendered_content()
            .unwrap_or_default()
            .trim()
            .is_empty()
        && is_line_comment_paragraph(block.span().data())
}

/// Whether a `----` listing block is source-styled — so it renders through
/// [`source`](Renderer::source) as `<pre class="highlight"><code …>` rather
/// than a plain listing.
///
/// This mirrors Asciidoctor's listing/source dispatch (`parser.rb`, the
/// `when :listing, :source` arm): a listing becomes a source block when it
/// either declares the `source` style explicitly (`[source,ruby]`) or uses the
/// comma shorthand (`[,ruby]`) — an empty block style with a language in the
/// second positional attribute. Asciidoctor promotes a bare listing to
/// `source` only when its first positional (the block style) is absent and its
/// second positional (the language) is present, so `[ruby]` (style `ruby`) or a
/// plain `----` stays a listing.
///
/// A Markdown-style fenced code block (```` ``` ````) is also always
/// source-styled — see [`opens_with_backtick_fence`].
fn is_source_listing(block: &Block<'_>) -> bool {
    if block.declared_style() == Some("source") {
        return true;
    }

    // A fenced code block is source-styled even without a language, which the
    // parser does not record for a bare fence.
    if opens_with_backtick_fence(block) {
        return true;
    }

    // The `[,ruby]` shorthand: no declared block style, but a language sits in
    // the second positional attribute (Asciidoctor's `attributes[2]`).
    block.declared_style().is_none()
        && block
            .attrlist()
            .and_then(|attrlist| attrlist.nth_attribute(2))
            .is_some()
}

/// Whether a `listing` block originated from a Markdown-style fenced code block
/// (```` ``` ````). Asciidoctor's parser gives every fenced code block the
/// `source` style, even one that declares no language; `asciidoc-parser`
/// records the `source` style only when the fence names a language (````
/// ```ruby ````), leaving a bare fence styleless. The renderer therefore
/// recovers the promotion from the block's raw span, whose first line is the
/// opening delimiter.
///
/// The fence delimiter is exactly three backticks (matching Asciidoctor's
/// `FencedCodeRx`), optionally followed by a language on the same line; a run
/// of four or more backticks is not a fence.
fn opens_with_backtick_fence(block: &Block<'_>) -> bool {
    let first_line = block.span().data().lines().next().unwrap_or_default();
    first_line.starts_with("```") && first_line.as_bytes().get(3) != Some(&b'`')
}

/// Whether a `----` listing is rendered as a source block, given the document's
/// `source-language` attribute.
///
/// A listing is already a source block when it declares the `source` style or
/// uses the `[,lang]` comma shorthand ([`is_source_listing`]). Beyond that,
/// when `source-language` is set, Asciidoctor's parser promotes a *bare*
/// listing — one with no declared block style and no language of its own — to a
/// source block, using `source-language` as the language. A listing that
/// declares any style (e.g. `[listing]`) is never promoted.
fn is_promoted_source_listing(block: &Block<'_>, source_language: Option<&str>) -> bool {
    is_source_listing(block)
        || (source_language.is_some()
            && block.declared_style().is_none()
            && block
                .attrlist()
                .and_then(|attrlist| attrlist.nth_attribute(2))
                .is_none())
}

/// Whether every non-blank line of a paragraph's `source` is an AsciiDoc line
/// comment — a line beginning (at column 0) with `//` not immediately followed
/// by another `/` (which would start a `////` comment-block delimiter),
/// mirroring Asciidoctor's `LineCommentRx` (`^\/\/(?=[^\/]|$)`). A paragraph of
/// only such lines carries no renderable content (the parser strips them), so
/// the renderer drops it; a paragraph with any other line — including one whose
/// content merely substitutes to nothing, like `pass:[]` — is kept. A source
/// with no non-blank line is not treated as a comment paragraph.
fn is_line_comment_paragraph(source: &str) -> bool {
    let mut saw_line = false;
    for line in source.lines() {
        // A comment marker must sit at column 0; only trailing whitespace (a
        // stray `\r` or spaces) is ignored.
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }

        saw_line = true;
        let is_comment = line
            .strip_prefix("//")
            .is_some_and(|rest| !rest.starts_with('/'));
        if !is_comment {
            return false;
        }
    }

    saw_line
}

/// The names of the document's authors, as HTML ready for the byline.
///
/// A name normally arrives already header-substituted from the parser (special
/// characters and attribute references applied — asciidoc-parser #1068), so it
/// must not be re-escaped, which would double-encode a name like `Ben & Jerry`.
/// The exception is a name the parser took from the source text of an
/// `:author:` entry, which still needs its special characters escaped (see
/// [`is_unsubstituted_author_entry`]).
///
/// Each name then gets the replacements step (see [`author_replacements`]).
fn byline_author_names(header: &Header<'_>) -> Vec<String> {
    let needs_escaping = is_unsubstituted_author_entry(header);

    header
        .authors()
        .iter()
        .map(|author| {
            if needs_escaping {
                author_replacements(&Parser::default().apply_substitutions(
                    author.name(),
                    &SubstitutionGroup::Custom(vec![SubstitutionStep::SpecialCharacters]),
                ))
            } else {
                author_replacements(author.name())
            }
        })
        .collect()
}

/// Runs the replacements step on the names of authors, as Asciidoctor does with
/// its `sub_replacements` helper, so e.g. `O'Brien` becomes `O&#8217;Brien` and
/// `(C)` becomes `&#169;`.
fn author_replacements(names: &str) -> String {
    Parser::default().apply_substitutions(
        names,
        &SubstitutionGroup::Custom(vec![SubstitutionStep::CharacterReplacements]),
    )
}

/// Whether the document's one author is named by an `:author:` attribute entry
/// whose special characters the parser has left unescaped.
///
/// The parser partitions most `:author:` values from their *source* text, so
/// `:author: A & B` yields the name `A & B`, where Asciidoctor partitions the
/// header-substituted value. Other names are already substituted, and may
/// legitimately carry live markup: that of a `pass:[…]` macro, or of a
/// reference to an attribute defined with one.
///
/// `Author::raw_name` cannot tell these apart by itself: it equals the name in
/// both cases. So the name is also compared with the source of the entry, which
/// it repeats only when no substitution was applied.
fn is_unsubstituted_author_entry(header: &Header<'_>) -> bool {
    let [author] = header.authors() else {
        return false;
    };

    // The two differ when the parser escaped the name, as it does for an author
    // line (which may stand below an `:author:` entry for the same name).
    if author.name() != author.raw_name() {
        return false;
    }

    // Partitioning condenses whitespace and turns `_` into a space.
    let normalize = |text: &str| {
        text.replace('_', " ")
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };

    // The last entry wins. An entry's name is case-insensitive.
    let Some(source) = header
        .attributes()
        .rfind(|attr| attr.name().data().eq_ignore_ascii_case("author"))
        .and_then(|attr| attr.raw_value())
    else {
        return false;
    };

    // The parser splits a trailing `<email>` off the name.
    normalize(source.data())
        .strip_prefix(&normalize(author.name()))
        .map(str::trim_start)
        .is_some_and(|rest| rest.is_empty() || (rest.starts_with('<') && rest.ends_with('>')))
}

/// The content of the `<title>` element for a document without a title: that of
/// its first section or, failing that, the value of `untitled-label`.
fn fallback_title(document: &Document, attributes: &Attributes<'_>) -> String {
    let section = document.child_blocks().find_map(|block| match block {
        Block::Section(section) if section.section_type() != SectionType::Discrete => {
            Some(section.section_title())
        }
        _ => None,
    });

    match section {
        Some(title) if title.contains('<') => strip_tags(title)
            .split(' ')
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        Some(title) => title.to_string(),
        None => attribute_str(attributes, "untitled-label").unwrap_or_default(),
    }
}

/// Reads a document attribute as an explicit string value, if it has one.
/// `Set`/`Unset`/absent all yield `None` (use [`Attributes::is_set`] for
/// booleans).
pub(crate) fn attribute_str(attributes: &Attributes<'_>, name: &str) -> Option<String> {
    attributes.text(name).map(Cow::into_owned)
}

/// The ` style="max-width: <value>;"` fragment Asciidoctor adds to each of the
/// standalone layout's container divs (`#header`, `#content`, `#footnotes`,
/// `#footer`) when the `max-width` attribute is set, or an empty string when it
/// is not. The value is emitted whenever the attribute is *present* — matching
/// Asciidoctor's `node.attr? 'max-width'` gate, which treats a bare
/// `:max-width:` (no value) as present, yielding an empty length.
fn max_width_style(attributes: &Attributes<'_>) -> String {
    match &*attributes.value("max-width") {
        InterpretedValue::Value(value) => {
            format!(" style=\"max-width: {};\"", escape_quote(value))
        }

        InterpretedValue::Set => " style=\"max-width: ;\"".to_string(),
        InterpretedValue::Unset => String::new(),
    }
}

/// The ` target="…"`/` rel="…"` fragment Asciidoctor's
/// `append_link_constraint_attrs` adds to an image link: a `window` sets
/// `target` (and, for `_blank` or an explicit `noopener` option, `rel`), while
/// a `nofollow` option folds into `rel`.
fn link_constraint_attrs(window: Option<&str>, nofollow: bool, noopener: bool) -> String {
    let rel = if nofollow { Some("nofollow") } else { None };

    match window {
        Some(window) => {
            let rel_noopener = if window == "_blank" || noopener {
                match rel {
                    Some(rel) => format!(" rel=\"{rel} noopener\""),
                    None => " rel=\"noopener\"".to_string(),
                }
            } else {
                String::new()
            };

            format!(" target=\"{}\"{rel_noopener}", escape_quote(window))
        }

        None => match rel {
            Some(rel) => format!(" rel=\"{rel}\""),
            None => String::new(),
        },
    }
}

/// The scheme prefix (`https:`) that `asset-uri-scheme` gives, or an empty
/// string if the scheme is empty.
///
/// Asciidoctor writes any value into the URLs as it is. The assets exist only
/// at `http` and `https` addresses, so this takes any other value as the
/// default, `https`. That also keeps a stray `"` out of the attributes that
/// hold these URLs.
fn asset_uri_scheme_prefix(attributes: &Attributes<'_>) -> String {
    match &*attributes.value("asset-uri-scheme") {
        // A bare `:asset-uri-scheme:` (`Set`) or an explicit empty value: the
        // scheme is empty, so the URL is protocol-relative.
        InterpretedValue::Set => String::new(),
        InterpretedValue::Value(scheme) if scheme.is_empty() => String::new(),

        InterpretedValue::Value(scheme)
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            format!("{scheme}:")
        }

        InterpretedValue::Value(_) | InterpretedValue::Unset => "https:".to_string(),
    }
}

/// The CDN base URL Asciidoctor builds its asset links from —
/// `{scheme}//cdnjs.cloudflare.com/ajax/libs`. The scheme comes from
/// `asset-uri-scheme` (Asciidoctor's `attr 'asset-uri-scheme', 'https'`):
/// absent or explicitly unset falls back to `https`, while a bare
/// `:asset-uri-scheme:` (or an explicit empty value) yields a protocol-relative
/// `//…` URL.
fn cdn_base_url(attributes: &Attributes<'_>) -> String {
    let scheme = asset_uri_scheme_prefix(attributes);
    format!("{scheme}//cdnjs.cloudflare.com/ajax/libs")
}

/// The `icontype` that the header gives through `icons`, if it gives one.
///
/// Asciidoctor derives this at the end of the header (`save_attributes`): when
/// the `icons` attribute carries a value that is neither empty, `font`, nor
/// `image`, and no explicit `icontype` is set, that value becomes the
/// `icontype` (and `icons` is normalized to image mode). So `:icons: jpg`
/// renders `tip.jpg`, while an explicit `:icontype:` always wins.
/// `asciidoc-parser` does not perform this normalization, so the renderer
/// replicates it here. An `icons` entry in the body does not have this effect.
fn icontype_from_icons<'a>(header: &'a Attributes<'_>) -> Option<Cow<'a, str>> {
    if header.has("icontype") {
        return None;
    }

    header
        .text("icons")
        .filter(|value| !matches!(&**value, "" | "font" | "image"))
}

/// The base directory `highlightjs` assets load from: the `highlightjsdir`
/// attribute, or `{cdn}/highlight.js/{version}` by default.
fn highlightjs_dir(attributes: &Attributes<'_>) -> String {
    attribute_str(attributes, "highlightjsdir").map_or_else(
        || {
            format!(
                "{}/highlight.js/{HIGHLIGHT_JS_VERSION}",
                cdn_base_url(attributes)
            )
        },
        |dir| escape_quote(&dir),
    )
}

/// The base directory `prettify` assets load from: the `prettifydir`
/// attribute, or `{cdn}/prettify/r298` by default.
fn prettify_dir(attributes: &Attributes<'_>) -> String {
    attribute_str(attributes, "prettifydir").map_or_else(
        || format!("{}/prettify/r298", cdn_base_url(attributes)),
        |dir| escape_quote(&dir),
    )
}

/// The byte length of the leading run of supplemental inline anchors
/// (`<a id="…"></a>`) at the start of a rendered heading title, or `0` when it
/// does not begin with one. Mirrors Asciidoctor's `LeadingAnchorsRx`
/// (`^(?:<a id="[^"]+"></a>)+`): the id must be non-empty, and anchors are
/// consumed greedily.
fn leading_anchors_len(title: &str) -> usize {
    let mut rest = title;
    let mut consumed = 0;

    while let Some(after_open) = rest.strip_prefix("<a id=\"") {
        // The id runs up to the next `"`; `[^"]+` requires at least one char.
        let Some((id, after_id)) = after_open.split_once('"') else {
            break;
        };

        if id.is_empty() {
            break;
        }

        let Some(after_anchor) = after_id.strip_prefix("></a>") else {
            break;
        };

        consumed = title.len() - after_anchor.len();
        rest = after_anchor;
    }

    consumed
}

/// Whether the default stylesheet should be *linked* (to `./asciidoctor.css`)
/// rather than *embedded* inline.
///
/// Following Asciidoctor, the decision keys off `linkcss` and the safe mode:
///
/// - An explicit `linkcss` (set by the document, or seeded and locked by the
///   API under a `Secure` safe mode) links.
/// - An explicit `linkcss!` (unset) embeds, even under `Secure`.
/// - Otherwise, a safe mode of `Secure` or greater links by default and a lower
///   mode embeds. The `_with` entry points seed and lock this at parse time via
///   [`Options`](crate::Options); keying off the safe mode here means
///   [`convert_document`](crate::convert_document) on a document parsed under
///   `Secure` links it too, so the two paths stay consistent.
pub(crate) fn links_stylesheet(attributes: &Attributes<'_>) -> bool {
    if attributes.is_set("linkcss") {
        return true;
    }

    // Present but not set means an explicit `linkcss!` (unset): embed.
    if attributes.has("linkcss") {
        return false;
    }

    // Unmentioned: link under `Secure` (level 20) or greater, else embed. The
    // `safe-mode-level` intrinsic attribute is populated by the parser for
    // every document (its built-in default is `Secure`).
    attributes.safe_mode_at_least(SafeMode::Secure)
}

/// The `stylesheet` value when the document selects a *custom* stylesheet — a
/// non-empty value other than `DEFAULT` that is not an explicit unset
/// (`:stylesheet!:`). The default stylesheet and an unset stylesheet both yield
/// `None`.
pub(crate) fn custom_stylesheet_value(attributes: &Attributes<'_>) -> Option<String> {
    match attributes.value("stylesheet").into_owned() {
        InterpretedValue::Unset if attributes.has("stylesheet") => None,
        InterpretedValue::Value(value) if !value.is_empty() && value != "DEFAULT" => Some(value),
        _ => None,
    }
}

/// The location of a custom stylesheet that should be *embedded*, or `None`
/// when there is nothing to read: the stylesheet is the default, unset, or
/// *linked* (so only a `<link>` is needed). It is a relative filesystem path,
/// or a URI (which the library never fetches). The returned target joins
/// `stylesdir` and `stylesheet` the way Asciidoctor's `normalize_system_path`
/// would, ready to resolve against the base directory.
///
/// Reading the file is left to [`convert_with`](crate::convert_with).
pub(crate) fn embeddable_stylesheet_target(attributes: &Attributes<'_>) -> Option<String> {
    let stylesheet = custom_stylesheet_value(attributes)?;

    // A linked stylesheet needs no file read.
    if links_stylesheet(attributes) {
        return None;
    }

    Some(stylesdir_join(attributes, &stylesheet))
}

/// Joins the `stylesdir` attribute ahead of `stylesheet` to form the
/// filesystem-relative target Asciidoctor's `normalize_system_path` would
/// resolve — the path from which a custom stylesheet is read to embed it. A
/// trailing separator on `stylesdir` is dropped so the join never doubles the
/// `/`; an empty `stylesdir` leaves the stylesheet untouched, as does an
/// absolute `stylesheet` or a URI, which already names its own location.
fn stylesdir_join(attributes: &Attributes<'_>, stylesheet: &str) -> String {
    let stylesdir = attribute_str(attributes, "stylesdir").unwrap_or_default();
    if stylesdir.is_empty()
        || crate::include_handler::is_absolute(stylesheet)
        || looks_like_uri(stylesheet)
    {
        stylesheet.to_string()
    } else {
        format!("{}/{stylesheet}", stylesdir.trim_end_matches(['/', '\\']))
    }
}

/// Whether the document has *disabled* its stylesheet with an explicit
/// `:stylesheet!:` (unset). When it has, no stylesheet block is emitted and the
/// `linkcss`/`copycss` attributes are ignored, matching Asciidoctor.
pub(crate) fn stylesheet_disabled(attributes: &Attributes<'_>) -> bool {
    matches!(&*attributes.value("stylesheet"), InterpretedValue::Unset)
        && attributes.has("stylesheet")
}

/// Computes the web path Asciidoctor's `html5` backend uses when linking to a
/// custom stylesheet: a port of its `normalize_web_path(stylesheet,
/// stylesdir)`.
///
/// A URI (`file:///…`, `https://…`, `data:…`, …) is complete already, so only
/// its spaces are encoded. Anything else resolves as [`web_path`] does.
pub(crate) fn normalize_web_path(stylesheet: &str, stylesdir: &str) -> String {
    if looks_like_uri(stylesheet) {
        return stylesheet.replace(' ', "%20");
    }

    web_path(stylesheet, stylesdir)
}

/// A port of Asciidoctor's `PathResolver#web_path`: `target` relative to the
/// directory `start`.
///
/// A `target` that starts with a slash ignores `start`. `.` segments are
/// dropped, `..` segments are resolved as far as possible, and spaces are
/// encoded. A result has a leading `./` only if the joined path has one, which
/// it does for the default `stylesdir` of `.`. Repeated slashes stay, so a
/// protocol-relative `//host/…` does too.
///
/// Backslashes count as slashes on every platform (in Asciidoctor, only on
/// Windows), so that the result does not depend on it.
fn web_path(target: &str, start: &str) -> String {
    resolve_web_path(target, start).replace(' ', "%20")
}

/// The path that [`web_path`] gives, before it encodes spaces.
pub(crate) fn resolve_web_path(target: &str, start: &str) -> String {
    let target = target.replace('\\', "/");
    let start = start.replace('\\', "/");

    let joined = if start.is_empty() || target.starts_with('/') {
        target
    } else if start.ends_with('/') {
        format!("{start}{target}")
    } else {
        format!("{start}/{target}")
    };

    // The scheme of a URI, with the slashes after it, is not part of the path.
    // A `target` that is absolute by itself has none, as it starts with a
    // slash.
    let (uri_prefix, path) = joined.split_at(uri_prefix_len(&joined));

    let (root, rest) = if let Some(rest) = path.strip_prefix('/') {
        ("/", rest)
    } else if let Some(rest) = path.strip_prefix("./") {
        ("./", rest)
    } else {
        ("", path)
    };

    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.trim_end_matches('/').split('/') {
        match (segment, segments.last()) {
            (".", _) => {}
            ("..", None) if root == "/" => {}
            ("..", None | Some(&"..")) => segments.push(segment),
            ("..", Some(_)) => {
                segments.pop();
            }
            _ => segments.push(segment),
        }
    }

    format!("{uri_prefix}{root}{}", segments.join("/"))
}

/// Whether `value` looks like a URI, mirroring Asciidoctor's `UriSniffRx`: a
/// scheme of two or more characters (so a Windows drive letter like `c:` is not
/// mistaken for one) starting with a letter, followed by a colon.
pub(crate) fn looks_like_uri(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once(':') else {
        return false;
    };
    scheme.len() >= 2
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
}

/// Builds the URI reference a media block's `target` resolves to, mirroring
/// Asciidoctor's `AbstractNode#media_uri` (whose asset directory key is
/// `imagesdir`).
///
/// A URI target is preserved verbatim, with only its spaces percent-encoded
/// (Asciidoctor's `encode_spaces_in_uri`). Otherwise the target is resolved as
/// a web path relative to `imagesdir` — a direct port of
/// `PathResolver#web_path`: the target is joined onto a non-empty `imagesdir`
/// (unless it is web-absolute, `/…`), its `.`/`..` segments are collapsed, and
/// any spaces are percent-encoded.
///
/// As with this crate's other web-path helpers, backslashes are posixified
/// unconditionally (Asciidoctor's `posixify` only does so on Windows), keeping
/// the result deterministic across platforms — a divergence invisible to any
/// realistic media target.
fn media_uri(target: &str, imagesdir: &str) -> String {
    // `media_uri` preserves a URI target (Asciidoctor's default
    // `preserve_uri_target`), encoding only its spaces.
    if looks_like_uri(target) {
        return target.replace(' ', "%20");
    }

    web_path(target, imagesdir)
}

/// The length of the URI prefix that `value` starts with (its scheme, colon,
/// and up to two slashes), or 0 when it is not a URI. This is the text that
/// Asciidoctor's `UriSniffRx` matches.
fn uri_prefix_len(value: &str) -> usize {
    match value.split_once(':') {
        Some((scheme, rest)) if looks_like_uri(value) => {
            let slashes = rest.bytes().take(2).take_while(|&b| b == b'/').count();
            scheme.len() + 1 + slashes
        }
        _ => 0,
    }
}

/// Whether `path`'s final segment carries a file extension, mirroring
/// Asciidoctor's `Helpers.extname?` (a `.` in the basename that is not its
/// leading character). Used by `icon_uri` to decide whether the `icontype`
/// extension must be appended to a per-block `icon` value.
fn has_file_extension(path: &str) -> bool {
    let basename = path.rsplit('/').next().unwrap_or(path);
    matches!(basename.rfind('.'), Some(index) if index > 0)
}

/// The file extension of `path` including the leading dot (e.g. `.png`), or
/// `None` when it has none — a direct port of Asciidoctor's `Helpers.extname`
/// with a `nil` fallback. The extension is the slice from the last `.` to the
/// end, unless that dot lies in a directory component (a `/` follows it), in
/// which case the path has no extension.
fn asset_extname(path: &str) -> Option<&str> {
    path.get(path.rfind('.')?..)
        .filter(|extension| !extension.contains('/'))
}

/// The MIME type `image/<ext>` for a file extension from [`asset_extname`],
/// whose leading dot is left out.
fn image_mimetype(extension: &str) -> String {
    format!("image/{}", extension.strip_prefix('.').unwrap_or(extension))
}

/// The MIME type embedded in a `data:` URI for the image at `target`, mirroring
/// Asciidoctor's `generate_data_uri`: an `.svg` target is `image/svg+xml`; any
/// other extension yields `image/<ext>` (the extension verbatim, without the
/// dot, and *not* lowercased, matching Asciidoctor); a target with no extension
/// is `application/octet-stream`.
///
/// The type is derived *only* from the target's extension, deliberately
/// **not** from a `format` attribute — a faithful port of Asciidoctor's
/// `generate_data_uri`, whose MIME derivation reads `Helpers.extname
/// target_image` alone. So an extensionless target carrying `format=png` still
/// embeds as `application/octet-stream` under `data-uri`, matching Asciidoctor
/// 2.0.26 (verified against the oracle). `format` is honored where Asciidoctor
/// honors it — distinguishing an SVG target for the interactive `<object>`
/// referencing — just not here.
fn data_uri_mimetype(target: &str) -> String {
    match asset_extname(target) {
        Some(".svg") => "image/svg+xml".to_string(),
        Some(ext) => image_mimetype(ext),
        None => "application/octet-stream".to_string(),
    }
}

/// The `(href, type)` pair for the standalone `<head>`'s favicon `<link>`, or
/// `None` when `favicon` is unset (including an explicit `:favicon!:`) — a
/// port of Asciidoctor's favicon handling in `convert_document`. A bare
/// `:favicon:` (no value, `InterpretedValue::Set`) and an explicit empty value
/// both default to `favicon.ico` typed `image/x-icon`, matching Ruby's
/// `node.attr('favicon').empty?` check, which treats both the same. Any other
/// value is used verbatim as the `href`; the type comes from its file
/// extension (`.ico` maps to `image/x-icon`; any other extension becomes
/// `image/<ext>`; no extension also falls back to `image/x-icon`).
fn favicon_link(attributes: &Attributes<'_>) -> Option<(String, String)> {
    let href = match attributes.value("favicon").into_owned() {
        InterpretedValue::Value(href) if !href.is_empty() => href,
        InterpretedValue::Value(_) | InterpretedValue::Set => {
            return Some(("favicon.ico".to_string(), "image/x-icon".to_string()));
        }
        InterpretedValue::Unset => return None,
    };

    let icon_type = match asset_extname(&href) {
        Some(".ico") => "image/x-icon".to_string(),
        Some(ext) => image_mimetype(ext),
        None => "image/x-icon".to_string(),
    };

    Some((href, icon_type))
}

/// The class-attribute *value* (`"<base> <role>…"`) for a media block wrapper,
/// with each author-supplied role escaped — the inner text of `class="…"`.
fn class_list(base: &str, roles: &[&str]) -> String {
    let mut classes = base.to_string();
    for role in roles {
        classes.push(' ');
        classes.push_str(&escape_quote(role));
    }
    classes
}

/// The attributes in effect on a block macro: its own list merged with the
/// attribute line above it, where the macro's own list wins.
///
/// Asciidoctor parses both into one set. The position of an entry has a meaning
/// only in the macro's own list, so from the line above only named attributes
/// and options count.
struct MediaAttrs<'a> {
    block: &'a Block<'a>,
    macro_attrs: &'a Attrlist<'a>,
}

impl<'a> MediaAttrs<'a> {
    fn new(block: &'a Block<'a>, macro_attrs: &'a Attrlist<'a>) -> Self {
        Self { block, macro_attrs }
    }

    /// The value of the attribute `name`.
    fn named(&self, name: &str) -> Option<&'a str> {
        self.macro_attrs
            .named_attribute(name)
            .or_else(|| self.above(name))
            .map(|attr| attr.value())
    }

    /// The value of the attribute `name`, which the macro's own list can also
    /// give as its entry at `position` (1-based).
    fn positional(&self, name: &str, position: usize) -> Option<&'a str> {
        self.macro_attrs
            .named_or_positional_attribute(name, position)
            .or_else(|| self.above(name))
            .map(|attr| attr.value())
    }

    /// Whether either list has the option `name`.
    fn has_option(&self, name: &str) -> bool {
        self.macro_attrs.has_option(name)
            || self
                .block
                .attrlist()
                .is_some_and(|above| above.has_option(name))
    }

    /// The attribute `name` on the line above the macro.
    fn above(&self, name: &str) -> Option<&'a ElementAttribute<'a>> {
        self.block.attrlist()?.named_attribute(name)
    }
}

/// The boolean-attribute fragment ` <name>` when the block carries `<option>`,
/// else empty — Asciidoctor's `append_boolean_attribute` for the default
/// (non-XML) HTML5 backend, gated on a block option.
fn boolean_option(attrs: &MediaAttrs<'_>, option: &str, name: &str) -> String {
    if attrs.has_option(option) {
        format!(" {name}")
    } else {
        String::new()
    }
}

/// The ` controls` boolean attribute a `<video>`/`<audio>` carries unless the
/// `nocontrols` option suppresses it.
fn controls_option(attrs: &MediaAttrs<'_>) -> String {
    if attrs.has_option("nocontrols") {
        String::new()
    } else {
        " controls".to_string()
    }
}

/// A hosted-embed query fragment (`param`, an already-formed `&amp;key=value`)
/// when the block carries `<option>`, else empty.
fn flag_param(attrs: &MediaAttrs<'_>, option: &str, param: &str) -> String {
    if attrs.has_option(option) {
        param.to_string()
    } else {
        String::new()
    }
}

/// Joins hosted-embed query `params` into a query string, introducing the
/// first with `?` and the rest with `&amp;` (Asciidoctor's delimiter stack).
fn join_query(params: &[String]) -> String {
    if params.is_empty() {
        String::new()
    } else {
        format!("?{}", params.join("&amp;"))
    }
}

/// The ` allowfullscreen` boolean attribute a hosted embed carries unless the
/// `nofullscreen` option suppresses it.
fn allowfullscreen_attr(attrs: &MediaAttrs<'_>) -> String {
    if attrs.has_option("nofullscreen") {
        String::new()
    } else {
        " allowfullscreen".to_string()
    }
}

/// The numbering style of an ordered list, matching Asciidoctor's `node.style`
/// for an olist: an explicit declared style from the block (`[loweralpha]`,
/// `[upperroman]`, …) wins, otherwise the style implied by the first item's
/// marker (`.` ⇒ arabic, `..` ⇒ loweralpha, …). Falls back to `arabic`, which a
/// bare `.` marker also yields.
///
/// Like Asciidoctor, a declared style is passed through verbatim even when it
/// is not one of the numbering keywords (`[foo]` ⇒ `class="olist foo"`); the
/// `<ol>` then carries no HTML `type`, since only the numbering keywords map to
/// one.
fn olist_style<'src>(block: &'src Block<'src>, list: &'src ListBlock<'src>) -> &'src str {
    block
        .declared_style()
        .or_else(|| list.marker_style())
        .unwrap_or("arabic")
}

/// Whether an ordered list's `<ol>` should carry an HTML `type` attribute for
/// its alphabetic or roman numbering style.
///
/// Asciidoctor emits `type` only when the numbering style is a *string* in its
/// model: a style set by a declared block attribute (`[loweralpha]`) or one
/// derived from a dot marker (`.`, `..`, …, whose level indexes
/// `ORDERED_LIST_STYLES` and is stored as a string). A style *inferred from an
/// alphabetic marker* (`A.`, `a.`) is stored as a Symbol, which its
/// `ORDERED_LIST_KEYWORDS` lookup (keyed by String) misses, so such a list
/// names the class but carries no `type`. We mirror that: a declared style, or
/// a first item marked with dots, earns the `type`; an alpha-marker-inferred
/// style does not.
fn olist_emits_type(block: &Block<'_>, list: &ListBlock<'_>) -> bool {
    if block.declared_style().is_some() {
        return true;
    }

    list.child_blocks()
        .find_map(as_list_item)
        .is_some_and(|item| matches!(item.list_item_marker(), ListItemMarker::Dots(_)))
}

/// One description-list entry: the terms sharing a single description (their
/// already-rendered `<dt>` text), paired with the list item that carries that
/// description — or `None` for a trailing run of terms with no description.
/// Mirrors Asciidoctor's `[terms, dd]` item pairs.
type DlistEntry<'src> = (Vec<String>, Option<&'src ListItem<'src>>);

/// Regroups a description list's per-term items into Asciidoctor's `[terms,
/// dd]` entries.
///
/// The parser emits one list item per `term::` line, so several terms sharing
/// one description arrive as term-only items (no child blocks) followed by the
/// item holding the description. This accumulates the term-only items and
/// flushes them, together with the next described item, into a single entry; a
/// trailing run of undescribed terms forms a final entry with no description.
fn dlist_entries<'src>(list: &'src ListBlock<'src>) -> Vec<DlistEntry<'src>> {
    let mut entries: Vec<DlistEntry<'src>> = Vec::new();
    let mut pending_terms: Vec<String> = Vec::new();

    // Every child of a description list is a `ListItem` whose marker is a
    // `DefinedTerm`, so the narrowing helpers never actually discard anything
    // here; `filter_map`/`extend` let the loop stay branch-free (the narrowing
    // itself lives in — and is covered through — the helpers).
    for list_item in list.child_blocks().filter_map(as_list_item) {
        pending_terms.extend(dlist_term_text(list_item));

        // A described item (one with child blocks, or with a description that
        // renders empty) closes the entry, taking the terms accumulated so far
        // with it.
        if list_item.has_empty_principal_text() || list_item.child_blocks().next().is_some() {
            entries.push((std::mem::take(&mut pending_terms), Some(list_item)));
        }
    }

    // Any terms left over had no description of their own.
    if !pending_terms.is_empty() {
        entries.push((pending_terms, None));
    }

    entries
}

/// Narrows a block to the list item it holds, or `None` for any other block.
/// A [`ListBlock`] only ever holds list items, so list rendering never sees the
/// `None` case; the narrowing lives here (rather than inline) so it can be
/// exercised directly.
fn as_list_item<'src>(block: &'src Block<'src>) -> Option<&'src ListItem<'src>> {
    match block {
        Block::ListItem(list_item) => Some(list_item),
        _ => None,
    }
}

/// The already-rendered term text of a description-list item (its `DefinedTerm`
/// marker's content, with inline substitutions applied), or `None` for a list
/// item carrying any other marker. A description list's items are always
/// `DefinedTerm`, so the `None` case never arises during rendering.
fn dlist_term_text(list_item: &ListItem<'_>) -> Option<String> {
    match list_item.list_item_marker() {
        ListItemMarker::DefinedTerm { term, .. } => Some(term.rendered().to_string()),
        _ => None,
    }
}

/// Whether a list-continuation (`+`) line separates a description item's term
/// from its first child block. Such a block was explicitly attached, so
/// Asciidoctor renders it as a block rather than folding it into the item's
/// principal text. The check reads the item's own source between the term and
/// the first child and looks for a line that is a bare `+`.
fn continuation_before_first_child(item: &ListItem<'_>, first: &Block<'_>) -> bool {
    let item_span = item.span();
    let item_src = item_span.data();

    // The first child lies within the item, so its offset is at or past the
    // item's; `saturating_sub` and the fallback keep the slice in bounds even
    // if a span were ever malformed.
    let start = item_span.byte_offset();
    let end = first.span().byte_offset();
    let between = item_src
        .get(..end.saturating_sub(start))
        .unwrap_or(item_src);

    // Skip the term line itself; a `+` alone on any later line is a
    // continuation that attached the first block.
    between.split('\n').skip(1).any(|line| line.trim() == "+")
}

/// The `labelwidth`/`itemwidth` value of a `horizontal` description list, with
/// one trailing `%` stripped (Asciidoctor's `chomp '%'`), or `None` when the
/// attribute is absent.
fn dlist_width(list: &ListBlock<'_>, name: &str) -> Option<String> {
    list.attrlist()
        .and_then(|attrlist| attrlist.named_attribute(name))
        .map(|attr| {
            let value = attr.value();
            value.strip_suffix('%').unwrap_or(value).to_string()
        })
}

/// A `<col>` element for a `horizontal` description list's `<colgroup>`,
/// carrying an inline percentage `width` style when one was given, or bare
/// otherwise, matching Asciidoctor's `style="width: N%;"`.
fn dlist_col(width: Option<&str>) -> String {
    match width {
        Some(width) => format!("<col style=\"width: {}%;\">", escape_quote(width)),
        None => "<col>".to_string(),
    }
}

/// Parses the leading integer of `value`, matching Ruby's `String#to_i`: an
/// optional sign followed by ASCII digits, with any trailing text ignored, and
/// `0` when no digits lead the string. This is how Asciidoctor coerces
/// numeric attributes such as `toclevels`.
pub(crate) fn ruby_to_i(value: &str) -> i64 {
    let value = value.trim_start();
    let (sign, digits) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };

    let magnitude: i64 = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |acc, b| {
            acc.saturating_mul(10).saturating_add((b - b'0') as i64)
        });

    sign * magnitude
}

/// The number of leading whitespace characters on `line` — Asciidoctor's
/// `line.length - line.lstrip.length`. Only the ASCII whitespace Ruby's
/// `String#lstrip` strips is counted; every such byte is one column, so the
/// count doubles as a byte offset into the line.
fn leading_whitespace_len(line: &str) -> usize {
    line.len() - trim_leading_whitespace(line).len()
}

/// Returns `line` without the whitespace that [`leading_whitespace_len`]
/// counts.
fn trim_leading_whitespace(line: &str) -> &str {
    line.trim_start_matches([' ', '\t', '\r', '\x0b', '\x0c', '\0'])
}

/// Restores the original leading indentation of an *implicit* literal
/// paragraph's content `lines` from its raw source span.
///
/// A literal paragraph detected from indentation has its content flattened by
/// the parser: it strips the first line's indent from every line before the
/// renderer sees it (via `rendered_content`). Asciidoctor instead removes
/// only the *common* (minimum) indent, so an over-indented first line keeps the
/// extra. Re-applying each source line's true leading whitespace here lets the
/// common-indent removal in [`remove_common_indent`] reproduce that (#168).
///
/// The block's raw span may carry leading metadata lines (a `.title`, an
/// `[[anchor]]`, or an `[attrlist]`) ahead of the content, so the content lines
/// are the trailing `lines.len()` lines of the span — verbatim substitutions
/// never add or remove lines, and an implicit literal paragraph holds no
/// interior blank lines, so the two align line for line. A raw span with fewer
/// lines than `lines` (which should not happen) leaves them untouched.
fn restore_literal_paragraph_indent(lines: &mut [String], raw_span: &str) {
    // `split_terminator` (not `split`) so a raw span that ends with a newline
    // does not yield a trailing empty element: the content lines are aligned as
    // a *suffix*, so an extra trailing entry would shift every pairing by one.
    let raw_lines: Vec<&str> = raw_span.split_terminator('\n').collect();
    if raw_lines.len() < lines.len() {
        return;
    }

    // Only the trailing lines of the raw span are content; skip any leading
    // metadata lines.
    let offset = raw_lines.len() - lines.len();
    for (line, raw) in lines.iter_mut().zip(raw_lines.iter().skip(offset)) {
        let indent = raw
            .strip_suffix(trim_leading_whitespace(raw))
            .unwrap_or_default();
        if indent.is_empty() {
            continue;
        }

        // Replace the residual indentation the parser left with the raw line's
        // full leading whitespace.
        let body = trim_leading_whitespace(line);
        *line = format!("{indent}{body}");
    }
}

/// Whether `line` is a single-line comment the parser drops from a paragraph's
/// rendered content — `//` at column 0 not followed by a third `/` (which would
/// begin a `////` comment block), Asciidoctor's `LineCommentRx`. Such dropped
/// lines must be filtered out of the raw span before it is aligned with the
/// rendered lines, or the pairing shifts by one at every interior comment.
fn is_line_comment(line: &str) -> bool {
    line.starts_with("//") && !line.starts_with("///")
}

/// The common (minimum) leading-whitespace length shared by `lines`, or `None`
/// when any non-empty line is flush left (indent 0) or `lines` is empty — a
/// port of the block-indent scan in Asciidoctor's
/// `Parser.adjust_indentation!`. A `None` result means no indent is removed.
fn common_leading_indent(lines: &[&str]) -> Option<usize> {
    let mut block_indent: Option<usize> = None;
    for line in lines {
        if line.is_empty() {
            continue;
        }

        let indent = leading_whitespace_len(line);
        if indent == 0 {
            return None;
        }

        block_indent = Some(block_indent.map_or(indent, |b| b.min(indent)));
    }

    block_indent
}

/// Restores the leading indentation of a list item's *principal* paragraph
/// `lines` from its raw source span, reproducing Asciidoctor's dedent.
///
/// `asciidoc-parser` rewrites the leading whitespace of a list item's wrapped
/// principal lines before the renderer sees it via `rendered_content`, and
/// does so inconsistently, so the correct indentation is recovered here from
/// the raw span instead. Asciidoctor keeps the item's inline marker/term text
/// (its first line) verbatim and runs `Parser.adjust_indentation!` over the
/// *folded* continuation lines that follow — removing their common (minimum)
/// indent, or nothing when any of them is flush left. When the item has **no**
/// inline text (a description-list term whose text folds up from a subsequent
/// line), there is no verbatim first line and the whole principal is the folded
/// paragraph.
///
/// `has_inline_text` says which case applies: the caller sets it from whether
/// the principal's first source line coincides with the marker line (a flush-
/// left folded first line is otherwise indistinguishable from inline text).
///
/// The content lines are the lines of the span, once the interior line comments
/// the parser dropped are filtered out (see [`is_line_comment`]). Inline
/// substitutions otherwise never add or reindent lines, so the two align line
/// for line. If they do not, `lines` is left untouched.
///
/// `is_kept` says whether the line at a byte range of the span made it into the
/// rendered content. It is asked only when the span has more lines than the
/// content, which is when the parser dropped some for a missing attribute
/// reference (see [`is_line_kept`]). The dropped lines still count towards the
/// common indent, because Asciidoctor removes the indent before it drops them.
fn restore_list_principal_indent(
    lines: &mut [String],
    raw_span: &str,
    has_inline_text: bool,
    is_kept: impl Fn(Range<usize>) -> bool,
) {
    let mut offset = 0;
    let raw: Vec<(Range<usize>, &str)> = raw_span
        .split_inclusive('\n')
        .map(|line| {
            let range = offset..offset + line.len();
            offset = range.end;
            (range, line.strip_suffix('\n').unwrap_or(line))
        })
        // Line comments the parser stripped from the rendered content are
        // dropped here too, keeping the pairing aligned.
        .filter(|(_, line)| !is_line_comment(line))
        .collect();

    // The inline marker/term text (kept verbatim) is the first line; the folded
    // paragraph adjust_indentation! applies to starts after it. With no inline
    // text every line is folded.
    let folded_start = usize::from(has_inline_text);

    // The common indent removed from the folded lines, or `None` when any is
    // flush left — `adjust_indentation!` at indent 0.
    let folded: Vec<&str> = raw
        .iter()
        .skip(folded_start)
        .map(|(_, line)| *line)
        .collect();
    let block_indent = common_leading_indent(&folded).unwrap_or(0);

    let all_kept = raw.len() == lines.len();
    let indents: Vec<&str> = raw
        .iter()
        .enumerate()
        .filter(|(_, (range, _))| all_kept || is_kept(range.clone()))
        .map(|(i, (_, raw))| {
            let raw_indent = leading_whitespace_len(raw);

            // The verbatim inline line keeps its indent; a folded line drops
            // the common indent from the front of its whitespace (clamped so an
            // interior blank line, which the block indent skips, cannot
            // underflow).
            let start = if i < folded_start {
                0
            } else {
                block_indent.min(raw_indent)
            };

            raw.get(start..raw_indent).unwrap_or_default()
        })
        .collect();

    if indents.len() != lines.len() {
        return;
    }

    for (line, indent) in lines.iter_mut().zip(indents) {
        // Replace the parser's residual leading whitespace with the recovered
        // indentation.
        let body = trim_leading_whitespace(line);
        *line = format!("{indent}{body}");
    }
}

/// Whether the source line at the byte range `line` (its line feed included)
/// made it into the rendered content of the paragraph whose inline nodes cover
/// the byte ranges in `nodes`.
///
/// The parser leaves no node for a line that it drops, nor for the line feed at
/// its end. A kept line has one or the other: a line that renders empty still
/// has its line feed, and the last line, which has none, has its text.
fn is_line_kept(source: &str, line: Range<usize>, nodes: &[Range<usize>]) -> bool {
    let indent = leading_whitespace_len(source.get(line.clone()).unwrap_or_default());
    nodes
        .iter()
        .any(|node| node.start < line.end && node.end > line.start + indent)
}

/// The indent-corrected principal (first attached block) text of a list item,
/// the counterpart to Asciidoctor's `item.text`. It is the block's
/// `rendered_content` with a wrapped principal line's hanging indent
/// restored (see [`restore_list_principal_indent`]); indent recovery applies
/// only to a simple paragraph — the shape list principal text always takes — so
/// any other block is returned verbatim.
///
/// `item_line` is the source line of the item's marker (its `HasSpan` line):
/// the principal carries inline marker/term text exactly when its own first
/// line sits on that line, the signal `restore_list_principal_indent` needs to
/// tell inline text from a folded first line.
///
/// Only a *wrapped* (multi-line) principal can have lost indentation — a single
/// line has no continuation to reindent, so the parser's rendered content is
/// already correct. The single-line case (the overwhelming majority of list
/// items) and any non-paragraph block therefore borrow the content untouched,
/// keeping this allocation-free off the hot path; only a multi-line paragraph
/// pays for the split/restore/join.
fn list_principal_content<'src>(block: &'src Block<'src>, item_line: usize) -> Cow<'src, str> {
    let content = block.rendered_content().unwrap_or_default();

    let simple = match block {
        Block::Simple(simple)
            if content.contains('\n') && simple.style() == SimpleBlockStyle::Paragraph =>
        {
            simple
        }
        _ => return Cow::Borrowed(content),
    };

    let has_inline_text = block.span().line() == item_line;
    let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();

    // The ranges of the source, relative to the block, that the content's
    // inline nodes come from.
    let base = block.span().byte_offset();
    let source = block.span().data();
    let nodes: Vec<Range<usize>> = simple
        .content()
        .inlines()
        .iter()
        .map(|node| {
            let start = node.span().byte_offset().saturating_sub(base);
            start..start + node.span().data().len()
        })
        .collect();

    restore_list_principal_indent(&mut lines, source, has_inline_text, |line| {
        is_line_kept(source, line, &nodes)
    });
    Cow::Owned(lines.join("\n"))
}

/// Takes the principal text of a list item off the front of its child `blocks`,
/// leaving the attached blocks.
///
/// When the principal text is present but renders empty (an `{empty}`
/// reference), the parser drops that node from the child blocks and flags it on
/// the item instead. Asciidoctor still emits the empty text ahead of the
/// attached blocks, so every child block then stays an attached block.
fn take_principal_text<'src>(
    list_item: &'src ListItem<'src>,
    blocks: &mut impl Iterator<Item = &'src Block<'src>>,
) -> Cow<'src, str> {
    if list_item.has_empty_principal_text() {
        return Cow::Borrowed("");
    }

    blocks
        .next()
        .map(|block| list_principal_content(block, list_item.span().line()))
        .unwrap_or_default()
}

/// Removes the common indent from `lines` in place, as Asciidoctor's
/// `Parser.adjust_indentation!` does when it is given no `indent` or `tabsize`.
fn remove_common_indent(lines: &mut [String]) {
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let Some(indent) = common_leading_indent(&borrowed) else {
        return;
    };

    for line in lines.iter_mut().filter(|line| !line.is_empty()) {
        line.drain(..indent);
    }
}

/// Splits the attribution line (`-- Who, What`) that ends a quoted paragraph or
/// a Markdown-style blockquote into its attribution and citation, with the
/// spaces around each kept.
fn attribution_line_parts(source: &str) -> (&str, Option<&str>) {
    let line = source.trim_end().lines().next_back().unwrap_or_default();
    let line = line.strip_prefix("> ").unwrap_or(line);
    let credit = line.strip_prefix("-- ").unwrap_or_default();

    match credit.split_once(", ") {
        Some((attribution, citetitle)) => (attribution, Some(citetitle)),
        None => (credit, None),
    }
}

/// Puts the leading and trailing spaces of `raw` around `text`.
fn with_surrounding_spaces(text: &str, raw: &str) -> String {
    let rest = raw.trim_start_matches(' ');
    let leading = raw.strip_suffix(rest).unwrap_or_default();
    let trailing = rest
        .strip_prefix(rest.trim_end_matches(' '))
        .unwrap_or_default();
    format!("{leading}{text}{trailing}")
}

/// Strips leading and trailing blank lines from a verbatim (or raw) block's
/// `lines`, matching the whitespace trimming in Asciidoctor's `Block#content`.
/// A line counts as blank when it holds only the characters Ruby's `rstrip`
/// removes (see [`is_blank_line`]), and — as in Asciidoctor — the trimming
/// applies only once the block has more than one line, so a lone (even blank)
/// line is preserved.
fn strip_surrounding_blank_lines(lines: &mut Vec<String>) {
    if lines.len() < 2 {
        return;
    }

    while lines.last().is_some_and(|line| is_blank_line(line)) {
        lines.pop();
    }

    // Remove the leading lines in one step: removing them one at a time would
    // shift the rest of the vector once per line.
    let leading = lines.iter().take_while(|line| is_blank_line(line)).count();
    lines.drain(..leading);
}

/// Whether Ruby's `rstrip` would reduce `line` to an empty string: it holds
/// only ASCII whitespace and NUL. Non-ASCII whitespace, such as a no-break
/// space, counts as content.
fn is_blank_line(line: &str) -> bool {
    line.bytes()
        .all(|b| matches!(b, b'\0' | b'\t'..=b'\r' | b' '))
}

/// Renders the table-of-contents block Asciidoctor's `html5` backend emits —
/// `<div id="toc" class="…"><div id="toctitle">…</div>{outline}</div>` — for a
/// document whose `toc` attribute enables one, or an empty string when the
/// document has no sections (the outline would be empty, and Asciidoctor emits
/// no TOC). The nested section list comes from
/// [`render_outline`](crate::outline::render_outline); `class` supplies the
/// `<div id="toc">` class (normally the resolved `toc-class`) and the title is
/// the resolved `toc-title`.
///
/// The caller decides *where* to insert this block from the document's
/// [`TocMode`] and which `class` to give it: a standalone document uses the
/// document's `toc-class` (which the side-column placements set to `toc2`),
/// while embeddable output always passes `toc`, since the side-column layout
/// isn't available there (matching Asciidoctor's `convert_embedded`, which
/// hardcodes the class). This function only builds the block, from the
/// `toclevels`, `sectnumlevels` and `toc-title` in `attributes`.
fn render_toc(document: &Document, attributes: &Attributes<'_>, class: &str) -> String {
    let outline = crate::outline::render_outline_blocks(
        document.child_blocks(),
        attributes.toc_levels(),
        attributes.sectnumlevels(),
    );

    if outline.is_empty() {
        return String::new();
    }

    toc_container(class, &attributes.toc_title(), &outline)
}

/// Wraps a pre-rendered `outline` in the header/preamble TOC container —
/// `<div id="toc" class="…"><div id="toctitle">…</div>{outline}</div>`. Shared
/// by [`render_toc`] (top-level document) and the AsciiDoc table cell's leading
/// TOC (its nested document), which builds its outline from a block slice.
///
/// The `class` is escaped defensively (a no-op for the `toc`/`toc2` defaults);
/// the `title` is emitted verbatim, matching Asciidoctor's `#{doc.attr
/// 'toc-title'}`.
fn toc_container(class: &str, title: &str, outline: &str) -> String {
    format!(
        "<div id=\"toc\" class=\"{}\">\n<div id=\"toctitle\">{title}</div>\n{outline}\n</div>",
        escape_quote(class),
    )
}

/// Renders a parsed [`Document`] to an HTML5 string.
///
/// `standalone` selects the output mode: `true` emits the complete
/// document — the `<!DOCTYPE>`/`<html>`/`<head>`/`<body>` shell around the
/// header, content, and footer — while `false` emits embedded, body-only output
/// (the converted body, with the doctitle `<h1>` only when `showtitle` is set).
///
/// `custom_stylesheet` is the CSS to embed when the document selects a custom
/// stylesheet that is *embedded* rather than linked (see
/// [`Options::stylesheet_content`](crate::Options::stylesheet_content)); it is
/// `None` for callers that cannot supply it, such as the string-only
/// [`convert`](crate::convert) entry point. It is ignored in embedded output,
/// which emits no stylesheet.
///
/// `files` reads the files that the render needs: a block image's
/// inline-embedded SVG (`image::…[opts=inline]`), and the images and image-mode
/// icons embedded under `data-uri`. If it can't read one, the SVG falls back to
/// its alt text and the image is embedded as an empty data URI. `image_targets`
/// maps the targets of block images to URLs.
pub(crate) fn render_document<'a>(
    header: &'a HeaderState<'a>,
    custom_stylesheet: Option<&'a str>,
    standalone: bool,
    files: &'a FileReader,
    image_targets: Option<&'a dyn ImageTargetResolver>,
    source_locations: bool,
) -> String {
    let document = header.document;

    // Build the header/preamble TOC block once, up front, from the attributes
    // as the header leaves them — Asciidoctor builds it before it converts any
    // of the body. It is emitted at the single site the placement selects. Only
    // the placements that render a TOC in the document flow relative to fixed
    // structure (`auto`/`left`/`right`/`top`/`bottom` near the top, `preamble`
    // below the preamble) produce one here; the `macro` placement renders at
    // its `toc::[]` block instead, from the attributes in effect there (see
    // [`toc_macro`](Renderer::toc_macro)), and `disabled` produces none.
    let toc_mode = header.toc_mode();

    let toc_html = match toc_mode {
        // The side-column layout isn't available in *embeddable* output, so its
        // leading TOC always uses the plain `toc` class, matching Asciidoctor's
        // `convert_embedded` (its `preamble` placement still honors
        // `toc-class`). Standalone output uses the document's `toc-class`,
        // which the side-column placements set to `toc2`.
        TocMode::Auto | TocMode::Left | TocMode::Right | TocMode::Top | TocMode::Bottom
            if !standalone =>
        {
            render_toc(document, &header.attributes, "toc")
        }

        TocMode::Auto
        | TocMode::Left
        | TocMode::Right
        | TocMode::Top
        | TocMode::Bottom
        | TocMode::Preamble => render_toc(document, &header.attributes, header.toc_class()),

        // `TocMode` is non-exhaustive; a placement this renderer does not know
        // emits no TOC.
        _ => String::new(),
    };

    let icontype = icontype_from_icons(&header.attributes).map(Cow::into_owned);

    let mut renderer = Renderer {
        out: String::new(),
        header: Some(header),
        custom_stylesheet,
        standalone,
        toc_mode,
        toc_html,
        cell_toc: None,
        attributes: Attributes::over(&header.attributes),
        parse_attributes: Attributes::over(&header.attributes),
        pending_entries: vec![],
        locked: HashSet::new(),
        source_highlighter: Highlighter::from_attributes(&header.attributes),
        default_icontype: icontype.as_deref().unwrap_or("png"),
        svg_below_secure: !header.attributes.safe_mode_at_least(SafeMode::Secure),
        files,
        image_targets,
        source_locations,
    };
    renderer.document(header);

    // Asciidoctor joins the lines of its output, so nothing follows the last
    // one. Drop only the line feed that the line-oriented renderer left there:
    // any other belongs to the content.
    if renderer.out.ends_with('\n') {
        renderer.out.pop();
    }
    renderer.out
}

/// The STEM notation a stem block renders in, selecting its block math
/// delimiter pair (Asciidoctor's `BLOCK_MATH_DELIMITERS`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum StemType {
    /// AsciiMath, delimited by `\$ … \$`.
    AsciiMath,

    /// LaTeX math, delimited by `\[ … \]`.
    LatexMath,
}

impl StemType {
    /// Maps a `stem`-attribute or block-style value to a STEM type, mirroring
    /// Asciidoctor's `STEM_TYPE_ALIASES` (`latexmath`/`latex`/`tex` select
    /// LaTeX; every other value, including an absent one, selects AsciiMath).
    fn from_value(value: &str) -> Self {
        match value {
            "latexmath" | "latex" | "tex" => Self::LatexMath,
            _ => Self::AsciiMath,
        }
    }

    /// The block math delimiter pair (`open`, `close`) this notation wraps its
    /// equation in.
    fn block_delimiters(self) -> (&'static str, &'static str) {
        match self {
            Self::AsciiMath => (r"\$", r"\$"),
            Self::LatexMath => (r"\[", r"\]"),
        }
    }
}

/// Rewrites the internal breaks of a multi-line AsciiMath equation, closing and
/// reopening the delimiter pair around each `<br>` so each expression stands
/// alone. Mirrors Asciidoctor's `StemBreakRx` pass (`/
/// *\\\n(?:\\?\n)*|\n\n+/`): a blank-line run or trailing-backslash line
/// continuation becomes `close`, one `<br>` per extra line break, then `open`
/// again.
fn rewrite_asciimath_breaks(equation: &str, open: &str, close: &str) -> String {
    let bytes = equation.as_bytes();
    let mut out = String::with_capacity(equation.len());
    let mut i = 0;
    let mut copied = 0;

    while let Some(&byte) = bytes.get(i) {
        if let Some(end) = match_stem_break(bytes, i) {
            out.push_str(equation.get(copied..i).unwrap_or_default());

            let matched = bytes.get(i..end).unwrap_or_default();
            let breaks = matched.iter().filter(|&&b| b == b'\n').count();
            out.push_str(close);
            for _ in 1..breaks {
                out.push_str("\n<br>");
            }
            out.push('\n');
            out.push_str(open);

            i = end;
            copied = end;
        } else if byte == b' ' {
            // No break follows this run of spaces, so none can start partway
            // through it either. Skip the whole run rather than rescanning it
            // from each of its spaces.
            while bytes.get(i) == Some(&b' ') {
                i += 1;
            }
        } else {
            i += 1;
        }
    }

    out.push_str(equation.get(copied..).unwrap_or_default());
    out
}

/// Matches one `StemBreakRx` occurrence starting at `start`, returning the byte
/// index just past it, or `None` when neither alternative matches there. The
/// first alternative is a line continuation (` *\\\n(?:\\?\n)*`); the second is
/// a run of two or more newlines (`\n\n+`).
fn match_stem_break(bytes: &[u8], start: usize) -> Option<usize> {
    // Alternative 1: optional spaces, a backslash + newline, then any run of
    // (optional backslash) + newline.
    let mut j = start;
    while bytes.get(j) == Some(&b' ') {
        j += 1;
    }

    if bytes.get(j) == Some(&b'\\') && bytes.get(j + 1) == Some(&b'\n') {
        j += 2;
        loop {
            let mut k = j;
            if bytes.get(k) == Some(&b'\\') {
                k += 1;
            }

            if bytes.get(k) == Some(&b'\n') {
                j = k + 1;
            } else {
                break;
            }
        }

        return Some(j);
    }

    // Alternative 2: two or more consecutive newlines.
    if bytes.get(start) == Some(&b'\n') && bytes.get(start + 1) == Some(&b'\n') {
        let mut j = start + 2;
        while bytes.get(j) == Some(&b'\n') {
            j += 1;
        }

        return Some(j);
    }

    None
}

/// The table-of-contents settings a nested AsciiDoc table cell resolves from
/// its *own* document, independent of the parent document's TOC. Unlike the
/// attributes that shape blocks, these are not inherited — the cell is a
/// standalone nested document, so its `toc`/`toclevels`/`toc-title`/`toc-class`
/// come from the cell body's own attributes (see
/// [`AsciiDocCell::toc_mode`](asciidoc_parser::blocks::AsciiDocCell::toc_mode)).
struct CellTocConfig {
    /// Where (and whether) the cell renders a table of contents.
    mode: TocMode,

    /// The deepest section level the cell's TOC includes (`toclevels`).
    levels: usize,

    /// The number of section levels that carry a number in the cell's TOC
    /// (`sectnumlevels`).
    sectnumlevels: usize,

    /// The cell's TOC title (`toc-title`).
    title: String,

    /// The CSS class of the cell's TOC container (`toc-class`).
    class: String,
}

/// The context a cell sub-renderer keeps so a `toc::[]` block macro inside the
/// cell can build its outline from the cell's own blocks — the block-slice
/// counterpart of the top-level document a [`Renderer`] otherwise reads its TOC
/// from. Held in [`Renderer::cell_toc`].
struct CellToc<'a> {
    /// The cell's parsed blocks, walked to build the outline.
    blocks: &'a [Block<'a>],

    /// The deepest section level included (`toclevels`), overridable per macro
    /// by a `levels=` attribute.
    toclevels: usize,

    /// The number of section levels that carry a number (`sectnumlevels`).
    sectnumlevels: usize,

    /// The cell's TOC title (`toc-title`), the macro's default title.
    title: String,

    /// The cell's TOC class (`toc-class`), the macro's default container class.
    class: String,
}

/// The markup that prefixes the text of the items of a checklist, each with its
/// trailing space.
#[derive(Clone, Copy)]
struct CheckboxMarkers {
    checked: &'static str,
    unchecked: &'static str,
}

/// Accumulates HTML as the document tree is walked.
struct Renderer<'a> {
    out: String,

    /// The document being rendered and its state at the end of its header, or
    /// `None` for a nested table-cell sub-renderer (which is handed a block
    /// slice rather than a `Document`). The `toc::[]` block macro reads it to
    /// build its outline.
    header: Option<&'a HeaderState<'a>>,

    /// The CSS to embed for a custom, embedded stylesheet, if the caller
    /// supplied any.
    custom_stylesheet: Option<&'a str>,

    /// Whether to emit the standalone document shell (`true`) or embedded,
    /// body-only output (`false`).
    standalone: bool,

    /// Whether to annotate each block's outermost container element with a
    /// `data-source-line="<n>"` attribute naming the line its
    /// [`Span`](asciidoc_parser::Span) reports
    /// ([`Options::source_locations`](crate::Options::source_locations)).
    /// `false` by default, so output parity with Asciidoctor is untouched.
    source_locations: bool,

    /// Where the document's table of contents is placed, or
    /// [`TocMode::Disabled`] when none is generated. Selects which placement
    /// site emits [`toc_html`](Self::toc_html).
    toc_mode: TocMode,

    /// The pre-rendered `<div id="toc">…</div>` block, or empty when the
    /// document generates no TOC (disabled or `macro` placement) or has no
    /// sections. Emitted at the single site selected by
    /// [`toc_mode`](Self::toc_mode).
    toc_html: String,

    /// The table-of-contents context for a nested AsciiDoc table cell, or
    /// `None` for a top-level document (which reads its TOC from
    /// [`document`](Self::document) instead). It carries the cell's parsed
    /// blocks and resolved `toc*` settings so a `toc::[]` block macro inside
    /// the cell can build its outline without a [`Document`].
    cell_toc: Option<CellToc<'a>>,

    /// The attribute values in effect at the block being rendered, which start
    /// as the header leaves them. As in Asciidoctor, an attribute entry in the
    /// body takes effect here when the block that follows it is rendered (see
    /// [`attribute_entry`](Self::attribute_entry)).
    attributes: Attributes<'a>,

    /// The attribute values that apply to what Asciidoctor settles while it
    /// *parses* a block: the default source language, the default STEM notation
    /// and the tab size, and also what an AsciiDoc table cell inherits. An
    /// attribute entry takes effect here at once.
    ///
    /// This differs from [`attributes`](Self::attributes) only after an entry
    /// that no block in its container follows. Asciidoctor discards such an
    /// entry when it converts the document, but not when it parses it.
    parse_attributes: Attributes<'a>,

    /// The attribute entries that wait for the next block to take effect in
    /// [`attributes`](Self::attributes).
    pending_entries: Vec<(String, InterpretedValue)>,

    /// In an AsciiDoc table cell, the attributes that its entries try to assign
    /// but that keep the value from the parent document (see
    /// [`locked_in_cell`]).
    locked: HashSet<String>,

    /// The active client-side syntax highlighter (`highlightjs`/`prettify`),
    /// resolved once from the `source-highlighter` attribute at the end of the
    /// header. It selects the CSS classes on each source block's
    /// `<pre>`/`<code>` and drives the CDN `<link>`/`<script>` injected into
    /// the document shell.
    source_highlighter: Option<Highlighter>,

    /// The file extension of icon images when `icontype` is not set: `png`, or
    /// the one that `icons` gives (see [`icontype_from_icons`]).
    default_icontype: &'a str,

    /// Whether the document's safe mode is below `Secure` (see
    /// [`Attributes::safe_mode_at_least`]). It gates the SVG `interactive` and
    /// `inline` referencing of a block image: an `opts=interactive` SVG renders
    /// as an `<object>` (and an `opts=inline` SVG as an embedded `<svg>`) only
    /// below `Secure`, and as a plain `<img>` at `Secure` or above (the API
    /// default), matching Asciidoctor. A document-less sub-renderer (an
    /// AsciiDoc table cell) inherits this from its parent.
    svg_below_secure: bool,

    /// Reads the files that the renderer needs: a block image's inline-embedded
    /// SVG (`image::…[opts=inline]`), and the images and image-mode icons
    /// embedded under `data-uri`. Inherited by a document-less sub-renderer (an
    /// AsciiDoc table cell) so its block images embed the same way.
    files: &'a FileReader,

    /// Maps the targets of block images to URLs, if the caller supplied a
    /// resolver. A sub-renderer inherits this too.
    image_targets: Option<&'a dyn ImageTargetResolver>,
}

impl<'a> Renderer<'a> {
    /// Appends a line of markup followed by a newline, matching Asciidoctor's
    /// convention of one element per line with no indentation.
    fn line(&mut self, s: &str) {
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// Emits the document. In standalone mode this is the complete document —
    /// the `<head>` preamble, the `<div id="header">`, the `<div id="content">`
    /// body, and the footer; in embedded mode it is the body-only output
    /// emitted by [`embedded_document`](Self::embedded_document).
    fn document(&mut self, header: &'a HeaderState<'a>) {
        let document = header.document;
        let attributes = &header.attributes;

        // The `inline` doctype converts a fragment, not a document: it emits
        // only the first block's inline content, ignoring the standalone /
        // embedded distinction entirely.
        if attribute_str(attributes, "doctype").as_deref() == Some("inline") {
            self.inline_document(document);
            return;
        }

        if !self.standalone {
            self.embedded_document(header);
            return;
        }

        // `lang` and the doctype (which drives `<body class>`) come from
        // resolved document attributes, defaulting to Asciidoctor's `en` /
        // `article`. The footer's "Last updated" timestamp still needs a
        // docdatetime the caller supplies, so it stays deferred.
        let lang = if attributes.is_set("nolang") {
            String::new()
        } else {
            let lang = attributes.text_if_set("lang");
            let lang = escape_quote(lang.as_deref().unwrap_or("en"));
            format!(" lang=\"{lang}\"")
        };
        let doctype = attribute_str(attributes, "doctype").unwrap_or_else(|| "article".to_string());

        self.line("<!DOCTYPE html>");
        self.line(&format!("<html{lang}>"));
        self.line("<head>");
        self.line("<meta charset=\"UTF-8\">");
        self.line("<meta http-equiv=\"X-UA-Compatible\" content=\"IE=edge\">");
        self.line("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">");

        // As in Asciidoctor, `reproducible` does not affect this: the same
        // version writes the same element.
        self.line(&format!(
            "<meta name=\"generator\" content=\"asciidoc-html5 {}\">",
            env!("CARGO_PKG_VERSION")
        ));

        // Document metadata, matching Asciidoctor's `<head>` order: `app-name`
        // (as `application-name`), then `description` and `keywords`, the
        // joined `authors`, and finally `copyright`. The parser has already
        // applied header substitutions to these values (special characters
        // escaped) — they are emitted verbatim except for a final
        // `escape_quote` pass, so an `app-name`/`copyright` of `<script>`
        // reaches the page as `&lt;script&gt;`, not as live markup. The author
        // names are prepared as for the byline, and lose any live tags.
        //
        // `specialcharacters` escapes `&`, `<`, and `>` but — matching
        // Asciidoctor — never a plain double quote, so a value such as
        // `:app-name: bar"baz` would otherwise let `"` break out of the
        // double-quoted `content="…"` attribute it's interpolated into. This
        // crate closes that gap with `escape_quote` (quote-only, so it doesn't
        // double-escape the entities `specialcharacters` already produced) even
        // though Asciidoctor's own `html5.rb` does not: an author who controls
        // these attributes already has strictly stronger injection tools
        // (passthroughs) in any safe mode — safe mode gates file/network
        // access, not HTML output — so this is deliberate hardening rather than
        // a closed security boundary, and a documented, intentional divergence
        // from the parity oracle (see `html5/ARCHITECTURE.md`).
        self.meta(attributes, "app-name", "application-name");
        self.meta(attributes, "description", "description");
        self.meta(attributes, "keywords", "keywords");
        if let Some(authors) = attributes.text_if_set("authors") {
            // Mirror Asciidoctor's `html5.rb`: take the `authors` attribute,
            // run the replacements step on it as on the names in the byline,
            // then remove (rather than escape) any tags, which can only come
            // from markup the author meant to be live, such as a `pass:[…]`
            // macro. As with the values above, `escape_quote` then covers the
            // one character that is still literal.
            let authors = escape_quote(&strip_tags(&author_replacements(&authors)));
            self.line(&format!("<meta name=\"author\" content=\"{authors}\">"));
        }
        self.meta(attributes, "copyright", "copyright");

        // A `favicon` link sits right after the copyright meta and before the
        // `<title>`, matching Asciidoctor's placement. An unset `favicon`
        // (including an explicit `:favicon!:`) emits nothing; a bare
        // `:favicon:` (no value) defaults to `favicon.ico` typed
        // `image/x-icon`; any other value is used verbatim as the
        // `href`, with the type derived from its file extension (`.ico`
        // maps to `image/x-icon`; anything else becomes `image/<ext>`,
        // with no extension also falling back to `image/x-icon`).
        // `favicon` is an attribute entry like the metas above, so both `href`
        // and the extension-derived `icon_type` get the same `escape_quote`
        // pass before landing in their double-quoted attributes.
        if let Some((href, icon_type)) = favicon_link(attributes) {
            let href = escape_quote(&href);
            let icon_type = escape_quote(&icon_type);
            self.line(&format!(
                "<link rel=\"icon\" type=\"{icon_type}\" href=\"{href}\">"
            ));
        }

        // The <title> element can't carry markup, so it uses the sanitized
        // doctitle — header substitutions applied (special characters escaped)
        // and any rendered markup (`*bold*`, an inline image) stripped down to
        // plain text — matching Asciidoctor's `Document#doctitle(sanitize:
        // true)`. The <h1> doctitle below keeps the unsanitized form. HTML
        // requires the element, so a document without a title gets one from
        // elsewhere.
        let title = document
            .doctitle_sanitized()
            .unwrap_or_else(|| fallback_title(document, attributes));
        self.line(&format!("<title>{title}</title>"));

        // Asciidoctor embeds its default stylesheet (and the web-font link it
        // relies on) into the `<head>` of a standalone document, right after
        // the `<title>`. This renderer always produces standalone output, so it
        // does the same unless the document opts out.
        self.stylesheet(attributes);

        // Under `:icons: font`, the Font Awesome stylesheet `<link>` the icon
        // glyphs depend on sits right after the primary stylesheet, matching
        // Asciidoctor's placement (before the syntax highlighter's `<head>`).
        self.iconfont_head(attributes);

        // The active syntax highlighter's `<head>` docinfo (its stylesheet
        // `<link>`) sits after the stylesheet and before the head docinfo,
        // matching Asciidoctor's placement.
        self.highlighter_head(attributes);

        // Head docinfo is appended to the bottom of the `<head>`, below the
        // default stylesheet, matching Asciidoctor.
        self.docinfo(header.docinfo(DocinfoLocation::Head));

        self.line("</head>");

        // The document's id (see [`HeaderState::id`]) and the role(s) on the
        // document title (the `[#id.role]` shorthand, or the bracketed `[[id]]`
        // anchor form, above the doctitle) move onto the standalone `<body>`:
        // the id becomes `id="…"` and each role is appended to the doctype
        // class, matching Asciidoctor's `<body id="idname" class="article
        // rolename">`.
        let title = document.header();
        let id_attr = id_attribute(header.id().as_deref());

        let mut classes = doctype;

        // An automatically placed TOC (`auto`/`left`/`right`/`top`/`bottom`)
        // whose `toc-class` is set adds `<toc-class> toc-<toc-position>` to the
        // `<body>` class — the positional placements set `toc-class` to `toc2`,
        // driving the fixed-column styling. This mirrors Asciidoctor's `<body>`
        // classes; a plain `:toc:` (auto, no `toc-class`) leaves the class list
        // untouched.
        if !self.toc_html.is_empty()
            && matches!(
                self.toc_mode,
                TocMode::Auto | TocMode::Left | TocMode::Right | TocMode::Top | TocMode::Bottom
            )
            && attributes.has("toc-class")
        {
            let position =
                attribute_str(attributes, "toc-position").unwrap_or_else(|| "header".into());
            classes.push(' ');
            classes.push_str(header.toc_class());
            classes.push_str(" toc-");
            classes.push_str(&position);
        }

        for role in title.roles() {
            classes.push(' ');
            classes.push_str(role);
        }

        self.line(&format!(
            "<body{} class=\"{}\">",
            id_attr,
            escape_quote(&classes)
        ));

        // Header docinfo is inserted immediately before the header `<div>`,
        // whether or not the header itself is suppressed by `noheader` — this
        // is what lets a docinfo header replace the default one.
        self.docinfo(header.docinfo(DocinfoLocation::Header));

        // The `max-width` attribute constrains the body width by adding an
        // inline `style="max-width: …;"` to each of the standalone layout's
        // container divs (`#header`, `#content`, `#footnotes`, `#footer`),
        // matching Asciidoctor's `html5` backend.
        let max_width = max_width_style(attributes);
        let cdn_base_url = cdn_base_url(attributes);

        // The header is suppressed by `noheader`.
        if !attributes.is_set("noheader") {
            self.header(header, &max_width);
        }

        self.line(&format!("<div id=\"content\"{max_width}>"));
        self.content(document.child_blocks());
        self.line("</div>");

        // The footnotes block sits between the content and the footer, matching
        // Asciidoctor's standalone layout.
        self.footnotes(document, &max_width);

        // Asciidoctor converts the body before it reaches the footer, so from
        // here on the attributes are those the body leaves.

        // The footer is suppressed by `nofooter`. Its text carries two optional
        // lines, matching Asciidoctor's html5 footer: a "{version-label}
        // {revnumber}" line when the document has a revision number, and a
        // "{last-update-label} {docdatetime}" line (the "Last updated …" stamp)
        // unless the document is `reproducible`.
        if !self.attributes.is_set("nofooter") {
            self.line(&format!("<div id=\"footer\"{max_width}>"));
            self.line("<div id=\"footer-text\">");

            // The version line, gated on `revnumber` like Asciidoctor. The
            // `version-label` intrinsic defaults to "Version"; a trailing
            // `<br>` separates it from the "Last updated" line that
            // may follow.
            if let Some(revnumber) = self.attributes.text_if_set("revnumber") {
                let version_label =
                    attribute_str(&self.attributes, "version-label").unwrap_or_default();
                self.line(&format!("{version_label} {revnumber}<br>"));
            }

            // The "Last updated" line, gated on the `last-update-label`
            // intrinsic (defaulting to "Last updated", unset to drop the line)
            // and suppressed by `reproducible` so reproducible builds omit the
            // volatile timestamp.
            if !self.attributes.is_set("reproducible") {
                if let Some(label) = self.attributes.text_if_set("last-update-label") {
                    let docdatetime =
                        attribute_str(&self.attributes, "docdatetime").unwrap_or_default();
                    self.line(&format!("{label} {docdatetime}"));
                }
            }

            self.line("</div>");
            self.line("</div>");
        }

        // The active syntax highlighter's `<footer>` docinfo (the scripts that
        // load and run the highlighter) is emitted after the footer `<div>`,
        // matching Asciidoctor — where JavaScript loads at the end of the body.
        self.highlighter_footer();

        // When STEM is active, the MathJax loader follows the highlighter
        // scripts and precedes any footer docinfo, matching Asciidoctor's
        // ordering in `convert_document`.
        self.mathjax_footer(&cdn_base_url);

        // Footer docinfo is inserted immediately after the footer `<div>`,
        // again whether or not the footer itself is suppressed by
        // `nofooter`.
        self.docinfo(&header.footer_docinfo(&self.attributes));

        self.line("</body>");
        self.line("</html>");
    }

    /// Emits the `<meta>` element `element` with the value of the attribute
    /// `name`, if that is set. As in Asciidoctor, an empty value gives an empty
    /// `content`.
    fn meta(&mut self, attributes: &Attributes<'_>, name: &str, element: &str) {
        if let Some(value) = attributes.text_if_set(name) {
            let value = escape_quote(&value);
            self.line(&format!("<meta name=\"{element}\" content=\"{value}\">"));
        }
    }

    /// Emits embedded, body-only output: the converted document body with no
    /// shell, stylesheet, or header/footer frame.
    ///
    /// Matching Asciidoctor's embeddable output, the doctitle is emitted as a
    /// bare `<h1>` only when the title is enabled — never wrapped in
    /// `<div id="header">` and never accompanied by the author or revision
    /// details, which an embedded document does not show. The body itself is
    /// not wrapped in `<div id="content">`.
    ///
    /// The title is off by default (see [`HeaderState::show_title`]).
    fn embedded_document(&mut self, header: &'a HeaderState<'a>) {
        let document = header.document;

        // As in the standalone header, this is the title of the document
        // itself, which a `title` attribute does not change.
        if let Some(title) = document.header().title().filter(|_| header.show_title()) {
            let id = id_attribute(header.id().as_deref());
            self.line(&format!("<h1{id}>{title}</h1>"));
        }

        // An `auto`/`left`/`right`/`top`/`bottom` TOC leads the embedded body,
        // ahead of the content, matching Asciidoctor's embeddable output. A
        // `preamble` TOC is instead emitted within the preamble itself (see
        // [`preamble`]), so it is excluded here.
        //
        // The side-column placement (`left`/`right`) isn't available in
        // embeddable output, which lacks the standalone frame and CSS that
        // layout needs, so this leading TOC uses the plain `toc` class,
        // regardless of `toc-position` or a custom `toc-class` (matching
        // Asciidoctor's `convert_embedded`, which hardcodes `class="toc"`). The
        // class was already resolved when `toc_html` was built, so it is
        // emitted as-is here.
        if matches!(
            self.toc_mode,
            TocMode::Auto | TocMode::Left | TocMode::Right | TocMode::Top | TocMode::Bottom
        ) && !self.toc_html.is_empty()
        {
            self.line(&self.toc_html.clone());
        }

        self.blocks(document.child_blocks());

        // Embedded output still carries the footnotes block, matching
        // Asciidoctor's `convert_embedded`, which does not apply `max-width`
        // to it.
        self.footnotes(document, "");
    }

    /// Emits the document-level footnotes block — Asciidoctor's `#footnotes`
    /// section listing every registered footnote's definition, each linking
    /// back to its reference — when the document has footnotes and they are not
    /// suppressed by the `nofootnotes` attribute.
    ///
    /// Each footnote's [`text`](asciidoc_parser::document::FootnoteEntry::text) is
    /// already a substituted inline HTML fragment (with cross references
    /// resolved once the document's references are), so it is emitted verbatim,
    /// like all other block content.
    fn footnotes(&mut self, document: &Document, max_width: &str) {
        let footnotes = document.catalog().footnotes();
        if footnotes.is_empty() || self.attributes.is_set("nofootnotes") {
            return;
        }

        // The document-level footnotes block picks up the `max-width`
        // constraint like the other standalone container divs; the
        // cell-local block (which has no document to read the attribute
        // from) never does.
        self.footnotes_block(footnotes, max_width);
    }

    /// Emits the `#footnotes` block for the given footnotes — the `<div
    /// id="footnotes"><hr>` frame followed by one `<div class="footnote"
    /// id="_footnotedef_N">` definition per footnote, each linking back to its
    /// reference.
    ///
    /// This is shared between the document-level [`footnotes`](Self::footnotes)
    /// block and the cell-local block an AsciiDoc (`a`) table cell renders from
    /// its own footnote registry. The caller is responsible for the emptiness
    /// and `nofootnotes` checks; this assumes there is at least one footnote to
    /// list. `max_width` is the ` style="max-width: …;"` fragment for the
    /// standalone `#footnotes` div (empty for the cell-local block).
    fn footnotes_block(&mut self, footnotes: &[FootnoteEntry], max_width: &str) {
        self.line(&format!("<div id=\"footnotes\"{max_width}>"));
        self.line("<hr>");

        for footnote in footnotes {
            let index = &footnote.index;
            self.line(&format!(
                "<div class=\"footnote\" id=\"_footnotedef_{index}\">"
            ));
            self.line(&format!(
                "<a href=\"#_footnoteref_{index}\">{index}</a>. {text}",
                text = footnote.text
            ));
            self.line("</div>");
        }

        self.line("</div>");
    }

    /// Emits the output for the `inline` doctype: the inline content of the
    /// document's *first* block, on its own line, with no block wrapper and no
    /// document shell.
    ///
    /// This mirrors Asciidoctor's inline doctype, which "converts a single
    /// paragraph, verbatim, or raw block" — the block kinds that expose
    /// rendered inline content ([`IsBlock::rendered_content`]). When the
    /// first block is one of those, its content (already substituted by the
    /// parser) is emitted directly; when it is anything else — a compound
    /// block, a list, a section — there is no inline candidate, and this
    /// emits nothing. (Asciidoctor additionally logs a warning and returns
    /// `nil` in that case; this crate has no logger, so it produces the
    /// empty output without the warning.) Any blocks after the first are
    /// ignored, as in Asciidoctor.
    fn inline_document(&mut self, document: &Document) {
        if let Some(content) = document
            .child_blocks()
            .next()
            .and_then(|block| block.rendered_content())
        {
            self.line(content);
        }
    }

    /// Emits `<div id="header">` with the `<h1>` doctitle and, when present,
    /// the author and revision details block and an automatically placed table
    /// of contents. `max_width` is the ` style="max-width: …;"` fragment
    /// applied to the opening `<div id="header">` when the `max-width`
    /// attribute is set.
    ///
    /// As in Asciidoctor, the element is there even if it has no content, and a
    /// document without a title does not show its details.
    fn header(&mut self, state: &HeaderState<'_>, max_width: &str) {
        let attributes = &state.attributes;
        let header: &Header<'_> = state.document.header();

        // A standalone document shows its title as the header `<h1>` by
        // default; the resolved `showtitle`/`notitle` toggle (see
        // [`HeaderState::show_title`]) suppresses it. (`noheader`, which drops
        // the whole header, is handled by the caller.) This is the section
        // title, matching Asciidoctor's `node.header.title` — not the
        // effective `doctitle`, so a `title` attribute entry (which overrides
        // only the HTML `<title>` element) does not change the `<h1>`.
        let title = header.title().filter(|_| state.show_title());

        // The byline is driven entirely by resolved attributes, matching
        // Asciidoctor's `html5` backend: the authors (from the author line *or*
        // the `author`/`author_N` attribute entries) and the `revnumber`,
        // `revdate`, and `revremark` document attributes (set by the revision
        // line *or* by attribute entries).
        let mut authors: Vec<(String, Option<Cow<'_, str>>)> = byline_author_names(header)
            .into_iter()
            .zip(header.authors())
            .map(|(name, author)| (name, author.email().map(Cow::Borrowed)))
            .collect();

        // The parser counts no author if `author` is set to nothing, but
        // Asciidoctor's byline then has one whose name is empty.
        if authors.is_empty() && attributes.is_set("author") {
            authors.push((String::new(), attributes.text_if_set("email")));
        }

        let revnumber = attributes.text_if_set("revnumber");
        let revdate = attributes.text_if_set("revdate");
        let revremark = attributes.text_if_set("revremark");
        let has_details = header.title().is_some()
            && (!authors.is_empty()
                || revnumber.is_some()
                || revdate.is_some()
                || revremark.is_some());

        // An `auto`/`left`/`right`/`top`/`bottom` TOC is emitted inside the
        // header, after the details, matching Asciidoctor's `html5` backend.
        let header_toc = matches!(
            self.toc_mode,
            TocMode::Auto | TocMode::Left | TocMode::Right | TocMode::Top | TocMode::Bottom
        ) && !self.toc_html.is_empty();

        self.line(&format!("<div id=\"header\"{max_width}>"));

        if let Some(title) = title {
            self.line(&format!("<h1>{title}</h1>"));
        }

        if has_details {
            self.line("<div class=\"details\">");

            for (index, (name, email)) in authors.iter().enumerate() {
                let suffix = if index == 0 {
                    String::new()
                } else {
                    (index + 1).to_string()
                };

                self.line(&format!(
                    "<span id=\"author{suffix}\" class=\"author\">{name}</span><br>",
                ));
                if let Some(email) = email {
                    // This may be a URL instead of an email address. The macros
                    // substitution turns either one into a link, and leaves
                    // anything else as text. The parser has already escaped the
                    // special characters of a value from the document. As in
                    // Asciidoctor, one from the caller is used as it is.
                    let email = state.document.apply_substitutions(
                        &Parser::default(),
                        email,
                        &SubstitutionGroup::Custom(vec![SubstitutionStep::Macros]),
                    );
                    self.line(&format!(
                        "<span id=\"email{suffix}\" class=\"email\">{email}</span><br>",
                    ));
                }
            }

            if let Some(revnumber) = &revnumber {
                // Asciidoctor prefixes the revision number with the lowercased
                // `version-label` (default "Version", empty when unset) and
                // appends a comma when a revision date follows.
                let version_label = attribute_str(attributes, "version-label")
                    .unwrap_or_default()
                    .to_lowercase();

                let comma = if revdate.is_some() { "," } else { "" };
                self.line(&format!(
                    "<span id=\"revnumber\">{version_label} {revnumber}{comma}</span>"
                ));
            }
            if let Some(revdate) = &revdate {
                self.line(&format!("<span id=\"revdate\">{revdate}</span>"));
            }
            if let Some(revremark) = &revremark {
                self.line(&format!("<br><span id=\"revremark\">{revremark}</span>"));
            }

            self.line("</div>");
        }

        if header_toc {
            self.line(&self.toc_html.clone());
        }

        self.line("</div>");
    }

    /// Emits the resolved docinfo `content` for a location, if any.
    ///
    /// Docinfo is auxiliary content the caller supplies from *docinfo files*
    /// (via a [`DocinfoFileHandler`]) and AsciiDoc injects verbatim into fixed
    /// positions of the output: the bottom of the `<head>`
    /// ([`Head`](DocinfoLocation::Head)), immediately before the header `<div>`
    /// ([`Header`](DocinfoLocation::Header)), and immediately after the footer
    /// `<div>` ([`Footer`](DocinfoLocation::Footer)). The parser has already
    /// selected the applicable files (per the `docinfo` attribute),
    /// concatenated them, and applied `docinfosubs` substitutions, so this
    /// crate only places the resulting fragment. An empty result emits
    /// nothing.
    ///
    /// [`DocinfoFileHandler`]: asciidoc_parser::parser::DocinfoFileHandler
    fn docinfo(&mut self, content: &str) {
        if !content.is_empty() {
            self.line(content);
        }
    }

    /// Emits the Font Awesome stylesheet `<link>` that font-based icons
    /// (`:icons: font`) depend on, matching Asciidoctor's `html5` backend (the
    /// block right after the primary stylesheet). Nothing is emitted unless the
    /// resolved `icons` attribute is `font` — the same gate the admonition,
    /// callout, and inline-icon markup use, so the glyphs and the font that
    /// draws them are always emitted together.
    ///
    /// With `iconfont-remote` set (the default), the link points at a CDN: an
    /// `iconfont-cdn` attribute overrides the URL outright, otherwise it is
    /// `{cdn}/font-awesome/{version}/css/font-awesome.min.css`, where `{cdn}`
    /// follows `asset-uri-scheme` ([`cdn_base_url`]) and `{version}` is
    /// [`FONT_AWESOME_VERSION`]. With `iconfont-remote` unset
    /// (`:iconfont-remote!:`), the link is a local `{iconfont-name}.css`
    /// (default `font-awesome`) resolved against `stylesdir` by
    /// [`web_path`], so no remote resource is referenced.
    ///
    /// Following the resolved `icons` value keeps this consistent with the icon
    /// markup: `icons` is locked against the document at `Secure` (in
    /// `Options::apply`, matching Asciidoctor), so the link, like the markup,
    /// is attribute-driven rather than gated a second time in the renderer
    /// — mirroring how the syntax highlighter's CDN `<link>` follows its
    /// (safe-mode-locked) attribute.
    fn iconfont_head(&mut self, attributes: &Attributes<'_>) {
        if attributes.text("icons").as_deref() != Some("font") {
            return;
        }

        let href = if attributes.is_set("iconfont-remote") {
            let cdn = attributes.text_if_set("iconfont-cdn");
            cdn.map(Cow::into_owned).unwrap_or_else(|| {
                format!(
                    "{}/font-awesome/{FONT_AWESOME_VERSION}/css/font-awesome.min.css",
                    cdn_base_url(attributes)
                )
            })
        } else {
            let name = attribute_str(attributes, "iconfont-name")
                .unwrap_or_else(|| "font-awesome".to_string());
            let stylesdir = attribute_str(attributes, "stylesdir").unwrap_or_default();

            web_path(&format!("{name}.css"), &stylesdir)
        };

        self.line(&format!(
            "<link rel=\"stylesheet\" href=\"{}\">",
            escape_quote(&href)
        ));
    }

    /// Emits the active client-side highlighter's `<head>` docinfo — the
    /// stylesheet `<link>` — matching Asciidoctor's `docinfo :head`.
    ///
    /// `highlightjs` links its theme stylesheet
    /// (`{highlightjsdir}/styles/{highlightjs-theme}.min.css`, default theme
    /// `github`); `prettify` links its theme stylesheet
    /// (`{prettifydir}/{prettify-theme}.min.css`, default theme `prettify`),
    /// or, when `prettify-theme` is itself an `http(s)` URL, that URL
    /// directly.
    fn highlighter_head(&mut self, attributes: &Attributes<'_>) {
        let href = match self.source_highlighter {
            // No client-side highlighter, and the server-side ones
            // (`coderay`/`pygments`/`rouge`) are not supported — they emit no
            // stylesheet docinfo here — so there is nothing to link.
            None => return,

            Some(Highlighter::HighlightJs) => {
                let theme = attribute_str(attributes, "highlightjs-theme")
                    .unwrap_or_else(|| "github".to_string());

                format!(
                    "{}/styles/{}.min.css",
                    highlightjs_dir(attributes),
                    escape_quote(&theme)
                )
            }

            Some(Highlighter::Prettify) => {
                let theme = attribute_str(attributes, "prettify-theme")
                    .unwrap_or_else(|| "prettify".to_string());

                if theme.starts_with("http://") || theme.starts_with("https://") {
                    escape_quote(&theme)
                } else {
                    format!(
                        "{}/{}.min.css",
                        prettify_dir(attributes),
                        escape_quote(&theme)
                    )
                }
            }
        };

        self.line(&format!("<link rel=\"stylesheet\" href=\"{href}\">"));
    }

    /// Emits the active client-side highlighter's `<footer>` docinfo — the
    /// scripts that load and run the highlighter — matching Asciidoctor's
    /// `docinfo :footer`.
    ///
    /// `highlightjs` loads the core script, then one script per
    /// `highlightjs-languages` entry, then an inline initializer;
    /// `prettify` loads its single `run_prettify.min.js`.
    fn highlighter_footer(&mut self) {
        match self.source_highlighter {
            None => {}

            Some(Highlighter::HighlightJs) => {
                let base = highlightjs_dir(&self.attributes);
                let mut footer = format!("<script src=\"{base}/highlight.min.js\"></script>\n");

                // Each comma-separated `highlightjs-languages` entry loads an
                // extra language pack (Ruby `lstrip`s the leading whitespace).
                if let Some(languages) = attribute_str(&self.attributes, "highlightjs-languages") {
                    for language in languages.split(',') {
                        let language = language.trim_start();
                        if language.is_empty() {
                            continue;
                        }

                        footer.push_str(&format!(
                            "<script src=\"{base}/languages/{}.min.js\"></script>\n",
                            escape_quote(language)
                        ));
                    }
                }

                footer.push_str(
                    "<script>\n\
                     if (!hljs.initHighlighting.called) {\n  \
                     hljs.initHighlighting.called = true\n  \
                     ;[].slice.call(document.querySelectorAll('pre.highlight > code[data-lang]'))\
                     .forEach(function (el) { hljs.highlightBlock(el) })\n\
                     }\n\
                     </script>",
                );

                self.line(&footer);
            }

            Some(Highlighter::Prettify) => {
                self.line(&format!(
                    "<script src=\"{}/run_prettify.min.js\"></script>",
                    prettify_dir(&self.attributes)
                ));
            }
        }
    }

    /// Emits the MathJax loader that renders STEM expressions client-side,
    /// mirroring the `stem`-guarded block of Asciidoctor's `convert_document`.
    ///
    /// The loader is emitted only when the `stem` attribute is set, and only
    /// for standalone output (embedded output carries no document shell). It
    /// pairs a `text/x-mathjax-config` stanza — which teaches MathJax the
    /// custom delimiters this converter emits (`\(…\)`/`\[…\]` for LaTeX,
    /// `\$…\$` for AsciiMath) and promotes AsciiMath block equations to
    /// display mode — with the CDN `<script>` that loads MathJax itself.
    ///
    /// The `eqnums` attribute controls TeX equation numbering: absent, it
    /// defaults to `none`; `none` and `all` stand for themselves; anything
    /// else, an empty value included, becomes `AMS`.
    fn mathjax_footer(&mut self, cdn_base_url: &str) {
        if !self.attributes.is_set("stem") {
            return;
        }

        // Asciidoctor writes any other value into the script as it is. HTML
        // escapes have no effect inside a script, so only the values that
        // MathJax knows are written here. MathJax itself compares the value
        // with `none` and `all` only and numbers as for `AMS` otherwise, so the
        // equations look the same either way.
        let eqnums = match &*self.attributes.value("eqnums") {
            InterpretedValue::Unset => "none",
            InterpretedValue::Value(value) if value == "none" => "none",
            InterpretedValue::Value(value) if value == "all" => "all",
            _ => "AMS",
        };

        self.line(&format!(
            "<script type=\"text/x-mathjax-config\">\n\
             MathJax.Hub.Config({{\n  \
             messageStyle: \"none\",\n  \
             tex2jax: {{\n    \
             inlineMath: [[\"\\\\(\", \"\\\\)\"]],\n    \
             displayMath: [[\"\\\\[\", \"\\\\]\"]],\n    \
             ignoreClass: \"nostem|nolatexmath\"\n  \
             }},\n  \
             asciimath2jax: {{\n    \
             delimiters: [[\"\\\\$\", \"\\\\$\"]],\n    \
             ignoreClass: \"nostem|noasciimath\"\n  \
             }},\n  \
             TeX: {{ equationNumbers: {{ autoNumber: \"{eqnums}\" }} }}\n\
             }})\n\
             MathJax.Hub.Register.StartupHook(\"AsciiMath Jax Ready\", function () {{\n  \
             MathJax.InputJax.AsciiMath.postfilterHooks.Add(function (data, node) {{\n    \
             if ((node = data.script.parentNode) && (node = node.parentNode) && node.classList.contains(\"stemblock\")) {{\n      \
             data.math.root.display = \"block\"\n    \
             }}\n    \
             return data\n  \
             }})\n\
             }})\n\
             </script>\n\
             <script src=\"{}/mathjax/{MATHJAX_VERSION}/MathJax.js?config=TeX-MML-AM_CHTML\"></script>",
            cdn_base_url
        ));
    }

    /// Emits the stylesheet portion of the `<head>`, mirroring Asciidoctor's
    /// `html5` backend.
    ///
    /// Which stylesheet applies is keyed off the `stylesheet` attribute:
    ///
    /// - Absent, set with no value, empty, or `DEFAULT` (Asciidoctor's
    ///   `DEFAULT_STYLESHEET_KEYS`): the default stylesheet — the Google Fonts
    ///   `<link>` plus either an inline `<style>` or, under `linkcss`, a
    ///   `<link>` to `./asciidoctor.css`.
    /// - Explicitly unset (`:stylesheet!:`): no stylesheet block at all.
    /// - Any other value: a *custom* stylesheet, handled by
    ///   [`custom_stylesheet`](Self::custom_stylesheet).
    fn stylesheet(&mut self, attributes: &Attributes<'_>) {
        // Explicitly unset (`:stylesheet!:`): no stylesheet block at all.
        if stylesheet_disabled(attributes) {
            return;
        }

        // A custom stylesheet: link to it, or embed CSS the caller supplied /
        // that was read from disk.
        if let Some(value) = custom_stylesheet_value(attributes) {
            self.custom_stylesheet(attributes, &value);
            return;
        }

        // Otherwise the default stylesheet applies (absent, `Set`, empty, or
        // `DEFAULT`).

        self.webfonts_link(attributes);

        if links_stylesheet(attributes) {
            // Asciidoctor links the default stylesheet under its public name
            // `asciidoctor.css`, normalized to a web path against `stylesdir`
            // (the same join a custom stylesheet's link uses) — so with no
            // `stylesdir` the href is `./asciidoctor.css`, and under
            // `stylesdir=css` it becomes `./css/asciidoctor.css`.
            let stylesdir = attribute_str(attributes, "stylesdir").unwrap_or_default();
            let href = web_path(DEFAULT_STYLESHEET_NAME, &stylesdir);
            self.line(&format!(
                "<link rel=\"stylesheet\" href=\"{}\">",
                escape_quote(&href)
            ));
        } else {
            // The template is `<style>\n{data}\n</style>`, where `data` is the
            // stylesheet with a single trailing newline chomped, so no blank
            // line separates the CSS from the closing tag.
            self.line("<style>");
            self.line(
                DEFAULT_STYLESHEET
                    .strip_suffix('\n')
                    .unwrap_or(DEFAULT_STYLESHEET),
            );
            self.line("</style>");
        }
    }

    /// Emits the stylesheet block for a *custom* `stylesheet` value.
    ///
    /// Unlike the default stylesheet, no web-font `<link>` is emitted —
    /// matching Asciidoctor, which loads the web fonts only for its own
    /// default stylesheet. Then:
    ///
    /// - Under `linkcss` (which the `Secure` default turns on), the head links
    ///   to the stylesheet at the web path Asciidoctor would use, computed from
    ///   the `stylesheet` and `stylesdir` attributes by [`normalize_web_path`].
    /// - Otherwise the stylesheet is embedded inline from `custom_stylesheet` —
    ///   the CSS the caller supplied through
    ///   [`Options::stylesheet_content`](crate::Options::stylesheet_content) or
    ///   that [`convert_with`](crate::convert_with) read from disk. When
    ///   neither produced any CSS — as for the string-only
    ///   [`convert`](crate::convert) entry point, which has no base directory
    ///   to read from — the `<style>` element is empty.
    fn custom_stylesheet(&mut self, attributes: &Attributes<'_>, stylesheet: &str) {
        if links_stylesheet(attributes) {
            let stylesdir = attribute_str(attributes, "stylesdir").unwrap_or_default();
            let href = normalize_web_path(stylesheet, &stylesdir);
            self.line(&format!(
                "<link rel=\"stylesheet\" href=\"{}\">",
                escape_quote(&href)
            ));
        } else {
            let css = self.custom_stylesheet.unwrap_or_default();
            self.line("<style>");
            self.line(css.strip_suffix('\n').unwrap_or(css));
            self.line("</style>");
        }
    }

    /// Emits the `<link rel="stylesheet">` that loads the web fonts the default
    /// stylesheet prefers, unless the `webfonts` attribute has been explicitly
    /// unset (`:webfonts!:`). A non-empty `webfonts` value replaces the default
    /// font family; an empty value (or a bare `:webfonts:`) keeps the default.
    fn webfonts_link(&mut self, attributes: &Attributes<'_>) {
        // Present but unset means the user opted out of web fonts.
        if attributes.has("webfonts") && !attributes.is_set("webfonts") {
            return;
        }

        let family = match attributes.value("webfonts").into_owned() {
            InterpretedValue::Value(value) if !value.is_empty() => value,
            _ => DEFAULT_WEBFONTS.to_string(),
        };

        // The value reaches us with AsciiDoc's specialchars substitution
        // already applied by the parser, so `&`, `<`, and `>` are
        // escaped — matching Asciidoctor, which then emits the value
        // as-is. That leaves a literal `"` free to break out of the
        // `href` (a header-set `webfonts` value could otherwise inject
        // attributes onto the `<link>`), so we escape the one remaining
        // special character. This is a no-op for the default and
        // any real font query, which contain no `"`, so output stays
        // byte-identical to Asciidoctor for every valid value.
        let family = family.replace('"', "&quot;");
        let scheme = asset_uri_scheme_prefix(attributes);
        self.line(&format!(
            "<link rel=\"stylesheet\" href=\"{scheme}//fonts.googleapis.com/css?family={family}\">"
        ));
    }

    /// Whether `icons` is `font`, which selects Font Awesome glyphs.
    fn has_font_icons(&self) -> bool {
        self.attributes.text("icons").as_deref() == Some("font")
    }

    /// The directory of the images that serve as icons.
    fn iconsdir(&self) -> Cow<'_, str> {
        self.attributes
            .text("iconsdir")
            .unwrap_or(Cow::Borrowed("./images/icons"))
    }

    /// The file extension of the images that serve as icons.
    fn icontype(&self) -> Cow<'_, str> {
        self.attributes
            .text("icontype")
            .unwrap_or(Cow::Borrowed(self.default_icontype))
    }

    /// The directory that media targets are relative to (empty when unset).
    fn imagesdir(&self) -> Cow<'_, str> {
        self.attributes.text("imagesdir").unwrap_or_default()
    }

    /// Walks a sequence of sibling blocks in document order.
    fn blocks<'src>(&mut self, blocks: impl Iterator<Item = &'src Block<'src>>) {
        for block in blocks {
            self.block(block);
        }
    }

    /// Emits a container's content. Asciidoctor's templates give it a line of
    /// its own, so a container whose blocks emit nothing gets an empty line.
    fn content<'src>(&mut self, blocks: impl Iterator<Item = &'src Block<'src>>) {
        let start = self.out.len();
        self.blocks(blocks);

        if self.out.len() == start {
            self.line("");
        }
    }

    /// The dispatch point: routes one block to the matching renderer.
    fn block<'src>(&mut self, block: &'src Block<'src>) {
        if let Block::DocumentAttribute(entry) = block {
            self.attribute_entry(entry);
            return;
        }

        // Comment blocks render to nothing in Asciidoctor. This crate drops
        // them here, in the renderer, rather than in the parser (which
        // preserves them so other tools can inspect them). See
        // [`renders_nothing`].
        if renders_nothing(block) {
            return;
        }

        for (name, value) in std::mem::take(&mut self.pending_entries) {
            self.attributes.assign(&name, value);
        }

        self.render_block(block);

        // An entry at the end of a section takes effect at the next section.
        // One at the end of any other container is discarded, as it is in
        // Asciidoctor.
        if !matches!(block, Block::Section(_) | Block::Preamble(_)) {
            self.pending_entries.clear();
        }
    }

    /// Replays an attribute entry in the body. It renders nothing itself.
    fn attribute_entry(&mut self, entry: &Attribute<'_>) {
        let name = match self.header {
            Some(header) => header.accept(entry),
            None => Some(entry_name(entry)).filter(|name| !self.locked.contains(name)),
        };

        if let Some(name) = name {
            let value = self.attributes.entry_value(entry);
            self.parse_attributes.assign(&name, value.clone());
            self.pending_entries.push((name, value));
        }
    }

    /// Routes a block that renders something to the method that renders it.
    fn render_block<'src>(&mut self, block: &'src Block<'src>) {
        match block {
            Block::Simple(simple) => match simple.style() {
                // A styled paragraph can convert to a different block: `[open]`
                // over a paragraph becomes an open block (an empty content div
                // around the paragraph's text).
                SimpleBlockStyle::Paragraph => match block.declared_style() {
                    Some("open") => self.open_block(block),
                    Some("sidebar") => self.sidebar(block),
                    Some("example") => self.example(block),

                    // The `abstract` style over a paragraph renders through
                    // Asciidoctor's quote template: a `<div class="quoteblock
                    // abstract">` wrapping a `<blockquote>`.
                    Some("abstract") => self.abstract_block(block),

                    // The `pass` style over a paragraph emits its content raw,
                    // with no paragraph wrapper — just like a delimited `++++`
                    // block — matching Asciidoctor's `convert_pass`.
                    Some("pass") => self.pass_block(block),
                    _ => self.paragraph(block),
                },
                SimpleBlockStyle::Listing => self.verbatim(block, "listingblock"),
                SimpleBlockStyle::Source => self.source(block),
                SimpleBlockStyle::Literal => self.verbatim(block, "literalblock"),

                // `SimpleBlockStyle` is non-exhaustive; a style this renderer
                // does not know falls back to the placeholder comment. Every
                // style the parser produces today is matched above, so this
                // arm is unreachable in practice (hence uncovered).
                _ => self.unsupported(&block.resolved_context()),
            },
            Block::Section(section) => self.section(block, section),
            Block::Preamble(_) => self.preamble(block),
            Block::Break(brk) => self.break_block(brk),
            Block::RawDelimited(_) => match block.resolved_context().as_ref() {
                // A source-styled delimited listing renders like a source block
                // (the `<pre class="highlight"><code …>` shape), matching
                // Asciidoctor: `[source,ruby]` or the `[,ruby]` comma
                // shorthand, or a bare `----` promoted by a document
                // `source-language`. A plain `----` listing is a verbatim
                // block.
                "listing"
                    if is_promoted_source_listing(
                        block,
                        self.parse_attributes.text("source-language").as_deref(),
                    ) =>
                {
                    self.source(block)
                }
                "listing" => self.verbatim(block, "listingblock"),
                "literal" => self.verbatim(block, "literalblock"),
                "pass" => self.pass_block(block),
                "stem" => self.stem(block),
                // The parser assigns a raw-delimited block one of exactly five
                // contexts — `listing`, `literal`, `pass`, `stem`, `comment` —
                // and a `comment` block is dropped by `renders_nothing` before
                // it reaches here, so every value that arrives is matched
                // above. This arm is the required catch-all on the `&str` match
                // and is unreachable in practice (hence uncovered); it keeps
                // the renderer well-formed should the parser ever add a
                // context.
                other => self.unsupported(other),
            },
            Block::CompoundDelimited(compound) => match compound.context_kind() {
                // An open block (`--`) can masquerade as another structural
                // container via its declared style. The parser already remaps
                // the styles that change the block's *type* — `source`,
                // `quote`, `verse`, `listing`, `literal`, and the admonition
                // styles — into their own block kinds, so those never arrive
                // here. The styles that keep the compound-open shape but still
                // change the output — `sidebar`, `example`, and `abstract` (a
                // quote-like abstract, matching Asciidoctor) — are resolved
                // from the declared style.
                CompoundDelimitedContext::Open => match block.declared_style() {
                    Some("sidebar") => self.sidebar(block),
                    Some("example") => self.example(block),
                    Some("abstract") => self.abstract_block(block),
                    _ => self.open_block(block),
                },

                CompoundDelimitedContext::Sidebar => self.sidebar(block),
                CompoundDelimitedContext::Example => self.example(block),
            },
            Block::Quote(quote) => self.quote(block, quote),
            Block::Admonition(admonition) => self.admonition(block, admonition),
            Block::List(list) => match list.kind() {
                ListType::Unordered => self.ulist(block, list),
                ListType::Ordered => self.olist(block, list),
                ListType::Description => self.dlist(block, list),
                ListType::Callout => self.colist(block, list),

                // `ListType` is non-exhaustive; a list type this renderer does
                // not know falls back to the placeholder comment.
                _ => self.unsupported(&block.resolved_context()),
            },
            Block::Table(table) => self.table(block, table),
            Block::Toc(toc) => self.toc_macro(block, toc),
            Block::Media(media) if media.kind() == MediaType::Image => self.image(block, media),
            Block::Media(media) if media.kind() == MediaType::Video => self.video(block, media),
            Block::Media(media) if media.kind() == MediaType::Audio => self.audio(block, media),

            // Deferred to later phases; see ARCHITECTURE.md for the roadmap.
            other => self.unsupported(&other.resolved_context()),
        }
    }

    /// `<div class="paragraph"><p>…</p></div>`, with an optional title and
    /// author roles on the wrapper.
    fn paragraph<'src>(&mut self, block: &'src Block<'src>) {
        self.open_block_wrapper(block, "paragraph");
        self.block_title(block);
        let content = block.rendered_content().unwrap_or_default();
        self.line(&format!("<p>{content}</p>"));
        self.line("</div>");
    }

    /// `<div class="listingblock|literalblock"><div
    /// class="content"><pre>…</pre></div></div>`.
    ///
    /// Verbatim content keeps its literal line breaks, so it is emitted inside
    /// the `<pre>` without added newlines around the text. The content is first
    /// reindented and blank-line-trimmed by
    /// [`verbatim_content`](Self::verbatim_content), and the `<pre>` gains a
    /// `nowrap` class when the block opts out of wrapping.
    ///
    /// The title is captioned: a titled listing block gains its `Listing N. `
    /// caption prefix when `listing-caption` is set (or an explicit
    /// `[caption=]` override is given). A literal block is never
    /// captionable, so [`captioned_title`](Self::captioned_title) falls
    /// back to its bare title.
    fn verbatim<'src>(&mut self, block: &'src Block<'src>, wrapper_class: &str) {
        self.open_block_wrapper(block, wrapper_class);
        self.captioned_title(block);
        self.line("<div class=\"content\">");
        let content = self.verbatim_content(block);
        self.line(&format!("<pre{}>{content}</pre>", self.nowrap_class(block)));
        self.line("</div>");
        self.line("</div>");
    }

    /// A source block: like a listing block, but the `<pre>` carries the
    /// `highlight` class and wraps the code in a `<code>` element that names
    /// the language (`class="language-…" data-lang="…"`) when one is
    /// declared. This matches Asciidoctor's default output even when no
    /// syntax highlighter is active.
    ///
    /// When a client-side highlighter is active
    /// ([`source_highlighter`](Self::source_highlighter)), the `<pre>`/`<code>`
    /// classes take the highlighter-specific shape instead — `highlightjs
    /// highlight` / `prettyprint highlight` on the `<pre>`, and `hljs` (plus
    /// the `linenums`/`start` line-number classes for prettify) — matching
    /// Asciidoctor's `HighlightJsAdapter`/`PrettifyAdapter`.
    ///
    /// A source block resolves to the `listing` context, so its title is
    /// captioned the same way a listing block's is (see
    /// [`verbatim`](Self::verbatim)).
    fn source<'src>(&mut self, block: &'src Block<'src>) {
        self.open_block_wrapper(block, "listingblock");
        self.captioned_title(block);
        self.line("<div class=\"content\">");

        let content = self.verbatim_content(block);

        // The language is the second positional attribute of `[source, lang]`
        // (the first is the `source` style itself), or an explicit `language=`.
        // When the block declares no language of its own, it falls back to the
        // document's `source-language` attribute (Asciidoctor's default source
        // language), which is also what promotes a bare listing to a source
        // block.
        let default_language = self.parse_attributes.text("source-language");
        let language = block
            .attrlist()
            .and_then(|attrlist| attrlist.named_or_positional_attribute("language", 2))
            .map(|attr| attr.value())
            .or(default_language.as_deref())
            // A fenced code block's info string reaches the parser as a single
            // positional attribute — ```` ```ruby,numbered ```` yields the
            // language `ruby,numbered` — because `asciidoc-parser` does not split
            // it into separate positional attributes the way Asciidoctor does.
            // Keep only the language token, the part before the first comma. A
            // bracketed `[source,lang]` never carries a comma in this attribute,
            // so this is a no-op for it.
            .map(|language| language.split(',').next().unwrap_or(language).trim());

        let (pre_class, code_open) = self.source_pre_code(block, language);
        self.line(&format!(
            "<pre class=\"{pre_class}\">{code_open}{content}</code></pre>"
        ));

        self.line("</div>");
        self.line("</div>");
    }

    /// Builds the `<pre>` class list and the opening `<code …>` tag for a
    /// source block, keyed off the active client-side highlighter.
    ///
    /// With no highlighter the default shape is used (`highlight` plus an
    /// optional `nowrap`, and `class="language-…" data-lang="…"` on the
    /// `<code>` when a language is declared). `highlightjs` and `prettify`
    /// prepend their `@pre_class` and reshape the `<code>` attributes to match
    /// their Asciidoctor adapters.
    fn source_pre_code(&self, block: &Block<'_>, language: Option<&str>) -> (String, String) {
        // A `nowrap` block (or a document with `prewrap` disabled) adds the
        // class after `highlight`, matching Asciidoctor's `pre class="highlight
        // nowrap"`.
        let nowrap = if self.is_nowrap(block) { " nowrap" } else { "" };
        let language = language.map(escape_quote);

        match self.source_highlighter {
            None => {
                let code_open = match &language {
                    Some(language) => {
                        format!("<code class=\"language-{language}\" data-lang=\"{language}\">")
                    }
                    None => "<code>".to_string(),
                };

                (format!("highlight{nowrap}"), code_open)
            }

            Some(Highlighter::HighlightJs) => {
                // `code['class'] = "language-#{lang || 'none'} hljs"`, and
                // `data-lang` is only added when a language is declared.
                let code_open = match &language {
                    Some(language) => format!(
                        "<code class=\"language-{language} hljs\" data-lang=\"{language}\">"
                    ),
                    None => "<code class=\"language-none hljs\">".to_string(),
                };

                (format!("highlightjs highlight{nowrap}"), code_open)
            }

            Some(Highlighter::Prettify) => {
                // Prettify leaves the `<code>` in its default shape (a bare
                // `data-lang`, no class) and, for a `linenums` block, appends
                // ` linenums` (or ` linenums:<start>`) after the `highlight`
                // classes.
                //
                // The parser records a request for line numbers as a named
                // `linenums` attribute, however it was written.
                let named = |name: &str| block.attrlist()?.named_attribute(name);
                let linenums = if named("linenums").is_some() {
                    match named("start").map(|attr| attr.value()) {
                        Some(start) => format!(" linenums:{}", escape_quote(start)),
                        None => " linenums".to_string(),
                    }
                } else {
                    String::new()
                };

                let code_open = match &language {
                    Some(language) => format!("<code data-lang=\"{language}\">"),
                    None => "<code>".to_string(),
                };

                (
                    format!("prettyprint highlight{nowrap}{linenums}"),
                    code_open,
                )
            }
        }
    }

    /// A passthrough block (`++++`): its content is emitted raw and unescaped,
    /// with no wrapping element, matching Asciidoctor's `convert_pass`. Like
    /// other verbatim/raw content, leading and trailing blank lines are
    /// trimmed.
    fn pass_block<'src>(&mut self, block: &'src Block<'src>) {
        let content = block.rendered_content().unwrap_or_default();
        let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();
        strip_surrounding_blank_lines(&mut lines);
        self.line(&lines.join("\n"));
    }

    /// A STEM block (`[stem]`, `[asciimath]`, or `[latexmath]` over a `++++`
    /// delimited block): `<div class="stemblock">` wrapping a `<div
    /// class="content">` whose equation is surrounded by the math delimiter
    /// pair its notation selects. Mirrors Asciidoctor's `convert_stem`,
    /// honoring the block title, `id`, and roles on the wrapper.
    ///
    /// A bare `[stem]` follows the document `stem` attribute default (see
    /// [`parse_attributes`](Self::parse_attributes)); an explicit `[asciimath]` /
    /// `[latexmath]` style — or a notation named as the block's second
    /// positional attribute (`[stem, asciimath]`) — overrides it. The
    /// equation's special characters have already been escaped by the parser;
    /// the delimiters are added here unless the author wrote them, and a
    /// multi-line AsciiMath equation has its internal breaks rewritten to
    /// `<br>`-separated expressions.
    fn stem<'src>(&mut self, block: &'src Block<'src>) {
        let stem_type = match block.declared_style() {
            Some("asciimath") => StemType::AsciiMath,
            Some("latexmath") => StemType::LatexMath,

            // A bare `[stem]` may still name its notation as the block's second
            // positional attribute (`[stem, asciimath]`), which Asciidoctor
            // promotes to the block style and which overrides the document
            // `stem` default. An absent or unrecognized second positional falls
            // back to that document default.
            _ => match block
                .attrlist()
                .and_then(|attrlist| attrlist.nth_attribute(2))
                .map(|attr| attr.value())
            {
                Some("latexmath" | "latex" | "tex") => StemType::LatexMath,
                Some("asciimath") => StemType::AsciiMath,
                _ => StemType::from_value(&self.parse_attributes.text("stem").unwrap_or_default()),
            },
        };

        let (open, close) = stem_type.block_delimiters();

        self.open_block_wrapper(block, "stemblock");
        self.block_title(block);
        self.line("<div class=\"content\">");

        let mut equation = block.rendered_content().unwrap_or_default().to_string();

        if stem_type == StemType::AsciiMath && equation.contains('\n') {
            equation = rewrite_asciimath_breaks(&equation, open, close);
        }

        // Asciidoctor leaves an equation the author already delimited
        // untouched; otherwise it wraps it in the notation's delimiter
        // pair (an empty equation still becomes the bare `open`/`close`
        // pair).
        if !(equation.starts_with(open) && equation.ends_with(close)) {
            equation = format!("{open}{equation}{close}");
        }

        self.line(&equation);
        self.line("</div>");
        self.line("</div>");
    }

    /// The blank-line-trimmed inner text of a verbatim block's `<pre>`, with
    /// Asciidoctor's indentation handling for an implicit literal paragraph.
    ///
    /// The parser has already applied inline substitutions (so special
    /// characters are escaped) and, for every other verbatim shape, the
    /// `tabsize`/`indent`/`source-indent` attributes. Surrounding blank lines
    /// are trimmed here.
    fn verbatim_content<'src>(&self, block: &'src Block<'src>) -> String {
        let content = block.rendered_content().unwrap_or_default();
        let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();

        // An *implicit* literal paragraph — one detected from indentation
        // rather than an explicit `[literal]`/`[source]`/`[listing]` style —
        // is the one verbatim shape Asciidoctor reindents by common (minimum)
        // indent even without an `indent` attribute. The parser instead
        // flattens it, stripping the first line's indent from every line before
        // the renderer sees it (#168), so restore each line's true leading
        // whitespace from the raw span and redo the reindent here. Every other
        // verbatim block arrives already adjusted by the parser.
        let is_implicit_literal_paragraph = matches!(block, Block::Simple(simple)
            if simple.style() == SimpleBlockStyle::Literal)
            && block.declared_style().is_none();

        if is_implicit_literal_paragraph {
            restore_literal_paragraph_indent(&mut lines, block.span().data());

            // Asciidoctor ignores `indent` and `tabsize` here.
            remove_common_indent(&mut lines);
        }

        strip_surrounding_blank_lines(&mut lines);
        lines.join("\n")
    }

    /// Whether a verbatim block's `<pre>` should carry the `nowrap` class: the
    /// block declares the `nowrap` option, or the document has disabled
    /// `prewrap` (`:prewrap!:`).
    fn is_nowrap(&self, block: &Block<'_>) -> bool {
        block.has_option("nowrap") || !self.attributes.is_set("prewrap")
    }

    /// The `class="nowrap"` attribute for a bare verbatim `<pre>`, or an empty
    /// string when wrapping is left enabled.
    fn nowrap_class(&self, block: &Block<'_>) -> &'static str {
        if self.is_nowrap(block) {
            " class=\"nowrap\""
        } else {
            ""
        }
    }

    /// An open block: `<div class="openblock"><div
    /// class="content">…</div></div>`. Used for the `--` delimited form and for
    /// a paragraph carrying the `[open]` style.
    fn open_block<'src>(&mut self, block: &'src Block<'src>) {
        // A style other than `open` itself joins the class. It is the whole
        // first positional when that has a space, which rules out shorthand.
        let style = block
            .attrlist()
            .and_then(|attrlist| attrlist.nth_attribute(1))
            .and_then(|attr| match attr.value() {
                value if value.contains(' ') => Some(value),
                _ => attr.block_style(),
            })
            .filter(|style| *style != "open");
        let base_class = match style {
            Some(style) => format!("openblock {}", escape_quote(style)),
            None => "openblock".to_string(),
        };

        self.open_block_wrapper(block, &base_class);
        self.block_title(block);
        self.line("<div class=\"content\">");
        self.wrapped_content(block);
        self.line("</div>");
        self.line("</div>");
    }

    /// A sidebar block: `<div class="sidebarblock"><div
    /// class="content">…</div></div>`. Used for the `****` delimited form and
    /// for a paragraph carrying the `[sidebar]` style. Unlike most blocks, the
    /// title sits *inside* the content div (before the content), matching
    /// Asciidoctor.
    fn sidebar<'src>(&mut self, block: &'src Block<'src>) {
        self.open_block_wrapper(block, "sidebarblock");
        self.line("<div class=\"content\">");
        self.block_title(block);
        self.wrapped_content(block);
        self.line("</div>");
        self.line("</div>");
    }

    /// An example block: `<div class="exampleblock">[<div
    /// class="title">…</div>]<div class="content">…</div></div>`. Used for the
    /// `====` delimited form and for a paragraph carrying the `[example]`
    /// style. A titled example is *captioned* — its title div carries the
    /// block's caption prefix (`Example N. `) ahead of the title text; an
    /// untitled example has no title div at all.
    fn example<'src>(&mut self, block: &'src Block<'src>) {
        if block.has_option("collapsible") {
            self.collapsible_example(block);
            return;
        }

        self.open_block_wrapper(block, "exampleblock");
        self.captioned_title(block);
        self.line("<div class=\"content\">");
        self.wrapped_content(block);
        self.line("</div>");
        self.line("</div>");
    }

    /// A collapsible example (`[%collapsible]`): a `<details>`/`<summary>`
    /// disclosure widget in place of the standard `exampleblock`. The block's
    /// id and roles carry onto the `<details>` element (`id="…"` and each role
    /// as a class), matching Asciidoctor. The `open` option
    /// (`[%collapsible%open]`) adds the boolean `open` attribute so the widget
    /// starts expanded, and an untitled block falls back to a default `Details`
    /// summary. A collapsible example is never captioned or numbered — the
    /// parser suppresses its caption — so it does not consume an example
    /// number.
    fn collapsible_example<'src>(&mut self, block: &'src Block<'src>) {
        let open = if block.has_option("open") {
            " open"
        } else {
            ""
        };
        self.line(&format!(
            "<details{}{}{}{open}>",
            id_attribute(block.id()),
            class_attribute("", &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
        let summary = block.title().unwrap_or("Details");
        self.line(&format!("<summary class=\"title\">{summary}</summary>"));
        self.line("<div class=\"content\">");
        self.wrapped_content(block);
        self.line("</div>");
        self.line("</details>");
    }

    /// A quote block (`<div
    /// class="quoteblock"><blockquote>…</blockquote>…</div>`) or a verse
    /// block (`<div class="verseblock"><pre class="content">…</pre>…</
    /// div>`), distinguished by the block's quote type. A verse preserves
    /// line breaks inside a `<pre>`; a quote wraps prose in a
    /// `<blockquote>`. Both render an optional attribution footer.
    fn quote<'src>(&mut self, block: &'src Block<'src>, quote: &'src QuoteBlock<'src>) {
        match quote.kind() {
            QuoteBlockType::Quote => {
                self.open_block_wrapper(block, "quoteblock");
                self.block_title(block);
                self.line("<blockquote>");
                self.wrapped_content(block);
                self.line("</blockquote>");
            }
            QuoteBlockType::Verse => {
                self.open_block_wrapper(block, "verseblock");
                self.block_title(block);
                let content = block.rendered_content().unwrap_or_default();
                self.line(&format!("<pre class=\"content\">{content}</pre>"));
            }
        }

        self.attribution(block, quote);
        self.line("</div>");
    }

    /// An `[abstract]`-styled paragraph or open block: `<div class="quoteblock
    /// abstract">[<div class="title">…</div>]<blockquote>…</blockquote></div>`.
    ///
    /// Asciidoctor routes the `abstract` block style through the same quote
    /// template it uses for `[quote]`, so an abstract shares the quote block's
    /// shape (minus the attribution footer, which an abstract never carries).
    /// A styled paragraph places its inline content directly inside the
    /// `<blockquote>` with no `<p>` wrapper, while a delimited open block
    /// places its child blocks there — the split handled by
    /// [`wrapped_content`](Self::wrapped_content).
    fn abstract_block<'src>(&mut self, block: &'src Block<'src>) {
        self.open_block_wrapper(block, "quoteblock abstract");
        self.block_title(block);
        self.line("<blockquote>");
        self.wrapped_content(block);
        self.line("</blockquote>");
        self.line("</div>");
    }

    /// The `<div class="attribution">` footer of a quote or verse block,
    /// emitted only when an attribution or citation title is present.
    ///
    /// Asciidoctor counts an empty value (`[quote,""]`) as present, and keeps
    /// the extra spaces around the parts of a `-- Who,  What` line. The parser
    /// drops both, so they are read from the source here.
    fn attribution<'src>(&mut self, block: &'src Block<'src>, quote: &'src QuoteBlock<'src>) {
        let from_attrlist = |name: &str, position: usize| {
            let attrlist = block.attrlist()?;
            attrlist
                .nth_attribute(position)
                .or_else(|| attrlist.named_attribute(name))
                .map(|attr| attr.value())
        };
        let from_line = attribution_line_parts(block.span().data());

        let resolve = |parsed: Option<&'src str>, name: &str, position: usize| match parsed {
            Some(parsed) if from_attrlist(name, position).is_none() => {
                let raw = match position {
                    2 => from_line.0,
                    _ => from_line.1.unwrap_or_default(),
                };
                Some(with_surrounding_spaces(parsed, raw))
            }
            Some(parsed) => Some(parsed.to_string()),
            None => from_attrlist(name, position)
                .filter(|value| value.is_empty())
                .map(str::to_string),
        };
        let attribution = resolve(quote.attribution(), "attribution", 2);
        let citetitle = resolve(quote.citetitle(), "citetitle", 3);

        if attribution.is_none() && citetitle.is_none() {
            return;
        }

        self.line("<div class=\"attribution\">");
        if let Some(attribution) = attribution {
            // When a citation title follows on its own `<cite>` line, the
            // attribution line ends with a `<br>`.
            let line_break = if citetitle.is_some() { "<br>" } else { "" };
            self.line(&format!("&#8212; {attribution}{line_break}"));
        }
        if let Some(citetitle) = citetitle {
            self.line(&format!("<cite>{citetitle}</cite>"));
        }
        self.line("</div>");
    }

    /// An admonition block: Asciidoctor's two-cell table, the first cell
    /// holding the icon (or, by default, the caption label) and the second
    /// the content, wrapped in `<div class="admonitionblock <name>">`.
    fn admonition<'src>(
        &mut self,
        block: &'src Block<'src>,
        admonition: &'src AdmonitionBlock<'src>,
    ) {
        self.line(&format!(
            "<div{}{}{}>",
            id_attribute(block.id()),
            class_attribute(
                &format!("admonitionblock {}", admonition.variant().as_str()),
                &block.roles()
            ),
            source_line_attribute(self.source_line(block))
        ));
        self.line("<table>");
        self.line("<tr>");
        self.line("<td class=\"icon\">");
        self.line(&self.admonition_icon(block, admonition));
        self.line("</td>");
        self.line("<td class=\"content\">");
        self.block_title(block);
        self.wrapped_content(block);
        self.line("</td>");
        self.line("</tr>");
        self.line("</table>");
        self.line("</div>");
    }

    /// The markup for an admonition's icon cell, mirroring Asciidoctor's
    /// `convert_admonition`.
    ///
    /// With the `icons` document attribute unset (the default), the caption
    /// label is shown as text (`<div class="title">Note</div>`). With `icons`
    /// set to `font` — and no per-block `icon` attribute — a Font Awesome glyph
    /// is emitted (`<i class="fa icon-note" title="Note">`). Otherwise (image
    /// mode, or a per-block `icon` override) an `<img>` points at the resolved
    /// icon URI. The image target is a port of `AbstractNode#icon_uri`: a
    /// per-block `icon` value is used as-is (with the `icontype` extension
    /// appended only when it has none), while the default target is
    /// `<name>.<icontype>`, each resolved against `iconsdir`.
    fn admonition_icon(&self, block: &Block<'_>, admonition: &AdmonitionBlock<'_>) -> String {
        let label = admonition.label();

        if !self.attributes.is_set("icons") {
            return format!("<div class=\"title\">{label}</div>");
        }

        let name = admonition.variant().as_str();
        let custom_icon = block
            .attrlist()
            .and_then(|attrlist| attrlist.named_attribute("icon"))
            .map(|attr| attr.value().to_string());

        if self.has_font_icons() && custom_icon.is_none() {
            return format!(
                "<i class=\"fa icon-{name}\" title=\"{}\"></i>",
                escape_quote(label)
            );
        }

        let target = match custom_icon {
            Some(icon) if has_file_extension(&icon) => icon,
            Some(icon) => format!("{icon}.{}", self.icontype()),
            None => format!("{name}.{}", self.icontype()),
        };
        let src = escape_quote(&self.image_uri(&target, &self.iconsdir()));

        format!("<img src=\"{src}\" alt=\"{}\">", escape_quote(label))
    }

    /// An unordered list: `<div class="ulist …"><ul …><li>…</li>…</ul></div>`,
    /// matching Asciidoctor's `convert_ulist`.
    ///
    /// The wrapper `<div>` carries the `ulist` class, then (for a checklist) a
    /// `checklist` class, then the list's declared style (`square`, `circle`,
    /// `none`, …) and any roles. The inner `<ul>` carries `class="checklist"`
    /// for a checklist, otherwise the declared style as its class, or no class
    /// at all for a plain bullet list.
    fn ulist<'src>(&mut self, block: &'src Block<'src>, list: &'src ListBlock<'src>) {
        // Asciidoctor tests the `checklist` option, which its parser sets when
        // an item has a checkbox but an author can also set by hand.
        let checklist = list.is_checklist() || block.has_option("checklist");

        // Use the *resolved* style (Asciidoctor's `node.style`): a top-level
        // list inside a `[bibliography]` section inherits the
        // `bibliography` style even though it carries no declared style
        // of its own, so it renders `<div class="ulist bibliography">`
        // / `<ul class="bibliography">`.
        let style = block.resolved_style();

        // `['ulist', ('checklist')?, style, *roles]` — the checklist class sits
        // right after `ulist`, ahead of the style and roles.
        let mut base = String::from("ulist");
        if checklist {
            base.push_str(" checklist");
        }
        if let Some(style) = style {
            base.push(' ');
            base.push_str(&escape_quote(style));
        }

        self.line(&format!(
            "<div{}{}{}>",
            id_attribute(block.id()),
            class_attribute(&base, &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
        self.block_title(block);

        // A checklist's `<ul>` always carries `class="checklist"`; otherwise a
        // declared style becomes the `<ul>` class, and a plain list gets none.
        let ul_class = if checklist {
            " class=\"checklist\"".to_string()
        } else if let Some(style) = style {
            format!(" class=\"{}\"", escape_quote(style))
        } else {
            String::new()
        };
        self.line(&format!("<ul{ul_class}>"));

        // Asciidoctor picks the markers before it converts the items.
        let markers = checklist.then(|| self.checkbox_markers(block.has_option("interactive")));
        for item in list.child_blocks() {
            self.list_item(item, markers);
        }

        self.line("</ul>");
        self.line("</div>");
    }

    /// An ordered list: `<div class="olist <style>"><ol
    /// class="<style>" …><li>…</li>…</ol></div>`, matching Asciidoctor's
    /// `convert_olist`.
    ///
    /// The numbering style (`arabic`, `loweralpha`, `lowerroman`, `upperalpha`,
    /// `upperroman`) names both the wrapper `<div>` class and the `<ol>` class;
    /// the `<ol>` additionally carries an HTML `type` for the alphabetic and
    /// roman styles, a `start` when `[start=N]` is set, and a bare `reversed`
    /// under the `%reversed` option.
    fn olist<'src>(&mut self, block: &'src Block<'src>, list: &'src ListBlock<'src>) {
        let style = olist_style(block, list);
        let style_class = escape_quote(style);

        self.line(&format!(
            "<div{}{}{}>",
            id_attribute(block.id()),
            class_attribute(&format!("olist {style_class}"), &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
        self.block_title(block);

        // The HTML `type` mirrors Asciidoctor's `ORDERED_LIST_KEYWORDS`: arabic
        // needs none, the others carry the matching numbering letter — but only
        // for a declared or dot-derived style (see `olist_emits_type`).
        let type_attr = if olist_emits_type(block, list) {
            match style {
                "loweralpha" => " type=\"a\"",
                "lowerroman" => " type=\"i\"",
                "upperalpha" => " type=\"A\"",
                "upperroman" => " type=\"I\"",
                _ => "",
            }
        } else {
            ""
        };

        // Only an explicit `[start=N]` attribute sets `start`; Asciidoctor
        // emits its value verbatim (an explicit first marker like `7.`
        // does not).
        let start_attr = list
            .attrlist()
            .and_then(|attrlist| attrlist.named_attribute("start"))
            .map(|attr| format!(" start=\"{}\"", escape_quote(attr.value())))
            .unwrap_or_default();

        let reversed_attr = if block.has_option("reversed") {
            " reversed"
        } else {
            ""
        };

        self.line(&format!(
            "<ol class=\"{style_class}\"{type_attr}{start_attr}{reversed_attr}>"
        ));

        for item in list.child_blocks() {
            self.list_item(item, None);
        }

        self.line("</ol>");
        self.line("</div>");
    }

    /// A callout list: `<div class="colist arabic">…</div>`, matching
    /// Asciidoctor's `convert_colist`. Each item annotates a numbered callout
    /// (`<1>`, `<.>`, …) in a preceding verbatim block; the callout numbers
    /// themselves are substituted into that block's content by the parser.
    ///
    /// Without icons the items render as a plain `<ol>` of `<li><p>…</p></li>`
    /// (the same item shape as [`list_item`](Self::list_item)). When the
    /// document sets `icons` the list becomes a two-column `<table>` whose
    /// first cell holds the callout number — a Font Awesome `<i
    /// class="conum">`/`<b>` pair under `:icons: font`, or an `<img>` of
    /// the numbered callout icon otherwise — and whose second cell holds
    /// the item's text and any attached blocks.
    fn colist<'src>(&mut self, block: &'src Block<'src>, list: &'src ListBlock<'src>) {
        // Asciidoctor's classes are `['colist', node.style, node.role]`; a
        // callout list's style is always `arabic`.
        self.line(&format!(
            "<div{}{}{}>",
            id_attribute(block.id()),
            class_attribute("colist arabic", &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
        self.block_title(block);

        if self.attributes.is_set("icons") {
            // Asciidoctor picks between glyphs and images before it converts
            // the items.
            let font_icons = self.has_font_icons();

            self.line("<table>");
            for (index, item) in list.child_blocks().filter_map(as_list_item).enumerate() {
                self.colist_row(item, index + 1, font_icons);
            }
            self.line("</table>");
        } else {
            self.line("<ol>");
            for item in list.child_blocks() {
                self.list_item(item, None);
            }
            self.line("</ol>");
        }

        self.line("</div>");
    }

    /// Emits one `<tr>` of an icon-based callout list: the `num`-th callout
    /// icon in the first cell, then the item's principal text (and any attached
    /// blocks) in the second, matching Asciidoctor's `convert_colist` table
    /// branch.
    fn colist_row<'src>(&mut self, list_item: &'src ListItem<'src>, num: usize, font_icons: bool) {
        // The Font Awesome pair carries the number in `<b>`; the image form
        // points at `{iconsdir}/callouts/{num}.{icontype}` — a port of
        // Asciidoctor's `icon_uri "callouts/#{num}"`, so under `data-uri`
        // (below `Secure`) the callout icon is embedded as a `data:`
        // URI too (see [`image_uri`](Self::image_uri)). The path is
        // attribute-escaped so a hostile `iconsdir`/`icontype` cannot
        // break out of the quoted `src` (Asciidoctor leaves it raw; we
        // harden it, which only diverges when those attributes contain
        // `& < > "`).
        let num_label = if font_icons {
            format!("<i class=\"conum\" data-value=\"{num}\"></i><b>{num}</b>")
        } else {
            let target = format!("callouts/{num}.{}", self.icontype());
            let src = escape_quote(&self.image_uri(&target, &self.iconsdir()));
            format!("<img src=\"{src}\" alt=\"{num}\">")
        };

        self.line("<tr>");
        self.line(&format!("<td>{num_label}</td>"));

        // The first attached block is the item's principal text; the remainder
        // (continuation paragraphs, nested lists) render as ordinary blocks
        // appended inside the same `<td>`, matching Asciidoctor's
        // `#{item.text}#{item.blocks? ? LF + item.content : ''}`.
        let mut blocks = list_item.child_blocks();
        let text = take_principal_text(list_item, &mut blocks);

        let content = self.render_blocks_to_string(blocks);
        if content.is_empty() {
            self.line(&format!("<td>{text}</td>"));
        } else {
            self.line(&format!("<td>{text}\n{content}</td>"));
        }

        self.line("</tr>");
    }

    /// Renders `blocks` into a standalone string using the current renderer
    /// state, with no trailing newline — the counterpart to Asciidoctor's
    /// `item.content` (its child blocks' output joined by line feeds). Returns
    /// an empty string when there are no blocks.
    fn render_blocks_to_string<'src>(
        &mut self,
        blocks: impl Iterator<Item = &'src Block<'src>>,
    ) -> String {
        let saved = std::mem::take(&mut self.out);
        for block in blocks {
            self.block(block);
        }
        self.pending_entries.clear();
        let rendered = std::mem::replace(&mut self.out, saved);
        rendered.strip_suffix('\n').unwrap_or(&rendered).to_string()
    }

    /// A description list (`term:: definition`), matching Asciidoctor's
    /// `convert_dlist`. The block style selects the layout: `qanda` renders a
    /// numbered question-and-answer `<ol>`, `horizontal` a two-column
    /// `<table>`, and every other value (including none) the default
    /// `<dl>`/`<dt>`/`<dd>` structure.
    ///
    /// The parser models each `term::` line as its own list item, so
    /// consecutive terms that share one description surface as term-only items
    /// (no child blocks) followed by the item that carries the description.
    /// [`dlist_entries`] regroups them into Asciidoctor's `[terms, dd]` pairs
    /// before rendering.
    fn dlist<'src>(&mut self, block: &'src Block<'src>, list: &'src ListBlock<'src>) {
        // The resolved style also covers a named `[style=horizontal]`, which
        // Asciidoctor treats like the positional form here.
        let style = block.resolved_style();
        let entries = dlist_entries(list);

        match style {
            Some("qanda") => self.dlist_qanda(block, &entries),
            Some("horizontal") => self.dlist_horizontal(block, list, &entries),
            _ => self.dlist_labeled(block, style, &entries),
        }
    }

    /// The default `<div class="dlist …"><dl>…</dl></div>` layout: each term
    /// becomes a `<dt>` and each description a following `<dd>`. A plain
    /// description list (no style) tags every `<dt>` with `class="hdlist1"`; a
    /// styled one names the style on the wrapper `<div>` and leaves the `<dt>`
    /// bare, matching Asciidoctor.
    fn dlist_labeled(
        &mut self,
        block: &Block<'_>,
        style: Option<&str>,
        entries: &[DlistEntry<'_>],
    ) {
        // `['dlist', style, *roles]` — the style (when present) sits right
        // after `dlist`, ahead of the roles.
        let mut base = String::from("dlist");
        if let Some(style) = style {
            base.push(' ');
            base.push_str(&escape_quote(style));
        }

        self.line(&format!(
            "<div{}{}{}>",
            id_attribute(block.id()),
            class_attribute(&base, &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
        self.block_title(block);
        self.line("<dl>");

        // A styled list leaves each `<dt>` bare; a plain one tags it `hdlist1`.
        let dt_open = if style.is_some() {
            "<dt>"
        } else {
            "<dt class=\"hdlist1\">"
        };
        for (terms, description) in entries {
            for term in terms {
                self.line(&format!("{dt_open}{term}</dt>"));
            }

            if let Some(item) = description {
                self.line("<dd>");
                self.dlist_body(item);
                self.line("</dd>");
            }
        }

        self.line("</dl>");
        self.line("</div>");
    }

    /// The `qanda` layout: `<div class="qlist qanda"><ol>…</ol></div>`, each
    /// entry an `<li>` whose terms render as emphasized `<p><em>…</em></p>`
    /// questions ahead of the description, matching Asciidoctor.
    fn dlist_qanda(&mut self, block: &Block<'_>, entries: &[DlistEntry<'_>]) {
        self.line(&format!(
            "<div{}{}{}>",
            id_attribute(block.id()),
            class_attribute("qlist qanda", &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
        self.block_title(block);
        self.line("<ol>");

        for (terms, description) in entries {
            self.line("<li>");
            for term in terms {
                self.line(&format!("<p><em>{term}</em></p>"));
            }
            if let Some(item) = description {
                self.dlist_body(item);
            }
            self.line("</li>");
        }

        self.line("</ol>");
        self.line("</div>");
    }

    /// The `horizontal` layout: `<div class="hdlist"><table>…</table></div>`,
    /// each entry a `<tr>` with the terms in an `hdlist1` label cell (separated
    /// by `<br>`) and the description in an `hdlist2` cell, matching
    /// Asciidoctor. The `labelwidth`/`itemwidth` attributes emit a
    /// `<colgroup>`, and the `strong` option bolds the label cell.
    fn dlist_horizontal(
        &mut self,
        block: &Block<'_>,
        list: &ListBlock<'_>,
        entries: &[DlistEntry<'_>],
    ) {
        self.line(&format!(
            "<div{}{}{}>",
            id_attribute(block.id()),
            class_attribute("hdlist", &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
        self.block_title(block);
        self.line("<table>");

        // A `labelwidth`/`itemwidth` pair sizes the two columns; either alone
        // still emits both `<col>`s (the other with no width), matching
        // Asciidoctor.
        let labelwidth = dlist_width(list, "labelwidth");
        let itemwidth = dlist_width(list, "itemwidth");
        if labelwidth.is_some() || itemwidth.is_some() {
            self.line("<colgroup>");
            self.line(&dlist_col(labelwidth.as_deref()));
            self.line(&dlist_col(itemwidth.as_deref()));
            self.line("</colgroup>");
        }

        let strong = if block.has_option("strong") {
            " strong"
        } else {
            ""
        };
        for (terms, description) in entries {
            self.line("<tr>");
            self.line(&format!("<td class=\"hdlist1{strong}\">"));
            for (index, term) in terms.iter().enumerate() {
                // Terms after the first are separated by a line break.
                if index > 0 {
                    self.line("<br>");
                }
                self.line(term);
            }
            self.line("</td>");

            self.line("<td class=\"hdlist2\">");
            if let Some(item) = description {
                self.dlist_body(item);
            }
            self.line("</td>");
            self.line("</tr>");
        }

        self.line("</table>");
        self.line("</div>");
    }

    /// Emits a description entry's body — its principal text as a bare `<p>`
    /// (Asciidoctor's `dd.text`) followed by any attached blocks
    /// (`dd.content`), matching Asciidoctor's `convert_dlist`.
    ///
    /// Asciidoctor *folds* the first block into the item's principal text when
    /// it is a paragraph adjacent to the term — same-line text, or the first
    /// paragraph that follows without a list-continuation (`+`) line between
    /// (`Parser#fold_first` under `content_adjacent`). A first block that is
    /// not a paragraph, or that was explicitly attached by a `+` continuation,
    /// is not folded: the item then has no principal text and every child
    /// renders as an attached block.
    fn dlist_body(&mut self, description: &ListItem<'_>) {
        let blocks: Vec<&Block<'_>> = description.child_blocks().collect();

        // The first block folds into the principal text only when it is a
        // paragraph the term did not attach with a `+` continuation. A
        // description that renders empty has no block of its own, so there
        // every block is an attached one.
        let empty_text = description.has_empty_principal_text();
        if empty_text {
            self.line("<p></p>");
        }

        let foldable = |first: &Block<'_>| {
            !empty_text
                && first.resolved_context().as_ref() == "paragraph"
                && !continuation_before_first_child(description, first)
        };

        let attached = match blocks.split_first() {
            Some((first, rest)) if foldable(first) => {
                let text = list_principal_content(first, description.span().line());
                if !text.is_empty() {
                    self.line(&format!("<p>{text}</p>"));
                }
                rest
            }
            _ => &blocks,
        };

        for &block in attached {
            self.block(block);
        }
        self.pending_entries.clear();
    }

    /// Emits one `<li>…</li>` for a list item: the principal text as a bare
    /// `<p>`, followed by any attached blocks (continuation paragraphs, nested
    /// lists), matching Asciidoctor's `convert_ulist`/`convert_olist` item
    /// loop.
    ///
    /// An item's own id/roles decorate the `<li>`. When `markers` is given and
    /// the item carries a checkbox, the principal text is prefixed with the
    /// checkbox marker selected by [`checkbox_markers`](Self::checkbox_markers).
    fn list_item<'src>(&mut self, item: &'src Block<'src>, markers: Option<CheckboxMarkers>) {
        let Block::ListItem(list_item) = item else {
            return;
        };

        // `<li id="…" class="…">`, `<li class="…">`, or a bare `<li>`,
        // following Asciidoctor: the id (if any) comes first, then the
        // item's roles.
        let li_open = if let Some(id) = item.id() {
            format!(
                "<li id=\"{}\"{}>",
                escape_quote(id),
                class_attribute("", &item.roles())
            )
        } else if !item.roles().is_empty() {
            format!("<li{}>", class_attribute("", &item.roles()))
        } else {
            "<li>".to_string()
        };
        self.line(&li_open);

        // The first attached block is the item's principal text, emitted as a
        // bare `<p>`; the remainder render as ordinary nested blocks.
        let mut blocks = list_item.child_blocks();
        let principal = take_principal_text(list_item, &mut blocks);

        match (markers, list_item.checkbox()) {
            (Some(markers), Some(checked)) => {
                let marker = if checked {
                    markers.checked
                } else {
                    markers.unchecked
                };
                self.line(&format!("<p>{marker}{principal}</p>"));
            }
            _ => self.line(&format!("<p>{principal}</p>")),
        }

        for block in blocks {
            self.block(block);
        }
        self.pending_entries.clear();

        self.line("</li>");
    }

    /// The glyphs that prefix a checklist item's text, mirroring Asciidoctor's
    /// `convert_ulist`: an interactive `<input>` under the `%interactive`
    /// option, a Font Awesome icon when `:icons: font` is set, and the
    /// plain-text ballot-box entities otherwise.
    fn checkbox_markers(&self, interactive: bool) -> CheckboxMarkers {
        if interactive {
            CheckboxMarkers {
                checked: "<input type=\"checkbox\" data-item-complete=\"1\" checked> ",
                unchecked: "<input type=\"checkbox\" data-item-complete=\"0\"> ",
            }
        } else if self.has_font_icons() {
            CheckboxMarkers {
                checked: "<i class=\"fa fa-check-square-o\"></i> ",
                unchecked: "<i class=\"fa fa-square-o\"></i> ",
            }
        } else {
            CheckboxMarkers {
                checked: "&#10003; ",
                unchecked: "&#10063; ",
            }
        }
    }

    /// A table: `<table class="tableblock …">` wrapping an optional
    /// `<caption>`, a `<colgroup>`, and `<thead>`/`<tbody>`/`<tfoot>` sections,
    /// mirroring Asciidoctor's `html5` `convert_table`.
    fn table<'src>(&mut self, block: &'src Block<'src>, table: &'src TableBlock<'src>) {
        // The class list follows Asciidoctor's order exactly: `tableblock`, the
        // frame and grid classes, an optional stripes class, then the
        // width-driven class (`fit-content`/`stretch`) or an inline width
        // style, then an optional float class, then the block's roles.
        let frame = match self.table_style_value(table, "frame", "table-frame") {
            // `topbot` is the older synonym for `ends`.
            Some(frame) if frame == "topbot" => "ends".to_string(),
            Some(frame) => frame,
            None => "all".to_string(),
        };
        let grid = self
            .table_style_value(table, "grid", "table-grid")
            .unwrap_or_else(|| "all".to_string());
        let mut classes = format!("tableblock frame-{frame} grid-{grid}");

        // Any value emits the class, even `none`; only a table with no value at
        // all goes without.
        if let Some(stripes) = self.table_style_value(table, "stripes", "table-stripes") {
            classes.push_str(" stripes-");
            classes.push_str(&stripes);
        }

        // `autowidth` sizes the table (and columns) to content; `fit-content`
        // marks that in HTML. Otherwise a table at the full content width gets
        // `stretch`, and any other width becomes an inline `style`.
        let autowidth = table.is_autowidth();
        let width = table_width(table);
        let mut style_attr = String::new();
        if autowidth && width.is_none() {
            classes.push_str(" fit-content");
        } else {
            let tablewidth = width.unwrap_or(100);
            if tablewidth == 100 {
                classes.push_str(" stretch");
            } else {
                style_attr = format!(" style=\"width: {tablewidth}%;\"");
            }
        }

        if let Some(float) = table
            .attrlist()
            .and_then(|a| a.named_attribute("float"))
            .map(|attr| attr.value())
        {
            classes.push(' ');
            classes.push_str(&escape_quote(float));
        }

        for role in block.roles() {
            classes.push(' ');
            classes.push_str(&escape_quote(role));
        }

        self.line(&format!(
            "<table{}{}{}{}>",
            id_attribute(block.id()),
            class_attribute(&classes, &[]),
            style_attr,
            source_line_attribute(self.source_line(block))
        ));

        // A titled table is captioned: the ready-made caption prefix
        // (e.g. `"Table 1. "`) sits ahead of the title text.
        if let Some(title) = block.title() {
            let caption = block.caption().unwrap_or_default();
            self.line(&format!(
                "<caption class=\"title\">{caption}{title}</caption>"
            ));
        }

        // Asciidoctor emits the colgroup and rows only when the table has at
        // least one row; a table whose rows were all dropped (e.g. an overrun)
        // is just an empty `<table></table>`.
        let rowcount = table.header_row().is_some() as usize
            + table.body_rows().len()
            + table.footer_row().is_some() as usize;
        if rowcount > 0 {
            self.colgroup(table, autowidth);
            let cell_style = self.cell_style();

            if let Some(header) = table.header_row() {
                self.line("<thead>");
                self.table_row(header, TableSection::Head, &cell_style);
                self.line("</thead>");
            }
            if !table.body_rows().is_empty() {
                self.line("<tbody>");
                for row in table.body_rows() {
                    self.table_row(row, TableSection::Body, &cell_style);
                }
                self.line("</tbody>");
            }
            if let Some(footer) = table.footer_row() {
                self.line("<tfoot>");
                self.table_row(footer, TableSection::Foot, &cell_style);
                self.line("</tfoot>");
            }
        }

        self.line("</table>");
    }

    /// The value of a table's `frame`, `grid` or `stripes`, escaped for a
    /// `class` attribute: the table's own attribute `name`, or else the
    /// document attribute `document_name`, or `None` when neither is set.
    ///
    /// Asciidoctor puts whatever value it finds into the class name, so this
    /// reads the raw value. The accessors of [`TableBlock`] replace a value
    /// they do not know with a default. Only a `"` is escaped, because the
    /// parser has already escaped the other special characters wherever
    /// Asciidoctor does.
    fn table_style_value(
        &self,
        table: &TableBlock<'_>,
        name: &str,
        document_name: &str,
    ) -> Option<String> {
        if let Some(attr) = table.attrlist().and_then(|a| a.named_attribute(name)) {
            return Some(escape_quote(attr.value()));
        }

        match &*self.attributes.value(document_name) {
            InterpretedValue::Value(value) => Some(escape_quote(value)),
            InterpretedValue::Set => Some(String::new()),
            InterpretedValue::Unset => None,
        }
    }

    /// Emits the `<colgroup>` of `<col>` elements. An autowidth table (or an
    /// autowidth column) emits a bare `<col>`; every other column carries its
    /// computed percentage width as an inline style.
    fn colgroup(&mut self, table: &TableBlock<'_>, autowidth: bool) {
        self.line("<colgroup>");
        if autowidth {
            for _ in table.columns() {
                self.line("<col>");
            }
        } else {
            let pcwidths = column_pcwidths(table.columns());
            for (col, pcwidth) in table.columns().iter().zip(pcwidths) {
                if col.is_autowidth() {
                    self.line("<col>");
                } else {
                    self.line(&format!("<col style=\"width: {pcwidth}%;\">"));
                }
            }
        }
        self.line("</colgroup>");
    }

    /// Emits one `<tr>` and its cells, tagging the section so header cells (and
    /// the first row of a header section) render as `<th>`.
    fn table_row<'src>(&mut self, row: &'src TableRow<'src>, section: TableSection, style: &str) {
        self.line("<tr>");
        for cell in row.cells() {
            self.table_cell(cell, section, style);
        }
        self.line("</tr>");
    }

    /// Emits one table cell. The tag is `<th>` for a header-section cell or a
    /// cell in a `h`-styled column, `<td>` otherwise; the content is rendered
    /// per the cell's [style](ColumnStyle). `style` is the `style` attribute from
    /// [`cell_style`](Self::cell_style), which is the same for the whole table.
    fn table_cell<'src>(
        &mut self,
        cell: &'src TableCell<'src>,
        section: TableSection,
        style: &str,
    ) {
        let is_head = section == TableSection::Head;

        // The content variant follows the cell's style: an AsciiDoc (`a`) cell
        // carries block content, every other style carries inline `Simple`
        // content. Matching the variant (rather than the style) keeps the two
        // impossible pairings — an AsciiDoc-content header cell, a
        // Simple-content AsciiDoc cell — off the map entirely.
        let content = match cell.content() {
            // An AsciiDoc cell never appears in the header row (the header is
            // forced to the default style), so this is always a body cell.
            TableCellContent::AsciiDoc(ad) => format!(
                "<div class=\"content\">{}</div>",
                render_cell_document(
                    ad.blocks(),
                    ad.title(),
                    ad.is_inline(),
                    ad.footnotes(),
                    // The cell is a standalone nested document, so its TOC is
                    // resolved from its own `toc*` attributes, not inherited
                    // from the parent (Asciidoctor's `AsciiDocCell` behavior).
                    CellTocConfig {
                        mode: ad.toc_mode(),
                        levels: ad.toc_levels(),
                        // The cell's `sectnumlevels` is read from its own
                        // nested document (default 3, or a cell-set override —
                        // the parser has honored a cell-body assignment since
                        // asciidoc-parser#1102), like the outline module's
                        // `attribute_usize`; the cell type is un-nameable here,
                        // so this reads it inline. The parser doesn't
                        // predefine `sectnumlevels`, so the default of 3 is
                        // applied here when it is unset.
                        sectnumlevels: match &*ad.attribute_value("sectnumlevels") {
                            InterpretedValue::Value(value) => value.parse().unwrap_or(3),
                            _ => 3,
                        },
                        title: ad.toc_title().to_string(),
                        class: ad.toc_class().to_string(),
                    },
                    self,
                    locked_in_cell(ad.blocks(), &self.parse_attributes, |name| {
                        ad.is_attribute_set(name)
                    }),
                )
            ),
            TableCellContent::Simple(simple) => {
                if is_head {
                    // A header cell is plain inline text, never paragraph-split
                    // or style-wrapped.
                    simple.rendered().to_string()
                } else if cell.style() == ColumnStyle::Literal {
                    format!(
                        "<div class=\"literal\"><pre>{}</pre></div>",
                        simple.rendered()
                    )
                } else {
                    cell_paragraphs(cell, simple.rendered())
                }
            }

            // `TableCellContent` is non-exhaustive; a content variant this
            // renderer does not know renders an empty cell.
            _ => String::new(),
        };

        let tag = if is_head || cell.style() == ColumnStyle::Header {
            "th"
        } else {
            "td"
        };
        let h_align = match cell.h_align() {
            HorizontalAlignment::Left => "left",
            HorizontalAlignment::Center => "center",
            HorizontalAlignment::Right => "right",
        };
        let v_align = match cell.v_align() {
            VerticalAlignment::Top => "top",
            VerticalAlignment::Middle => "middle",
            VerticalAlignment::Bottom => "bottom",
        };
        let colspan = if cell.colspan() > 1 {
            format!(" colspan=\"{}\"", cell.colspan())
        } else {
            String::new()
        };
        let rowspan = if cell.rowspan() > 1 {
            format!(" rowspan=\"{}\"", cell.rowspan())
        } else {
            String::new()
        };

        self.line(&format!(
            "<{tag} class=\"tableblock halign-{h_align} valign-{v_align}\"{colspan}{rowspan}{style}>{content}</{tag}>"
        ));
    }

    /// The `style` attribute (with a leading space) for each cell of a table,
    /// or an empty string.
    ///
    /// Asciidoctor stamps `style="background-color: …;"` on every cell when the
    /// `cellbgcolor` document attribute is set, reading its value as it renders
    /// each cell. This crate honors the document-attribute form (uniform across
    /// the table). Asciidoctor's per-cell form, set through inline attribute
    /// entries (`{set:cellbgcolor:…}`), is not supported, because
    /// `asciidoc-parser` does not implement those.
    ///
    /// The value is document-controlled and lands inside a quoted attribute, so
    /// a stray `"` is escaped to keep it from breaking out and injecting
    /// markup. This is a deliberate divergence: Asciidoctor interpolates the
    /// value raw. An attribute entry has had its other special characters
    /// escaped already, so those stay as they are.
    fn cell_style(&self) -> String {
        match self.attributes.text("cellbgcolor") {
            Some(color) => format!(" style=\"background-color: {};\"", escape_quote(&color)),
            None => String::new(),
        }
    }

    /// Emits the inner content shared by wrapper blocks (open, quote,
    /// admonition): a compound block recurses over its nested blocks, while a
    /// simple block emits its rendered content on its own line, unwrapped (no
    /// `<p>`), matching Asciidoctor.
    fn wrapped_content<'src>(&mut self, block: &'src Block<'src>) {
        if block.content_model() == ContentModel::Compound {
            self.content(block.child_blocks());
        } else {
            let content = block.rendered_content().unwrap_or_default();
            self.line(content);
        }
    }

    /// A section: `<div class="sectN"><hM id>title</hM>…</div>`. Level-1
    /// sections wrap their body in `<div class="sectionbody">`; deeper levels
    /// place children directly after the heading. Discrete headings render as a
    /// bare heading with no wrapper.
    fn section<'src>(&mut self, block: &'src Block<'src>, section: &'src SectionBlock<'src>) {
        let level = section.level();
        let heading_level = (level + 1).min(6);

        // `Block::id()` now surfaces a section's auto-generated id (it
        // delegates to the `SectionBlock` override), so the block-level
        // accessor is enough.
        let id = block.id();
        let title = self.section_heading_title(block, section);

        if section.section_type() == SectionType::Discrete {
            // Asciidoctor renders a discrete heading as a bare `<hN>` whose
            // leading class is the style keyword that declared it — `float` or
            // `discrete` — followed by any roles, e.g. `class="float role"`.
            // The parser exposes the keyword through `declared_style`; it
            // defaults to `discrete` for the rare case one is not recorded.
            let style = block.declared_style().unwrap_or("discrete");
            self.line(&format!(
                "<h{heading_level}{}{}{}>{title}</h{heading_level}>",
                id_attribute(id),
                class_attribute(style, &block.roles()),
                source_line_attribute(self.source_line(block))
            ));
            return;
        }

        // `sectlinks` / `sectanchors` inject `<a>` elements into a non-discrete
        // heading, keyed off the section's own id.
        let title = self.decorate_section_heading(&title, id);

        if level == 0 {
            // A level-0 section — a book part, or a document title demoted by
            // block metadata above it — renders as a bare `<h1 class="sect0">`:
            // Asciidoctor puts the class and id on the heading itself and emits
            // the section's blocks directly after it, with no wrapping `<div>`
            // and no `sectionbody`.
            self.line(&format!(
                "<h{heading_level}{}{}{}>{title}</h{heading_level}>",
                id_attribute(id),
                class_attribute("sect0", &block.roles()),
                source_line_attribute(self.source_line(block))
            ));
            self.content(block.child_blocks());
            return;
        }

        self.line(&format!(
            "<div{}{}>",
            class_attribute(&format!("sect{level}"), &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
        self.line(&format!(
            "<h{heading_level}{}>{title}</h{heading_level}>",
            id_attribute(id)
        ));

        if level == 1 {
            self.line("<div class=\"sectionbody\">");
            self.content(block.child_blocks());
            self.line("</div>");
        } else {
            self.content(block.child_blocks());
        }

        self.line("</div>");
    }

    /// Builds a section heading's displayed text, applying Asciidoctor's
    /// `captioned_title` precedence: a captioned section (an appendix carries
    /// an `"Appendix A: "` / `"A. "` caption prefix) shows its caption
    /// ahead of the title; otherwise a numbered section (`sectnums`) shows
    /// its section number as a `"1.1. "` prefix; otherwise the bare title.
    /// The parser assigns the number and caption, so the renderer only lays
    /// out the prefix. The title itself already has inline substitutions
    /// applied.
    fn section_heading_title<'src>(
        &self,
        block: &'src Block<'src>,
        section: &'src SectionBlock<'src>,
    ) -> String {
        let title = section.section_title();

        if let Some(caption) = block.caption() {
            format!("{caption}{title}")
        } else if let Some(number) = section.section_number() {
            format!("{number}. {title}")
        } else {
            title.to_string()
        }
    }

    /// Applies the `sectlinks` and `sectanchors` decorations to a section
    /// heading's title, matching Asciidoctor's `convert_section`. Both toggles
    /// key off the section's own `id`; a section without an id is left
    /// untouched. `sectlinks` wraps the title text in `<a class="link">`, and
    /// `sectanchors` then adds an `<a class="anchor">` self-link before (or,
    /// with `:sectanchors: after`, after) the whole thing.
    fn decorate_section_heading(&self, title: &str, id: Option<&str>) -> String {
        let Some(id) = id else {
            return title.to_string();
        };

        let href = escape_quote(id);

        // `sectlinks` wraps the title text in a self-link. A leading run of
        // supplemental inline anchors (`[[fu]]` → `<a id="fu"></a>`) must stay
        // a *sibling before* the link rather than nesting inside it — an `<a>`
        // cannot contain another `<a>` under html5 tree construction — so the
        // link opens only after those anchors.
        let mut title = if self.attributes.is_set("sectlinks") {
            let split = leading_anchors_len(title);
            let (leading, text) = title.split_at(split);

            format!("{leading}<a class=\"link\" href=\"#{href}\">{text}</a>")
        } else {
            title.to_string()
        };

        if self.attributes.is_set("sectanchors") {
            let anchor = format!("<a class=\"anchor\" href=\"#{href}\"></a>");

            if self.attributes.text("sectanchors").as_deref() == Some("after") {
                title.push_str(&anchor);
            } else {
                title.insert_str(0, &anchor);
            }
        }

        title
    }

    /// The preamble: content between the doctitle and the first section,
    /// wrapped as `<div id="preamble"><div
    /// class="sectionbody">…</div></div>`.
    ///
    /// Asciidoctor discards comments as it parses, so one that holds nothing
    /// else is no preamble.
    fn preamble<'src>(&mut self, block: &'src Block<'src>) {
        let is_empty = block
            .child_blocks()
            .all(|child| renders_nothing(child) || matches!(child, Block::DocumentAttribute(_)));
        if is_empty {
            // The attribute entries still have to take effect.
            self.blocks(block.child_blocks());
            return;
        }

        self.line(&format!(
            "<div id=\"preamble\"{}>",
            source_line_attribute(self.source_line(block))
        ));
        self.line("<div class=\"sectionbody\">");
        self.content(block.child_blocks());
        self.line("</div>");

        // A `preamble`-placed TOC follows the preamble's `sectionbody`, still
        // inside the `<div id="preamble">`, matching Asciidoctor's
        // `convert_preamble`.
        if self.toc_mode == TocMode::Preamble && !self.toc_html.is_empty() {
            self.line(&self.toc_html.clone());
        }

        self.line("</div>");
    }

    /// Emits the `toc::[]` block macro's table of contents (Asciidoctor's
    /// `convert_toc`), the `macro` placement's counterpart to the header /
    /// preamble TOC built by [`render_toc`]. The macro carries its own
    /// per-TOC overrides: `id` (which also renames the title block's id to
    /// `<id>title`), a block `title` (over `toc-title`), `levels` (over
    /// `toclevels`), and a `role` (over `toc-class`).
    ///
    /// When the document does not defer its TOC to a macro — `toc` is off,
    /// `toc-placement` is not `macro`, or there are no sections to list — the
    /// macro emits Asciidoctor's `<!-- toc disabled -->` placeholder instead.
    fn toc_macro<'src>(&mut self, block: &'src Block<'src>, toc: &'src TocBlock<'src>) {
        // The macro's `levels` attribute (or one on the line above it)
        // overrides `toclevels` for this TOC only.
        let macro_levels = toc
            .macro_attrlist()
            .named_attribute("levels")
            .or_else(|| block.attrlist()?.named_attribute("levels"))
            .map(|attr| usize::try_from(ruby_to_i(attr.value())).unwrap_or_default());

        // The macro renders a TOC only when this document defers to it. The
        // outline and the default title/class come from the top-level
        // `Document` or, in a nested AsciiDoc cell sub-renderer (which holds no
        // `Document`), from the cell's own TOC context. Anything else falls
        // through to the placeholder below.
        //
        // A `Macro`-mode renderer always has exactly one of `header` /
        // `cell_toc`, so the final `else` is a defensive, unreachable
        // catch-all (hence uncovered) that keeps the expression exhaustive.
        let (outline, default_title, default_class) = if self.toc_mode != TocMode::Macro {
            (String::new(), String::new(), String::new())
        } else if let Some(header) = self.header {
            (
                crate::outline::render_outline_blocks(
                    header.document.child_blocks(),
                    macro_levels.unwrap_or_else(|| self.attributes.toc_levels()),
                    self.attributes.sectnumlevels(),
                ),
                self.attributes.toc_title().into_owned(),
                self.attributes.toc_class().into_owned(),
            )
        } else if let Some(cell_toc) = self.cell_toc.as_ref() {
            let levels = macro_levels.unwrap_or(cell_toc.toclevels);

            (
                crate::outline::render_outline_blocks(
                    cell_toc.blocks.iter(),
                    levels,
                    cell_toc.sectnumlevels,
                ),
                cell_toc.title.clone(),
                cell_toc.class.clone(),
            )
        } else {
            (String::new(), String::new(), String::new())
        };

        // No sections yields an empty outline, which is Asciidoctor's
        // `doc.sections?` guard — emit the placeholder comment.
        if outline.is_empty() {
            self.line("<!-- toc disabled -->");
            return;
        }

        // An explicit `id` renames both the container and — suffixed with
        // `title` — the title block; absent, they fall back to `toc` /
        // `toctitle`.
        let (id_attr, title_id_attr) = match block.id() {
            Some(id) => (
                format!(" id=\"{}\"", escape_quote(id)),
                format!(" id=\"{}title\"", escape_quote(id)),
            ),
            None => (" id=\"toc\"".to_string(), " id=\"toctitle\"".to_string()),
        };

        // A block title overrides `toc-title`; the block's role(s) override
        // `toc-class`.
        let title = block.title().map(str::to_string).unwrap_or(default_title);

        // The role can arrive two ways: as a `role=` attribute inside the macro
        // (`toc::[role=…]`) or as the block's role shorthand on the line above
        // (`[.role]`). Asciidoctor folds both into `node.role`, with the
        // macro's own `role=` winning; an absent role falls back to
        // `toc-class`.
        let class = toc
            .macro_attrlist()
            .named_attribute("role")
            .map(|attr| attr.value().to_string())
            .or_else(|| {
                let roles = block.roles();
                (!roles.is_empty()).then(|| roles.join(" "))
            })
            .unwrap_or(default_class);

        self.line(&format!(
            "<div{id_attr} class=\"{}\"{}>",
            escape_quote(&class),
            source_line_attribute(self.source_line(block))
        ));
        self.line(&format!(
            "<div{title_id_attr} class=\"title\">{title}</div>"
        ));
        self.line(&outline);
        self.line("</div>");
    }

    /// A break: `<hr>` for a thematic break, or Asciidoctor's page-break
    /// `<div>` for a page break.
    fn break_block(&mut self, brk: &Break<'_>) {
        let source_line = source_line_attribute(self.source_locations.then(|| brk.span().line()));
        match brk.kind() {
            BreakType::Thematic => self.line(&format!("<hr{source_line}>")),
            BreakType::Page => self.line(&format!(
                "<div style=\"page-break-after: always;\"{source_line}></div>"
            )),

            // `BreakType` is non-exhaustive; a break type this renderer does
            // not know falls back to the placeholder comment.
            _ => self.unsupported("break"),
        }
    }

    /// Builds the `src` (or `data`) reference for an image or image-mode icon,
    /// a port of Asciidoctor's `AbstractNode#image_uri`.
    ///
    /// When the document sets `data-uri` and the safe mode is below `Secure`,
    /// the referenced file is embedded as a base64 `data:` URI (see
    /// [`generate_data_uri`](Self::generate_data_uri)) instead of linked. Two
    /// cases are *not* embedded, matching Asciidoctor when `allow-uri-read` is
    /// off (remote reads are a non-goal here — see the crate's `allow-uri-read`
    /// non-goal): a `target` that is itself a URI, and a relative `target`
    /// under a URI `asset_dir` (e.g. an `imagesdir` pointing at a CDN).
    /// Both fall through to the plain [`media_uri`] reference, exactly as
    /// when `data-uri` is unset. `asset_dir` is the asset directory the
    /// target resolves against — `imagesdir` for an image, `iconsdir` for
    /// an icon.
    fn image_uri(&self, target: &str, asset_dir: &str) -> String {
        // `data-uri` embedding applies only below `Secure` (the same gate as
        // the SVG modes), and never to a URI target or under a URI
        // asset directory — those would need a network read this crate
        // does not perform, so they pass through unchanged
        // (Asciidoctor's no-`allow-uri-read` behavior).
        if self.attributes.is_set("data-uri")
            && self.svg_below_secure
            && !looks_like_uri(target)
            && !looks_like_uri(asset_dir)
        {
            return self.generate_data_uri(target, asset_dir);
        }

        media_uri(target, asset_dir)
    }

    /// Reads the local image at `target` (resolved against `asset_dir` within
    /// the base directory) and returns a base64 `data:` URI embedding it — a
    /// port of Asciidoctor's `AbstractNode#generate_data_uri`.
    ///
    /// The MIME type is derived from the target's extension
    /// ([`data_uri_mimetype`]). The file is resolved the way Asciidoctor's
    /// `normalize_system_path` resolves it — `target` against `asset_dir`,
    /// confined to the base directory's jail under `safe`/`server` — and read
    /// as raw bytes, through [`files`](Self::files). An unreadable target
    /// (missing, outside the jail, or — as without a base directory —
    /// unresolvable) is reported and yields an *empty* data URI
    /// (`data:<mime>;base64,`), matching Asciidoctor's fallback for an image it
    /// cannot embed.
    fn generate_data_uri(&self, target: &str, asset_dir: &str) -> String {
        let mimetype = data_uri_mimetype(target);

        let bytes = self.files.read_image(asset_dir, target);
        match bytes {
            Some(bytes) => format!("data:{mimetype};base64,{}", crate::base64::encode(&bytes)),
            None => format!("data:{mimetype};base64,"),
        }
    }

    /// `<div class="imageblock …"><div class="content"><img
    /// …></div>[title]</div>`, matching Asciidoctor's `convert_image` for a
    /// block image (`image::…[]`).
    ///
    /// The `<img>` carries the resolved `src` (the target joined with
    /// `imagesdir`, or — under `data-uri` below `Secure` — the image embedded
    /// as a base64 `data:` URI; see [`image_uri`](Self::image_uri)), the
    /// `alt` text (an explicit value, else the target's basename with
    /// `_`/`-` turned into spaces), and any `width`/`height`. A `link`
    /// wraps the image in `<a class="image">`. The wrapper's classes are
    /// `imageblock`, then a `float` role, then a `text-<align>` class, then
    /// the block's roles (see [`media_roles`](Self::media_roles)); a titled
    /// image gains a captioned `Figure N.` title *after* its content
    /// (unlike most blocks, whose title precedes their content).
    ///
    /// Below `Secure`, an interactive SVG target
    /// (`opts=interactive`) renders as an `<object>`, and an `opts=inline` SVG
    /// embeds the file's `<svg>` contents directly (see the SVG handling
    /// below); at `Secure` or above both fall back to a plain `<img>`.
    /// Under `data-uri` (below `Secure`) the `<img>`/`<object>`
    /// `src`/`data` is the image embedded as a base64 `data:` URI (see
    /// [`image_uri`](Self::image_uri)). A `title=` given *inside* the macro
    /// is not yet promoted to the figure caption (the parser surfaces it
    /// only as a macro attribute); use the `.Title` block line.
    fn image<'src>(&mut self, block: &'src Block<'src>, media: &'src MediaBlock<'src>) {
        let attrs = MediaAttrs::new(block, media.macro_attrlist());
        let target = media.resolved_target();

        // Left uncalled for an inline SVG, which must not be read (and reported
        // if that fails) a second time under `data-uri`.
        let src = || {
            let url = self
                .image_targets
                .and_then(|resolver| {
                    let target = image_target_resolver::plain_block_target(media);
                    image_target_resolver::resolve_url(resolver, &target)
                })
                .unwrap_or_else(|| self.image_uri(target, &self.imagesdir()));
            escape_quote(&url)
        };

        // Asciidoctor's `attributes['alt'] ||= style || default-alt`: an
        // explicit alt from the macro (or block attribute line) wins;
        // failing that, the block attribute line's *style* (its first
        // positional, e.g. `[Tiger]`) stands in as the alt; failing
        // that, the alt is auto-derived from the target's basename.
        // The parser resolves all of that and applies the special-character
        // (and, for an explicit alt, replacement) substitutions; `alt_attr`
        // additionally attribute-encodes the `"` for use inside `alt="…"`,
        // while `alt_span` stays raw for a `<span class="alt">`
        // (matching Asciidoctor's `encode_attribute_value node.alt` vs.
        // bare `node.alt`).
        //
        // A caller's resolver can supply another auto-derived alt.
        let default_alt = self
            .image_targets
            .filter(|_| attrs.positional("alt", 1).is_none())
            .filter(|_| !image_target_resolver::has_alt_above(block, media))
            .and_then(|resolver| {
                let target = image_target_resolver::plain_block_target(media);
                image_target_resolver::default_alt(resolver, &target)
            });
        let alt_span = default_alt
            .as_deref()
            .or_else(|| media.alt())
            .unwrap_or_default();
        let alt_attr = alt_span.replace('"', "&quot;");

        let mut dimensions = String::new();

        if let Some(width) = attrs.positional("width", 2) {
            dimensions.push_str(&format!(" width=\"{}\"", escape_quote(width)));
        }

        if let Some(height) = attrs.positional("height", 3) {
            dimensions.push_str(&format!(" height=\"{}\"", escape_quote(height)));
        }

        // An SVG target (`format=svg`, or a target *containing* `.svg`) can be
        // referenced two security-sensitive ways, each enabled only below the
        // `Secure` safe mode (at `Secure` or above — the API default — it falls
        // through to a plain `<img>`), matching Asciidoctor's `convert_image`:
        //
        // * `opts=inline` embeds the SVG *file's contents* directly as an
        //   `<svg>` element (read through a [`FileReader`], prepared by
        //   [`svg_file_handler::prepare_inline_svg`]); when the file cannot be
        //   read it falls back to a `<span class="alt">`, as Asciidoctor does.
        // * `opts=interactive` embeds a live `<object>` so its scripting and
        //   links stay active, with a `fallback` image (or the alt text)
        //   nested.
        //
        // `inline` takes precedence over `interactive`, matching Asciidoctor's
        // `if node.option? 'inline' … elsif node.option? 'interactive'`.
        //
        // The target test is a deliberate port of Asciidoctor's case-sensitive
        // substring check (`target.include? '.svg'`), quirks included: a
        // `.contains` (not an extension match) treats `chart.svg.png` as an
        // SVG, and an uppercase `.SVG` is *not* matched. Both are
        // verified to match Asciidoctor 2.0.26, so they are kept rather
        // than "corrected".
        let is_svg = attrs.named("format") == Some("svg") || target.contains(".svg");

        let inline = attrs.has_option("inline");
        let interactive = attrs.has_option("interactive");

        let mut img = if is_svg && self.svg_below_secure && inline {
            // Embed the SVG file's contents as an `<svg>`. The file is read
            // from its plain web path (`media_uri`), *not* `src`:
            // under `data-uri`, `src` is a `data:` URI, but
            // `opts=inline` embeds the file contents regardless
            // (Asciidoctor reads the file for inline SVG independent
            // of `data-uri`). When it can't be read (no base directory, a
            // missing/unreadable file, or empty contents), fall back to the alt
            // text — raw, as Asciidoctor emits it.
            self.inline_svg(
                &media_uri(target, &self.imagesdir()),
                attrs.positional("width", 2),
                attrs.positional("height", 3),
            )
            .unwrap_or_else(|| format!("<span class=\"alt\">{alt_span}</span>"))
        } else if is_svg && self.svg_below_secure && interactive {
            // The content nested inside the `<object>`, shown when a user agent
            // can't render it: a `fallback` image if one is supplied, otherwise
            // the alt text (emitted raw, as Asciidoctor does).
            let fallback = match attrs.named("fallback") {
                Some(fallback) => format!(
                    "<img src=\"{}\" alt=\"{alt_attr}\"{dimensions}>",
                    escape_quote(&self.image_uri(fallback, &self.imagesdir())),
                ),

                None => format!("<span class=\"alt\">{alt_span}</span>"),
            };

            format!(
                "<object type=\"image/svg+xml\" data=\"{}\"{dimensions}>{fallback}</object>",
                src(),
            )
        } else {
            format!("<img src=\"{}\" alt=\"{alt_attr}\"{dimensions}>", src(),)
        };

        // A `link` wraps the image in an anchor whose `href` is the link value
        // verbatim (Asciidoctor 2.0.26 does not resolve `link=self` to the
        // image's own `src`). Its `append_link_constraint_attrs` adds
        // `target`/`rel` from `window` and the `nofollow`/`noopener` options.
        if let Some(link) = attrs.named("link") {
            let window = attrs.named("window");

            let nofollow = attrs.has_option("nofollow");
            let noopener = attrs.has_option("noopener");

            img = format!(
                "<a class=\"image\" href=\"{}\"{}>{img}</a>",
                escape_quote(link),
                link_constraint_attrs(window, nofollow, noopener),
            );
        }

        // The wrapper classes follow Asciidoctor's order: `imageblock`, then
        // the `float` role, then a `text-<align>` class, then the
        // block's roles (a macro `role=` overrides the block line's
        // roles — see `media_roles`).
        let mut classes = String::from("imageblock");

        if let Some(float) = attrs.named("float") {
            classes.push(' ');
            classes.push_str(&escape_quote(float));
        }

        if let Some(align) = attrs.named("align") {
            classes.push_str(&format!(" text-{}", escape_quote(align)));
        }

        for role in self.media_roles(block, media) {
            classes.push(' ');
            classes.push_str(&escape_quote(role));
        }

        self.line(&format!(
            "<div{} class=\"{classes}\"{}>",
            id_attribute(block.id()),
            source_line_attribute(self.source_line(block))
        ));
        self.line("<div class=\"content\">");
        self.line(&img);
        self.line("</div>");

        // A block image places its captioned title *after* the content div.
        if let Some(title) = block.title() {
            let caption = block.caption().unwrap_or_default();
            self.line(&format!("<div class=\"title\">{caption}{title}</div>"));
        }

        self.line("</div>");
    }

    /// Reads and prepares the SVG file at `src` for inline embedding in a block
    /// image (`image::…[opts=inline]`), or `None` when the SVG cannot be
    /// embedded — no base directory anchors the read (the plain string
    /// [`convert`](crate::convert)), the file is missing/unreadable, or its
    /// contents are empty — so the caller falls back to the alt text.
    ///
    /// `src` is the resolved web-path `src` (the target joined with
    /// `imagesdir`), the same value passed to the parser's inline-image
    /// handler. It is resolved against the base directory and confined by the
    /// safe mode's jail ([`FileReader::read_svg`]),
    /// then prepared — preamble stripped and dimensions rewritten when
    /// `width`/`height` are given — by
    /// [`svg_file_handler::prepare_inline_svg`].
    fn inline_svg(&self, src: &str, width: Option<&str>, height: Option<&str>) -> Option<String> {
        let raw = self.files.read_svg(src)?;
        svg_file_handler::prepare_inline_svg(raw, width, height)
    }

    /// The role(s) placed on a media block's wrapper, matching Asciidoctor's
    /// `node.role`. A `role=` attribute *inside* the macro
    /// (`video::x[role=…]`) wins outright over the block's shorthand role(s)
    /// on the line above (`[.role]`), rather than merging with them.
    fn media_roles<'src>(
        &self,
        block: &'src Block<'src>,
        media: &'src MediaBlock<'src>,
    ) -> Vec<&'src str> {
        match media.macro_attrlist().named_attribute("role") {
            Some(role) => role.value().split_whitespace().collect(),
            None => block.roles(),
        }
    }

    /// The URI-scheme prefix for a hosted video embed — `"https:"` for the
    /// default `asset-uri-scheme`, or `""` when it is empty (yielding a
    /// scheme-relative `//…` URL), mirroring Asciidoctor's `convert_video`.
    fn asset_uri_scheme_prefix(&self) -> String {
        asset_uri_scheme_prefix(&self.attributes)
    }

    /// The `#t=<start>,<end>` media fragment appended to a self-hosted
    /// `<video>`/`<audio>` `src`, or an empty string when neither bound is
    /// given. Mirrors Asciidoctor's `#t=#{start || ''}#{end ? ",#{end}" : ''}`,
    /// so a lone `end` yields `#t=,<end>`.
    fn time_anchor(start: Option<&str>, end: Option<&str>) -> String {
        if start.is_none() && end.is_none() {
            return String::new();
        }

        format!(
            "#t={}{}",
            start.unwrap_or_default(),
            end.map(|e| format!(",{e}")).unwrap_or_default()
        )
    }

    /// `<div class="videoblock …">` wrapping either a self-hosted `<video>` or,
    /// when the `poster` attribute names a hosted service, a `youtube`/`vimeo`
    /// `<iframe>` embed — a port of Asciidoctor's `convert_video`.
    fn video<'src>(&mut self, block: &'src Block<'src>, media: &'src MediaBlock<'src>) {
        let attrs = &MediaAttrs::new(block, media.macro_attrlist());

        // The `float` and `text-<align>` classes sit between the base
        // `videoblock` class and any role(s).
        let mut classes = vec!["videoblock".to_string()];
        if let Some(float) = attrs.named("float") {
            classes.push(escape_quote(float));
        }
        if let Some(align) = attrs.named("align") {
            classes.push(format!("text-{}", escape_quote(align)));
        }
        for role in self.media_roles(block, media) {
            classes.push(escape_quote(role));
        }

        self.line(&format!(
            "<div{} class=\"{}\"{}>",
            id_attribute(block.id()),
            classes.join(" "),
            source_line_attribute(self.source_line(block))
        ));
        self.block_title(block);
        self.line("<div class=\"content\">");

        // `width`/`height` are shared by the self-hosted and embed forms
        // (positional 2 and 3, or named).
        let width = attrs.positional("width", 2);
        let height = attrs.positional("height", 3);
        let width_attr = width
            .map(|w| format!(" width=\"{}\"", escape_quote(w)))
            .unwrap_or_default();
        let height_attr = height
            .map(|h| format!(" height=\"{}\"", escape_quote(h)))
            .unwrap_or_default();

        // The `poster` attribute (positional 1, or named) selects the form: a
        // `vimeo`/`youtube` value is a hosted embed, anything else is a
        // self-hosted `<video>` whose poster image it supplies.
        let poster = attrs.positional("poster", 1);

        match poster {
            Some("vimeo") => self.video_vimeo(media, attrs, &width_attr, &height_attr),
            Some("youtube") => self.video_youtube(media, attrs, &width_attr, &height_attr),
            _ => self.video_self_hosted(media, attrs, poster, &width_attr, &height_attr),
        }

        self.line("</div>");
        self.line("</div>");
    }

    /// Emits the self-hosted `<video>` element (the `else` arm of
    /// `convert_video`): the resolved target as `src` with an optional `#t=`
    /// time fragment, the `poster`/`preload` attributes, and the
    /// `autoplay`/`muted`/`controls`/`loop` boolean options.
    fn video_self_hosted<'src>(
        &mut self,
        media: &'src MediaBlock<'src>,
        attrs: &MediaAttrs<'src>,
        poster: Option<&str>,
        width_attr: &str,
        height_attr: &str,
    ) {
        let poster_attr = match poster {
            Some(p) if !p.is_empty() => {
                format!(
                    " poster=\"{}\"",
                    escape_quote(&media_uri(p, &self.imagesdir()))
                )
            }

            _ => String::new(),
        };

        let preload_attr = match attrs.named("preload") {
            Some(p) if !p.is_empty() => format!(" preload=\"{}\"", escape_quote(p)),
            _ => String::new(),
        };

        let start = attrs.named("start");
        let end = attrs.named("end");
        let time_anchor = Self::time_anchor(start, end);

        let src = media_uri(media.resolved_target(), &self.imagesdir());
        let src = escape_quote(&format!("{src}{time_anchor}"));

        self.line(&format!(
            "<video src=\"{src}\"{width_attr}{height_attr}{poster_attr}{}{}{}{}{preload_attr}>",
            boolean_option(attrs, "autoplay", "autoplay"),
            boolean_option(attrs, "muted", "muted"),
            controls_option(attrs),
            boolean_option(attrs, "loop", "loop"),
        ));
        self.line("Your browser does not support the video tag.");
        self.line("</video>");
    }

    /// Emits the Vimeo `<iframe>` embed (the `poster=vimeo` arm of
    /// `convert_video`).
    fn video_vimeo<'src>(
        &mut self,
        media: &'src MediaBlock<'src>,
        attrs: &MediaAttrs<'src>,
        width_attr: &str,
        height_attr: &str,
    ) {
        // The target splits into `<video-id>/<hash>`; a `hash=` attribute
        // supplies the hash when the target carries none.
        let (target, hash) = match media.resolved_target().split_once('/') {
            Some((t, h)) => (t, Some(h)),
            None => (media.resolved_target(), None),
        };
        let hash = hash.or_else(|| attrs.named("hash"));

        // The query parameters, in Asciidoctor's order; the first present one
        // is introduced by `?` and the rest by `&amp;`.
        let mut params: Vec<String> = Vec::new();
        if let Some(hash) = hash {
            params.push(format!("h={hash}"));
        }
        if attrs.has_option("autoplay") {
            params.push("autoplay=1".to_string());
        }
        if attrs.has_option("loop") {
            params.push("loop=1".to_string());
        }
        if attrs.has_option("muted") {
            params.push("muted=1".to_string());
        }
        let query = join_query(&params);

        // The start time is a `#at=` fragment appended after the query.
        let start_anchor = attrs
            .named("start")
            .map(|s| format!("#at={}", s))
            .unwrap_or_default();

        let src = escape_quote(&format!(
            "{}//player.vimeo.com/video/{target}{query}{start_anchor}",
            self.asset_uri_scheme_prefix()
        ));

        self.line(&format!(
            "<iframe{width_attr}{height_attr} src=\"{src}\" frameborder=\"0\"{}></iframe>",
            allowfullscreen_attr(attrs),
        ));
    }

    /// Emits the YouTube `<iframe>` embed (the `poster=youtube` arm of
    /// `convert_video`).
    fn video_youtube<'src>(
        &mut self,
        media: &'src MediaBlock<'src>,
        attrs: &MediaAttrs<'src>,
        width_attr: &str,
        height_attr: &str,
    ) {
        let rel = if attrs.has_option("related") { 1 } else { 0 };

        // Every parameter after the leading `?rel=` is introduced by `&amp;`.
        let named_param = |name: &str, key: &str| {
            attrs
                .named(name)
                .map(|a| format!("&amp;{key}={}", a))
                .unwrap_or_default()
        };
        let start_param = named_param("start", "start");
        let end_param = named_param("end", "end");
        let autoplay_param = flag_param(attrs, "autoplay", "&amp;autoplay=1");
        let has_loop = attrs.has_option("loop");
        let loop_param = flag_param(attrs, "loop", "&amp;loop=1");
        let mute_param = flag_param(attrs, "muted", "&amp;mute=1");
        let controls_param = flag_param(attrs, "nocontrols", "&amp;controls=0");

        // Fullscreen can be controlled by a query parameter and an attribute.
        let (fs_param, fs_attribute) = if attrs.has_option("nofullscreen") {
            ("&amp;fs=0", "")
        } else {
            ("", " allowfullscreen")
        };
        let modest_param = flag_param(attrs, "modest", "&amp;modestbranding=1");
        let theme_param = named_param("theme", "theme");
        let hl_param = named_param("lang", "hl");

        // Parse `<video-id>/<list-id>`; failing a list, parse a dynamic
        // `<id1>,<id2>,…` playlist. Named `list=`/`playlist=` attributes fill
        // in when the target carries neither.
        let (mut target, list) = match media.resolved_target().split_once('/') {
            Some((t, l)) => (t, Some(l)),
            None => (media.resolved_target(), None),
        };
        let list = list.or_else(|| attrs.named("list"));

        let list_param = if let Some(list) = list {
            format!("&amp;list={list}")
        } else {
            let (id, playlist) = match target.split_once(',') {
                Some((id, playlist)) => (id, Some(playlist)),
                None => (target, None),
            };
            target = id;
            let playlist = playlist.or_else(|| attrs.named("playlist"));
            if let Some(playlist) = playlist {
                format!("&amp;playlist={target},{playlist}")
            } else if has_loop {
                // A loop needs an explicit playlist; fall back to the video id.
                format!("&amp;playlist={target}")
            } else {
                String::new()
            }
        };

        let src = escape_quote(&format!(
            "{}//www.youtube.com/embed/{target}?rel={rel}{start_param}{end_param}{autoplay_param}{loop_param}{mute_param}{controls_param}{list_param}{fs_param}{modest_param}{theme_param}{hl_param}",
            self.asset_uri_scheme_prefix()
        ));

        self.line(&format!(
            "<iframe{width_attr}{height_attr} src=\"{src}\" frameborder=\"0\"{fs_attribute}></iframe>"
        ));
    }

    /// `<div class="audioblock …">` wrapping a self-hosted `<audio>` element —
    /// a port of Asciidoctor's `convert_audio`. Audio has no poster, width,
    /// height, or hosted-service embeds.
    fn audio<'src>(&mut self, block: &'src Block<'src>, media: &'src MediaBlock<'src>) {
        let attrs = &MediaAttrs::new(block, media.macro_attrlist());

        self.line(&format!(
            "<div{} class=\"{}\"{}>",
            id_attribute(block.id()),
            class_list("audioblock", &self.media_roles(block, media)),
            source_line_attribute(self.source_line(block))
        ));
        self.block_title(block);
        self.line("<div class=\"content\">");

        let start = attrs.named("start");
        let end = attrs.named("end");
        let time_anchor = Self::time_anchor(start, end);

        let src = media_uri(media.resolved_target(), &self.imagesdir());
        let src = escape_quote(&format!("{src}{time_anchor}"));

        self.line(&format!(
            "<audio src=\"{src}\"{}{}{}>",
            boolean_option(attrs, "autoplay", "autoplay"),
            controls_option(attrs),
            boolean_option(attrs, "loop", "loop"),
        ));
        self.line("Your browser does not support the audio tag.");
        self.line("</audio>");

        self.line("</div>");
        self.line("</div>");
    }

    /// Opens `<div id=… class="<base> <roles>">` for a leaf block wrapper.
    fn open_block_wrapper<'src>(&mut self, block: &'src Block<'src>, base_class: &str) {
        self.line(&format!(
            "<div{}{}{}>",
            id_attribute(block.id()),
            class_attribute(base_class, &block.roles()),
            source_line_attribute(self.source_line(block))
        ));
    }

    /// The block's source line, when
    /// [`source_locations`](Self::source_locations) is enabled — the
    /// `data-source-line` value for its outermost container. `None` when the
    /// feature is off, so call sites splice nothing.
    fn source_line<'src>(&self, block: &'src Block<'src>) -> Option<usize> {
        self.source_locations.then(|| block.span().line())
    }

    /// Emits the block's `<div class="title">…</div>`, if it has a title. The
    /// title text has already had substitutions applied by the parser.
    fn block_title<'src>(&mut self, block: &'src Block<'src>) {
        if let Some(title) = block.title() {
            self.line(&format!("<div class=\"title\">{title}</div>"));
        }
    }

    /// Emits a *captioned* block's `<div class="title">…</div>`, if it has a
    /// title: the caption prefix (a ready-made `"Example 1. "` label from the
    /// parser, including its trailing separator and space) is placed ahead of
    /// the title text. A block with a caption but no title emits nothing, and a
    /// titled block with no caption falls back to the bare title — matching
    /// [`block_title`](Self::block_title). Both the caption and the title have
    /// already had substitutions applied by the parser.
    fn captioned_title<'src>(&mut self, block: &'src Block<'src>) {
        if let Some(title) = block.title() {
            let caption = block.caption().unwrap_or_default();
            self.line(&format!("<div class=\"title\">{caption}{title}</div>"));
        }
    }

    /// Emits a visible placeholder for a construct that the renderer does not
    /// handle, keeping the output well-formed while making the gap obvious.
    fn unsupported(&mut self, context: &str) {
        self.line(&format!(
            "<!-- asciidoc-html5: unsupported block context '{context}' -->"
        ));
    }
}

/// Which horizontal band of a table a row belongs to. The head band renders its
/// cells as `<th>` and never paragraph-wraps or style-wraps them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TableSection {
    Head,
    Body,
    Foot,
}

/// The width of a table as a percentage, or `None` when the table has no
/// `width` attribute.
///
/// This reads the raw attribute rather than [`TableBlock::width`], which
/// accepts only a whole number. Asciidoctor reads the leading integer
/// (`33.5%` is `33`) and takes a result outside 1 to 100 as 100.
///
/// A `width` of `0` or `0%` counts as no width, as it does in
/// `asciidoc-parser`. Asciidoctor writes `width: 0%;` there.
fn table_width(table: &TableBlock<'_>) -> Option<i64> {
    let value = table.attrlist()?.named_attribute("width")?.value();
    if matches!(value, "0" | "0%") {
        return None;
    }

    Some(match ruby_to_i(value) {
        width @ 1..=100 => width,
        _ => 100,
    })
}

/// The formatted percentage-width string for every column, mirroring
/// Asciidoctor's `Table#assign_column_widths` (round to 4 decimal places,
/// donating any balance to the final column).
///
/// A `~` autowidth column contributes no proportional width; the remaining
/// 100% is split evenly across the autowidth columns. The strings are used only
/// for non-autowidth columns' `<col style>`, but every column is computed so
/// the balance donation lands on the correct final column.
///
/// Asciidoctor also has a "no base" path that divides the width equally when
/// the column-width total is zero; `asciidoc-parser` clamps every column width
/// to at least 1 (a `0` specifier keeps the default width of 1), so that total
/// is never zero and the path is unreachable here.
fn column_pcwidths(columns: &[TableColumn]) -> Vec<String> {
    let n = columns.len();

    // Autowidth (`~`) columns carry no proportional width; `width_base` is the
    // sum of the remaining columns' widths (matching Asciidoctor, which
    // excludes the `-1` autowidth widths from the base).
    let autowidth_count = columns.iter().filter(|c| c.is_autowidth()).count();
    let width_base: f64 = columns
        .iter()
        .filter(|c| !c.is_autowidth())
        .map(|c| c.width() as f64)
        .sum();

    // The autowidth columns absorb whatever the fixed columns leave of the
    // 100%, split evenly; the base then becomes the full 100. With any
    // fixed column `width_base` is already positive, and an all-autowidth
    // table lands here, so `base` is never zero.
    let mut base = width_base;
    let mut autowidth_value = 0.0;
    if autowidth_count > 0 && width_base <= 100.0 {
        autowidth_value = truncate4((100.0 - width_base) / autowidth_count as f64);
        base = 100.0;
    }

    let mut pcwidths = Vec::with_capacity(n);
    let mut total = 0.0_f64;
    let mut last = 0.0_f64;
    for col in columns {
        let width = if col.is_autowidth() {
            autowidth_value
        } else {
            col.width() as f64
        };
        let pc = truncate4(width * 100.0 / base);
        pcwidths.push(pc);
        total += pc;
        last = pc;
    }

    // Any rounding balance is donated to the final column (half-up rounding).
    if (total - 100.0).abs() > f64::EPSILON {
        if let Some(final_width) = pcwidths.last_mut() {
            *final_width = round4(100.0 - total + last);
        }
    }

    pcwidths.iter().map(|pc| format_pcwidth(*pc)).collect()
}

/// Truncates `value` toward zero to four decimal places (Ruby's
/// `Float#truncate 4`).
fn truncate4(value: f64) -> f64 {
    (value * 10000.0).trunc() / 10000.0
}

/// Rounds `value` half away from zero to four decimal places (Ruby's
/// `Float#round 4`).
fn round4(value: f64) -> f64 {
    (value * 10000.0).round() / 10000.0
}

/// Formats a percentage width the way Ruby prints it: a whole number drops its
/// decimals (`50`), otherwise up to four decimals with trailing zeros trimmed
/// (`33.3333`, `17.647`).
fn format_pcwidth(value: f64) -> String {
    let scaled = (value * 10000.0).round() as i64;
    let whole = scaled / 10000;
    let frac = (scaled % 10000).abs();
    if frac == 0 {
        return whole.to_string();
    }
    let frac = format!("{frac:04}");
    let frac = frac.trim_end_matches('0');
    format!("{whole}.{frac}")
}

/// Renders the paragraph content of a non-header, non-literal, non-AsciiDoc
/// cell, mirroring Asciidoctor's `Table::Cell#content`. `content` is the cell's
/// already-substituted inline text (its `Simple` rendered value).
///
/// The cell text is split into paragraphs on blank lines — but only when the
/// *raw* cell text contains a blank line, so a line reduced to blank by a
/// substitution (e.g. `{blank}`) does not split the paragraph. Each paragraph
/// is wrapped in `<p class="tableblock">`, and a styled column additionally
/// wraps the text in the style's inline element (`<em>`/`<strong>`/`<code>`).
/// An empty cell renders no `<p>` at all.
fn cell_paragraphs(cell: &TableCell<'_>, content: &str) -> String {
    // The style's inline wrapper (`e`/`s`/`m`); the default and header styles
    // add none.
    let (open, close) = match cell.style() {
        ColumnStyle::Emphasis => ("<em>", "</em>"),
        ColumnStyle::Strong => ("<strong>", "</strong>"),
        ColumnStyle::Monospace => ("<code>", "</code>"),
        _ => ("", ""),
    };
    let wrap = |para: &str| {
        if open.is_empty() {
            para.to_string()
        } else {
            format!("{open}{para}{close}")
        }
    };

    // The split decision keys off the raw (untrimmed, but stripped) cell
    // source, matching Asciidoctor's `@text.include? DOUBLE_LF`.
    let raw = cell.span().data().trim();
    let paragraphs: Vec<String> = if raw.contains("\n\n") {
        split_blank_lines(content).map(wrap).collect()
    } else if content.is_empty() {
        vec![]
    } else {
        vec![wrap(content)]
    };

    if paragraphs.is_empty() {
        String::new()
    } else {
        format!(
            "<p class=\"tableblock\">{}</p>",
            paragraphs.join("</p>\n<p class=\"tableblock\">")
        )
    }
}

/// Splits `text` on runs of two or more newlines (Asciidoctor's
/// `BlankLineRx = /\n{2,}/`), dropping any trailing empty segment the way
/// Ruby's `String#split` does.
fn split_blank_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut parts: Vec<&str> = vec![];
    let mut rest = text;
    while let Some((part, after)) = rest.split_once("\n\n") {
        parts.push(part);
        rest = after.trim_start_matches('\n');
    }
    parts.push(rest);

    // Ruby's default split trims trailing empty strings.
    while parts.last() == Some(&"") {
        parts.pop();
    }
    parts.into_iter()
}

/// Renders the nested document of an AsciiDoc (`a`) table cell to a body-only
/// HTML fragment (no trailing newline), the way Asciidoctor's
/// `cell.content` calls `@inner_document.convert`.
///
/// An `inline`-doctype cell renders just the inline content of its first block.
/// Otherwise the cell's blocks are rendered as embedded output, preceded by the
/// nested-document `<h1>` when the cell's title is shown, and (for an
/// `auto`-placed TOC) by the cell's leading table of contents.
fn render_cell_document<'s>(
    blocks: &'s [Block<'s>],
    title: Option<&str>,
    inline: bool,
    footnotes: &[FootnoteEntry],
    toc: CellTocConfig,
    parent: &Renderer<'_>,
    locked: HashSet<String>,
) -> String {
    if inline {
        // The inline doctype renders the first block's inline content; skip any
        // leading attribute-entry blocks (which carry no rendered content) so
        // the real first paragraph is what shows.
        return blocks
            .iter()
            .find_map(|block| block.rendered_content())
            .unwrap_or_default()
            .to_string();
    }

    // The cell is a standalone nested document with its own TOC. An
    // `auto`/`left`/`right`/`top`/`bottom` placement is built here and emitted
    // ahead of the content (like embedded output); a `macro` placement is built
    // at its `toc::[]` block from the cell blocks carried in `cell_toc`. As in
    // embedded output, a leading TOC uses the plain `toc` class (the
    // side-column layout the other classes drive isn't available), while
    // `toc-class` still rides through `cell_toc` for the macro form.
    let leading_toc = matches!(
        toc.mode,
        TocMode::Auto | TocMode::Left | TocMode::Right | TocMode::Top | TocMode::Bottom
    );

    let toc_html = if leading_toc {
        let outline =
            crate::outline::render_outline_blocks(blocks.iter(), toc.levels, toc.sectnumlevels);
        if outline.is_empty() {
            String::new()
        } else {
            toc_container("toc", &toc.title, &outline)
        }
    } else {
        String::new()
    };

    // The cell is a nested document that starts with its parent's attributes.
    // Its scopes are layers over the parent's, so no value is copied.
    let mut renderer = Renderer {
        out: String::new(),
        // The cell sub-renderer is handed a block slice, not a `Document`; the
        // `toc::[]` macro path reads the cell's TOC from `cell_toc` instead.
        header: None,
        custom_stylesheet: None,
        standalone: false,
        toc_mode: toc.mode,
        toc_html,
        cell_toc: Some(CellToc {
            blocks,
            toclevels: toc.levels,
            sectnumlevels: toc.sectnumlevels,
            title: toc.title,
            class: toc.class,
        }),
        attributes: Attributes::over(&parent.parse_attributes),
        parse_attributes: Attributes::over(&parent.parse_attributes),
        pending_entries: vec![],
        locked,
        source_highlighter: parent.source_highlighter,
        default_icontype: parent.default_icontype,
        svg_below_secure: parent.svg_below_secure,
        files: parent.files,
        image_targets: parent.image_targets,
        source_locations: parent.source_locations,
    };
    if let Some(title) = title {
        renderer.line(&format!("<h1>{title}</h1>"));
    }

    // An `auto`-placed TOC leads the cell body, after the optional title and
    // ahead of the content, mirroring embedded output (see
    // [`embedded_document`](Renderer::embedded_document)).
    if !renderer.toc_html.is_empty() {
        renderer.line(&renderer.toc_html.clone());
    }

    renderer.blocks(blocks.iter());

    // An AsciiDoc cell keeps its own footnote registry, isolated from the
    // enclosing document; Asciidoctor renders those footnotes as a cell-local
    // `#footnotes` block inside the cell content, after the cell's blocks. The
    // `footnote-number` counter is document-wide, so the indices (and thus the
    // `_footnotedef_N` ids) stay globally unique.
    if !footnotes.is_empty() && !renderer.attributes.is_set("nofootnotes") {
        renderer.footnotes_block(footnotes, "");
    }

    // `convert` joins its lines with no trailing newline; drop the one the
    // line-oriented renderer left behind.
    match renderer.out.strip_suffix('\n') {
        Some(trimmed) => trimmed.to_string(),
        None => renderer.out,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{rewrite_asciimath_breaks, strip_surrounding_blank_lines};
    use crate::{attributes::Attributes, Document, Options, ReferenceTime, SafeMode};

    // These renderer tests assert the standalone document shell (the
    // `<!DOCTYPE>`/`<head>`/`<body>` frame, the header, and the footer), so
    // they render in standalone mode explicitly. The string entry points
    // now default to embedded, body-only output, so
    // `convert`/`convert_with` are shadowed here to force
    // `standalone(true)`; the handful of embedded-output checks
    // call `crate::convert_with` directly instead.

    /// Converts `source` to a standalone document under the default safe mode —
    /// the standalone counterpart of [`crate::convert`].
    fn convert(source: &str) -> String {
        crate::convert_with(source, &Options::new().standalone(true))
    }

    /// Converts `source` to a standalone document under `options` — the
    /// standalone counterpart of [`crate::convert_with`].
    fn convert_with(source: &str, options: &Options) -> String {
        crate::convert_with(source, &options.clone().standalone(true))
    }

    /// Converts `source` with the given docinfo files (name → content) written
    /// to a fresh temp directory, under `Safe` safe mode with a primary file of
    /// `mydoc.adoc` in that directory (so both shared and private docinfo files
    /// resolve). `Safe` — not `Server` — is used because these sources enable
    /// docinfo from the *document* (`:docinfo:`), which `Server` and above
    /// forbid; and `Secure` disables docinfo resolution entirely.
    ///
    /// `tag` names the temp directory so concurrent tests do not collide.
    fn with_docinfo(tag: &str, source: &str, files: &[(&str, &str)]) -> String {
        let dir =
            std::env::temp_dir().join(format!("adoc-render-docinfo-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        for (name, content) in files {
            std::fs::write(dir.join(name), content).expect("write scratch file");
        }

        let html = convert_with(
            source,
            &Options::new()
                .safe_mode(SafeMode::Safe)
                .input_file(dir.join("mydoc.adoc")),
        );

        let _ = std::fs::remove_dir_all(&dir);
        html
    }

    /// Converts `source` under a safe mode below `Secure`, so the default
    /// stylesheet is embedded inline (`<style>`) rather than linked. The
    /// default (`Secure`) mode links it; these tests exercise the embed
    /// branch, which is the `adoc` CLI's default behavior.
    fn embed(source: &str) -> String {
        convert_with(source, &Options::new().safe_mode(SafeMode::Unsafe))
    }

    /// Extracts the body of the `<div id="content">…</div>` wrapper so tests
    /// can assert on block structure without repeating the document
    /// skeleton.
    fn content(html: &str) -> String {
        let start = html.find("<div id=\"content\">").expect("content div")
            + "<div id=\"content\">\n".len();
        // Fall back to the end of the string when there is no footer (e.g. a
        // `:nofooter:` document), so this helper never panics.
        let end = html[start..]
            .find("<div id=\"footer\">")
            .map_or(html.len(), |offset| start + offset);
        html[start..end].trim_end().to_string()
    }

    #[test]
    fn document_skeleton() {
        let html = convert("= Title\n\nHi.");
        assert!(html.starts_with("<!DOCTYPE html>\n<html lang=\"en\">\n"));
        assert!(html.contains("<meta charset=\"UTF-8\">"));
        assert!(html.contains("<title>Title</title>"));
        assert!(html.contains("<body class=\"article\">"));
        assert!(html.contains("<div id=\"header\">\n<h1>Title</h1>\n</div>"));
        assert!(html.trim_end().ends_with("</body>\n</html>"));
    }

    #[test]
    fn title_element_strips_markup_the_h1_keeps() {
        // The <title> element can't carry markup, so it uses the sanitized
        // doctitle (asciidoc-parser#1126): rendered formatting and inline
        // macros are stripped down to plain text, unlike the <h1>, which
        // keeps the rendered markup.
        let html = convert("= *Bold* _Title_\n\nHi.");
        assert!(html.contains("<title>Bold Title</title>"));
        assert!(html.contains("<h1><strong>Bold</strong> <em>Title</em></h1>"));
    }

    #[test]
    fn footnotes_block_lists_registered_footnotes() {
        // A registered footnote renders both its inline `<sup>` reference and,
        // at the document level, a `#footnotes` definition block — in both the
        // embedded and standalone paths.
        let embedded = convert("text.footnote:[a note] more.footnote:[another]");
        assert!(embedded.contains(
            "<div id=\"footnotes\">\n<hr>\n\
             <div class=\"footnote\" id=\"_footnotedef_1\">\n\
             <a href=\"#_footnoteref_1\">1</a>. a note\n</div>\n\
             <div class=\"footnote\" id=\"_footnotedef_2\">\n\
             <a href=\"#_footnoteref_2\">2</a>. another\n</div>\n</div>"
        ));

        // Standalone output carries the same block, between the content and the
        // footer.
        let standalone = convert_with(
            "text.footnote:[a note]",
            &crate::Options::new().standalone(true),
        );
        assert!(standalone.contains("</div>\n<div id=\"footnotes\">\n<hr>\n"));

        // A document with no footnotes emits no `#footnotes` block.
        assert!(!convert("plain text").contains("id=\"footnotes\""));
    }

    #[test]
    fn asciidoc_cell_renders_its_own_footnotes_block() {
        // An AsciiDoc (`a`) cell is a nested document with its own footnote
        // registry: Asciidoctor renders the cell's footnotes as a `#footnotes`
        // block inside the cell's `<div class="content">`, isolated from the
        // enclosing document (asciidoc-html5#231).
        let cell_only =
            convert("|===\na|AsciiDoc footnote:[A lightweight markup language.]\n|===\n");

        // The cell's footnote definition renders inside the cell content — the
        // block closes with the cell wrapper (`</div></div></td>`), not at the
        // document level ...
        assert!(cell_only.contains(
            "<div id=\"footnotes\">\n<hr>\n\
             <div class=\"footnote\" id=\"_footnotedef_1\">\n\
             <a href=\"#_footnoteref_1\">1</a>. A lightweight markup language.\n\
             </div>\n</div></div></td>"
        ));

        // ... and, the sole footnote being the cell's, the document adds no
        // footnotes block of its own: exactly one `#footnotes` block exists.
        assert_eq!(cell_only.matches("id=\"footnotes\"").count(), 1);

        // A document footnote *and* a cell footnote keep separate registries:
        // each block lists only its own definition, while the document-wide
        // `footnote-number` counter still numbers them uniquely (document = 1,
        // cell = 2).
        let both =
            convert("Doc footnote:[Doc note.]\n\n|===\na|Cell footnote:[Cell note.]\n|===\n");
        assert_eq!(both.matches("id=\"footnotes\"").count(), 2);

        // The cell-local block carries only the cell's definition, inside the
        // cell.
        assert!(both.contains(
            "<div id=\"footnotes\">\n<hr>\n\
             <div class=\"footnote\" id=\"_footnotedef_2\">\n\
             <a href=\"#_footnoteref_2\">2</a>. Cell note.\n\
             </div>\n</div></div></td>"
        ));

        // The document-level block, a sibling after the content, carries only
        // the document's own definition.
        assert!(both.contains(
            "</div>\n<div id=\"footnotes\">\n<hr>\n\
             <div class=\"footnote\" id=\"_footnotedef_1\">\n\
             <a href=\"#_footnoteref_1\">1</a>. Doc note.\n\
             </div>\n</div>"
        ));
    }

    #[test]
    fn paragraph_carries_parser_inline_html() {
        // The parser renders inline markup; the block renderer only wraps it.
        let html = convert("A _quiet_ *storm*.");
        assert!(html.contains(
            "<div class=\"paragraph\">\n<p>A <em>quiet</em> <strong>storm</strong>.</p>\n</div>"
        ));
    }

    #[test]
    fn nested_sections_map_to_sect_levels() {
        let html = convert("= Doc\n\n== One\n\nx\n\n=== Two\n\ny");
        let body = content(&html);
        assert!(body.contains(
            "<div class=\"sect1\">\n<h2 id=\"_one\">One</h2>\n<div class=\"sectionbody\">"
        ));
        assert!(body.contains("<div class=\"sect2\">\n<h3 id=\"_two\">Two</h3>"));
    }

    #[test]
    fn leading_anchors_len_matches_leading_anchors_rx() {
        use super::leading_anchors_len;

        // No leading anchor: bare text, or a title opening with some other
        // element, consumes nothing.
        assert_eq!(leading_anchors_len("Foo"), 0);
        assert_eq!(leading_anchors_len("<em>Foo</em>"), 0);

        // A single bare anchor is consumed up to and including its `</a>`; the
        // trailing title text is left behind.
        assert_eq!(leading_anchors_len(r#"<a id="fu"></a>Foo"#), 15);

        // Anchors are consumed greedily: a run of them all counts.
        assert_eq!(
            leading_anchors_len(r#"<a id="fu"></a><a id="bar"></a>Foo"#),
            31
        );

        // The three non-match branches mirror the regex `<a id="[^"]+"></a>`:
        // an unterminated id (no closing quote), an empty id (`[^"]+` needs one
        // char), and an anchor not closed by `></a>` (e.g. a real link that
        // carries an `id`) each stop the scan with nothing consumed.
        assert_eq!(leading_anchors_len(r#"<a id="fu"#), 0);
        assert_eq!(leading_anchors_len(r#"<a id=""></a>Foo"#), 0);
        assert_eq!(leading_anchors_len(r##"<a id="fu" href="#x">Foo</a>"##), 0);
    }

    #[test]
    fn preamble_is_wrapped() {
        let html = convert("= Doc\n\nIntro.\n\n== Section\n\nBody.");
        let body = content(&html);
        assert!(body.starts_with("<div id=\"preamble\">\n<div class=\"sectionbody\">"));
    }

    // The TOC block Asciidoctor's `html5` backend emits, shared by every
    // placement — a `<div id="toc" class="toc">` with a `<div id="toctitle">`
    // and the nested section list.
    const SAMPLE_TOC: &str = "\
<div id=\"toc\" class=\"toc\">
<div id=\"toctitle\">Table of Contents</div>
<ul class=\"sectlevel1\">
<li><a href=\"#_section_one\">Section One</a></li>
<li><a href=\"#_section_two\">Section Two</a></li>
</ul>
</div>";

    #[test]
    fn auto_toc_renders_in_the_header() {
        // A plain `:toc:` (auto placement) puts the TOC inside `<div
        // id="header">`, after the `<h1>`, and leaves the `<body>` class alone.
        let html = convert("= Doc\n:toc:\n\nIntro.\n\n== Section One\n\nx\n\n== Section Two\n\ny");
        assert!(html.contains("<body class=\"article\">"));
        assert!(html.contains(&format!(
            "<div id=\"header\">\n<h1>Doc</h1>\n{SAMPLE_TOC}\n</div>"
        )));
    }

    #[test]
    fn preamble_toc_renders_below_the_preamble() {
        // `:toc: preamble` places the TOC after the preamble's `sectionbody`,
        // still inside `<div id="preamble">`, and not in the header.
        let html = convert(
            "= Doc\n:toc: preamble\n\nIntro.\n\n== Section One\n\nx\n\n== Section Two\n\ny",
        );

        // The header shows only the title — no TOC.
        assert!(html.contains("<div id=\"header\">\n<h1>Doc</h1>\n</div>"));

        // The TOC sits between the preamble's `sectionbody` close and the
        // preamble's own close.
        assert!(html.contains(&format!(
            "<p>Intro.</p>\n</div>\n</div>\n{SAMPLE_TOC}\n</div>\n<div class=\"sect1\">"
        )));
    }

    #[test]
    fn side_column_toc_adds_body_classes() {
        // `left`/`right` place the TOC in the header like `auto`, but also add
        // `toc2 toc-<side>` to the `<body>` class (the side-column styling).
        let left = convert("= Doc\n:toc: left\n\nIntro.\n\n== Section One\n\nx");
        assert!(left.contains("<body class=\"article toc2 toc-left\">"));
        assert!(left.contains("<div id=\"toc\" class=\"toc2\">"));

        let right = convert("= Doc\n:toc: right\n\nIntro.\n\n== Section One\n\nx");
        assert!(right.contains("<body class=\"article toc2 toc-right\">"));
    }

    #[test]
    fn embedded_auto_toc_leads_the_body() {
        // In embedded output an `auto` TOC leads the body, ahead of the
        // content.
        let html = crate::convert_with(
            "= Doc\n:toc:\n\nIntro.\n\n== Section One\n\nx\n\n== Section Two\n\ny",
            &Options::new(),
        );
        assert!(html.starts_with(SAMPLE_TOC));
    }

    #[test]
    fn macro_placement_renders_at_the_toc_block() {
        // `macro` placement renders the TOC where the `toc::[]` block appears —
        // never in the header — with the `convert_toc` shape (the title block
        // carries `class="title"`). The `<body>` class is untouched.
        let html = convert(
            "= Doc\n:toc: macro\n\nIntro.\n\ntoc::[]\n\n== Section One\n\nx\n\n== Section Two\n\ny",
        );
        assert!(html.contains("<body class=\"article\">"));
        assert!(html.contains("<div id=\"header\">\n<h1>Doc</h1>\n</div>"));
        assert!(html.contains(
            "<div id=\"toc\" class=\"toc\">\n\
             <div id=\"toctitle\" class=\"title\">Table of Contents</div>\n\
             <ul class=\"sectlevel1\">\n\
             <li><a href=\"#_section_one\">Section One</a></li>\n\
             <li><a href=\"#_section_two\">Section Two</a></li>\n\
             </ul>\n</div>"
        ));
    }

    #[test]
    fn macro_placement_honors_per_macro_overrides() {
        // `id`/title/`levels`/`role` on the macro override the document
        // defaults; the `id` also renames the title block's id to `<id>title`.
        let html = convert(
            "= Doc\n:toc: macro\n\n[#mytoc.fancy]\n.My Contents\ntoc::[levels=1]\n\n== Section One\n\n=== Nested\n\nx",
        );
        assert!(html.contains(
            "<div id=\"mytoc\" class=\"fancy\">\n<div id=\"mytoctitle\" class=\"title\">My Contents</div>"
        ));
        // `levels=1` drops the nested subsection.
        assert!(!html.contains("Nested</a>"));
    }

    #[test]
    fn toc_macro_without_macro_placement_is_disabled() {
        // A `toc::[]` block whose document does not defer to it (here the
        // placement is `auto`) renders Asciidoctor's placeholder comment, while
        // the automatic TOC still appears in the header.
        let html = convert("= Doc\n:toc:\n\ntoc::[]\n\n== Section One\n\nx");
        assert!(html.contains("<!-- toc disabled -->"));
        assert!(html.contains("<div id=\"header\">\n<h1>Doc</h1>\n<div id=\"toc\" class=\"toc\">"));
    }

    #[test]
    fn toc_needs_sections() {
        // With no sections the outline is empty, so Asciidoctor (and this
        // crate) emit no TOC even when `:toc:` is set.
        let html = convert("= Doc\n:toc:\n\nJust a paragraph, no sections.");
        assert!(!html.contains("<div id=\"toc\""));
    }

    #[test]
    fn toclevels_limits_the_toc_depth() {
        // `:toclevels: 1` drops the nested subsection from the TOC while the
        // top-level entries remain.
        let html = convert("= Doc\n:toc:\n:toclevels: 1\n\n== Section One\n\n=== Nested\n\nx");
        assert!(html.contains("<li><a href=\"#_section_one\">Section One</a></li>"));
        assert!(!html.contains("Nested</a>"));
    }

    #[test]
    fn toc_title_is_configurable() {
        let html = convert("= Doc\n:toc:\n:toc-title: On this page\n\n== Section One\n\nx");
        assert!(html.contains("<div id=\"toctitle\">On this page</div>"));
    }

    #[test]
    fn asciidoc_cell_auto_toc_leads_the_cell_body() {
        // A nested AsciiDoc (`a`) cell resolves its TOC from its own `:toc:`,
        // independent of the parent. An `auto` placement leads the cell body
        // (before its sections) with the plain `toc` class, like embedded
        // output, matching Asciidoctor 2.0.26's nested-document conversion.
        let html = crate::convert_with(
            "|===\na|\n:toc:\n\n== Cell Section\n\nbody\n|===\n",
            &Options::new(),
        );
        assert!(html.contains(
            "<div class=\"content\"><div id=\"toc\" class=\"toc\">\n\
             <div id=\"toctitle\">Table of Contents</div>\n\
             <ul class=\"sectlevel1\">\n\
             <li><a href=\"#_cell_section\">Cell Section</a></li>\n\
             </ul>\n</div>"
        ));
    }

    #[test]
    fn asciidoc_cell_macro_toc_renders_at_the_toc_block() {
        // A cell's `:toc: macro` defers to a `toc::[]` block inside the cell,
        // which renders with the `convert_toc` shape (title block carries
        // `class="title"`) and honors the block's own id.
        let html = crate::convert_with(
            "|===\na|\n:toc: macro\n\n[#cell-toc]\ntoc::[]\n\n== Cell Section\n\nbody\n|===\n",
            &Options::new(),
        );
        assert!(html.contains(
            "<div id=\"cell-toc\" class=\"toc\">\n\
             <div id=\"cell-toctitle\" class=\"title\">Table of Contents</div>\n\
             <ul class=\"sectlevel1\">\n\
             <li><a href=\"#_cell_section\">Cell Section</a></li>\n\
             </ul>\n</div>"
        ));
    }

    #[test]
    fn asciidoc_cell_auto_toc_needs_sections() {
        // A cell whose `:toc:` outline would be empty (no sections) emits no
        // TOC, like a top-level document (see `toc_needs_sections`).
        let html = crate::convert_with("|===\na|\n:toc:\n\njust text\n|===\n", &Options::new());
        assert!(!html.contains("<div id=\"toc\""));
    }

    #[test]
    fn asciidoc_cell_toc_numbers_sections() {
        // With `:sectnums:`, the cell's TOC entries carry their section
        // numbers, resolved from the cell's own nested document,
        // matching Asciidoctor 2.0.26.
        let html = crate::convert_with(
            "|===\na|\n:toc:\n:sectnums:\n\n== Alpha\n\n== Bravo\n\nx\n|===\n",
            &Options::new(),
        );
        assert!(html.contains("<li><a href=\"#_alpha\">1. Alpha</a></li>"));
        assert!(html.contains("<li><a href=\"#_bravo\">2. Bravo</a></li>"));
    }

    #[test]
    fn asciidoc_cell_toc_honors_sectnumlevels_cap() {
        // A cell-set `:sectnumlevels:` caps which section levels carry a
        // number, in both the cell's own headings and its TOC — honored since
        // asciidoc-parser#1102 (a nested AsciiDoc cell previously always saw
        // the built-in default instead of a cell-body override).
        let html = crate::convert_with(
            "|===\na|\n:toc:\n:sectnums:\n:sectnumlevels: 1\n\n== Alpha\n\n=== Beta\n\nx\n|===\n",
            &Options::new(),
        );
        assert!(html.contains("<li><a href=\"#_alpha\">1. Alpha</a>"));
        assert!(html.contains("<li><a href=\"#_beta\">Beta</a></li>"));
        assert!(html.contains("<h2 id=\"_alpha\">1. Alpha</h2>"));
        assert!(html.contains("<h3 id=\"_beta\">Beta</h3>"));
    }

    #[test]
    fn asciidoc_cell_macro_toc_honors_levels_override() {
        // A `levels=` attribute on the cell's `toc::[]` macro caps the depth
        // for that TOC only: `levels=1` drops the nested level-2 entry.
        let html = crate::convert_with(
            "|===\na|\n:toc: macro\n\ntoc::[levels=1]\n\n== Alpha\n\n=== Beta\n\nx\n|===\n",
            &Options::new(),
        );
        assert!(html.contains("<li><a href=\"#_alpha\">Alpha</a></li>"));
        assert!(!html.contains("Beta</a>"));
    }

    #[test]
    fn asciidoc_cell_macro_toc_without_sections_is_disabled() {
        // A cell's `toc::[]` macro with no sections to list emits Asciidoctor's
        // placeholder comment, like the top-level document
        // (`toc_macro_without_macro_placement_is_disabled`).
        let html = crate::convert_with(
            "|===\na|\n:toc: macro\n\ntoc::[]\n\njust text\n|===\n",
            &Options::new(),
        );
        assert!(html.contains("<!-- toc disabled -->"));
        assert!(!html.contains("<div id=\"toc\""));
    }

    #[test]
    fn verbatim_content_stays_escaped() {
        let html = convert("[listing]\n<html> & co");
        assert!(html.contains(
            "<div class=\"listingblock\">\n<div class=\"content\">\n<pre>&lt;html&gt; &amp; co</pre>"
        ));
    }

    #[test]
    fn thematic_break_renders_hr() {
        let html = convert("before\n\n'''\n\nafter");
        assert!(content(&html).contains("<hr>"));
    }

    // Note: there is no longer a `unsupported_block_leaves_a_marker` test —
    // every block construct the parser produces now renders (block images
    // landed here; video/audio and STEM landed alongside), so no standard
    // input reaches [`Renderer::unsupported`], which remains only as a
    // defensive fallback for future parser additions.

    #[test]
    fn image_block_renders_imageblock() {
        // The basic block image: `src`, positional `alt`/`width`/`height`, and
        // the `imageblock` wrapper, matching Asciidoctor's `convert_image`.
        let html = convert("image::screenshot.png[block image,800,450]");
        assert!(content(&html).contains(
            "<div class=\"imageblock\">\n\
             <div class=\"content\">\n\
             <img src=\"screenshot.png\" alt=\"block image\" width=\"800\" height=\"450\">\n\
             </div>\n\
             </div>"
        ));
    }

    #[test]
    fn image_block_default_alt_from_target() {
        // With no explicit alt, Asciidoctor derives it from the target basename
        // with `_`/`-` turned into spaces.
        let html = convert("image::my_cool-pic.png[]");
        assert!(html.contains("<img src=\"my_cool-pic.png\" alt=\"my cool pic\">"));
    }

    #[test]
    fn image_block_alt_gets_specialchars_and_replacements() {
        // An explicit alt runs both the special-character and replacement
        // substitutions (Asciidoctor's `AbstractBlock#alt`), so an apostrophe
        // becomes `&#8217;` and `<` becomes `&lt;`, then the `"` is
        // attribute-encoded for the `alt="…"` slot.
        let html = convert(r#"image::t.png[A tiger's "roar" is < a bear's "growl"]"#);
        assert!(
            html.contains(
                r#"alt="A tiger&#8217;s &quot;roar&quot; is &lt; a bear&#8217;s &quot;growl&quot;""#
            ),
            "{html}"
        );
    }

    #[test]
    fn image_block_style_stands_in_as_alt() {
        // Asciidoctor's `attributes['alt'] ||= style`: the block attribute
        // line's style (its first positional) becomes the alt when the
        // macro carries none — and as an explicit alt it, too, gets the
        // replacement subs.
        let html = convert("[Tiger]\nimage::images/tiger.png[]\n");
        assert!(
            html.contains("<img src=\"images/tiger.png\" alt=\"Tiger\">"),
            "{html}"
        );
    }

    #[test]
    fn image_block_title_is_a_captioned_figure_after_content() {
        // A titled image gains a `Figure N.` caption in a title div placed
        // after the content div.
        let html = convert(".A caption\nimage::b.png[Alt Text]");
        assert!(content(&html).contains(
            "<img src=\"b.png\" alt=\"Alt Text\">\n\
             </div>\n\
             <div class=\"title\">Figure 1. A caption</div>"
        ));
    }

    #[test]
    fn image_block_honors_id_float_align_and_roles() {
        let html = convert("[#myid.role1.role2]\nimage::c.png[align=center,float=left]");
        assert!(
            html.contains("<div id=\"myid\" class=\"imageblock left text-center role1 role2\">")
        );
    }

    #[test]
    fn image_block_link_wraps_the_image() {
        let html = convert("image::e.png[link=https://example.com]");
        assert!(html.contains(
            "<a class=\"image\" href=\"https://example.com\">\
             <img src=\"e.png\" alt=\"e\"></a>"
        ));
    }

    #[test]
    fn image_block_svg_interactive_renders_object() {
        // Below `Secure`, an SVG block image with `opts=interactive` renders as
        // an `<object>` (its alt text nested as the fallback), matching
        // Asciidoctor's `convert_image`.
        let html = convert_with(
            "image::diagram.svg[Diagram,300,opts=interactive]",
            &Options::new().safe_mode(SafeMode::Unsafe),
        );
        assert!(content(&html).contains(
            "<object type=\"image/svg+xml\" data=\"diagram.svg\" width=\"300\">\
             <span class=\"alt\">Diagram</span></object>"
        ));
    }

    #[test]
    fn image_block_svg_interactive_uses_fallback_image() {
        // A `fallback` image is nested inside the `<object>` instead of the alt
        // text, resolved under `imagesdir` like any other relative target.
        let html = convert_with(
            ":imagesdir: img\n\nimage::diagram.svg[Diagram,opts=interactive,fallback=fallback.png]",
            &Options::new().safe_mode(SafeMode::Unsafe),
        );
        assert!(html.contains(
            "<object type=\"image/svg+xml\" data=\"img/diagram.svg\">\
             <img src=\"img/fallback.png\" alt=\"Diagram\"></object>"
        ));
    }

    #[test]
    fn image_block_svg_interactive_is_plain_img_at_secure() {
        // The interactive referencing is security-sensitive: at `Secure` (the
        // default safe mode) the same SVG renders as a plain `<img>`, matching
        // Asciidoctor.
        let html = convert("image::diagram.svg[Diagram,opts=interactive]");
        assert!(content(&html).contains("<img src=\"diagram.svg\" alt=\"Diagram\">"));
        assert!(!html.contains("<object"));
    }

    #[test]
    fn image_block_svg_detection_matches_asciidoctor_substring_quirks() {
        // The SVG target test is a case-sensitive substring match ported from
        // Asciidoctor's `target.include? '.svg'`, quirks and all. These are
        // verified against Asciidoctor 2.0.26; they are intentional parity, not
        // bugs to "fix" (fixing them would diverge from the oracle).
        let opts = Options::new().safe_mode(SafeMode::Unsafe);

        // A non-SVG target that merely *contains* `.svg` is still treated as an
        // SVG `<object>` (Asciidoctor does the same).
        let double_ext = convert_with("image::chart.svg.png[C,opts=interactive]", &opts);
        assert!(double_ext.contains("<object type=\"image/svg+xml\" data=\"chart.svg.png\">"));

        // An uppercase `.SVG` extension is *not* matched, so it renders a plain
        // `<img>` (the check is case-sensitive, matching Asciidoctor).
        let upper = convert_with("image::diagram.SVG[D,opts=interactive]", &opts);
        assert!(content(&upper).contains("<img src=\"diagram.SVG\" alt=\"D\">"));
        assert!(!upper.contains("<object"));
    }

    #[test]
    fn image_block_svg_inline_without_a_base_dir_falls_back_to_alt() {
        // The `inline` (embedded `<svg>`) referencing reads the SVG file's
        // contents; the plain string entry point has no base directory to
        // anchor that read (`convert_with` sets no `input_file`), so —
        // like Asciidoctor when it cannot read the file — an
        // `opts=inline` block image below `Secure` falls back to a
        // `<span class="alt">` rather than an `<img>`. (Reading a real
        // on-disk SVG is exercised via `convert_file_with` in the
        // SVG Images page coverage.)
        let html = convert_with(
            "image::diagram.svg[Diagram,opts=inline]",
            &Options::new().safe_mode(SafeMode::Unsafe),
        );
        assert!(content(&html).contains("<span class=\"alt\">Diagram</span>"));
        assert!(!html.contains("<object"));
        assert!(!html.contains("<svg"));
        assert!(!html.contains("<img"));
    }

    #[test]
    fn image_svg_interactive_in_asciidoc_table_cell() {
        // An interactive SVG inside an AsciiDoc (`a|`) table cell renders as an
        // `<object>`: the cell's document-less sub-renderer inherits the
        // enclosing document's below-`Secure` safe mode through
        // `CellRenderConfig`.
        let html = convert_with(
            "|===\na|image::diagram.svg[Diagram,opts=interactive]\n|===",
            &Options::new().safe_mode(SafeMode::Unsafe),
        );
        assert!(html.contains(
            "<object type=\"image/svg+xml\" data=\"diagram.svg\">\
             <span class=\"alt\">Diagram</span></object>"
        ));
    }

    /// Writes a `sample.svg` (XML preamble + a `<svg>` tag carrying
    /// width/height/style/viewBox, and a trailing newline like a real file) and
    /// a `main.adoc` holding `body` into a fresh temp directory, converts the
    /// file embedded under `safe`, and returns the HTML. `tag` names the temp
    /// directory so concurrent tests do not collide.
    fn with_svg(tag: &str, safe: SafeMode, body: &str) -> String {
        let dir =
            std::env::temp_dir().join(format!("adoc-render-svg-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        std::fs::write(
            dir.join("sample.svg"),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <svg xmlns=\"http://www.w3.org/2000/svg\" width=\"500\" height=\"500\" \
             style=\"fill:red\" viewBox=\"0 0 500 500\">\
             <circle cx=\"250\" cy=\"250\" r=\"200\"/></svg>\n",
        )
        .expect("write sample.svg");

        let main = dir.join("main.adoc");
        std::fs::write(&main, format!("= Doc\n\n{body}\n")).expect("write main.adoc");

        let html =
            crate::convert_file_with(&main, &Options::new().safe_mode(safe).standalone(false))
                .expect("convert the file");

        let _ = std::fs::remove_dir_all(&dir);
        html
    }

    #[test]
    fn image_block_svg_inline_embeds_the_file_contents() {
        // Below `Secure`, an `opts=inline` block image embeds the SVG file's
        // contents as an `<svg>`: the XML preamble is stripped, and the macro's
        // width (300) replaces the tag's own width/height/style while the
        // required `viewBox` is preserved — byte-for-byte matching Asciidoctor.
        let html = with_svg(
            "inline-embed",
            SafeMode::Unsafe,
            "image::sample.svg[Diagram,300,opts=inline]",
        );
        assert!(
            html.contains(
                "<div class=\"imageblock\">\n<div class=\"content\">\n\
                 <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 500 500\" width=\"300\">\
                 <circle cx=\"250\" cy=\"250\" r=\"200\"/></svg>\n\
                 </div>\n</div>"
            ),
            "{html}"
        );
    }

    #[test]
    fn image_block_svg_inline_in_asciidoc_table_cell() {
        // An `opts=inline` block image inside an AsciiDoc (`a|`) cell embeds
        // the SVG too: the cell's document-less sub-renderer inherits
        // the base directory and safe mode through `CellRenderConfig`.
        let html = with_svg(
            "inline-cell",
            SafeMode::Unsafe,
            "|===\na|image::sample.svg[Diagram,300,opts=inline]\n|===",
        );
        assert!(
            html.contains(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 500 500\" width=\"300\">\
                 <circle cx=\"250\" cy=\"250\" r=\"200\"/></svg>"
            ),
            "{html}"
        );
    }

    #[test]
    fn image_block_svg_inline_is_plain_img_at_secure() {
        // The inline embedding is security-sensitive: at `Secure` the same
        // `opts=inline` block image renders a plain `<img>` (its width
        // preserved as an attribute), never reading the file — matching
        // Asciidoctor.
        let html = with_svg(
            "inline-secure",
            SafeMode::Secure,
            "image::sample.svg[Diagram,300,opts=inline]",
        );
        assert!(
            html.contains("<img src=\"sample.svg\" alt=\"Diagram\" width=\"300\">"),
            "{html}"
        );
        assert!(!html.contains("<svg"), "{html}");
    }

    #[test]
    fn image_block_svg_inline_missing_file_falls_back_to_alt() {
        // When the `opts=inline` target cannot be read (here it does not
        // exist), the block image falls back to a `<span class="alt">`,
        // as Asciidoctor does — not a broken `<img>` or an empty
        // `<svg>`.
        let html = with_svg(
            "inline-missing",
            SafeMode::Unsafe,
            "image::absent.svg[Gone,opts=inline]",
        );
        assert!(html.contains("<span class=\"alt\">Gone</span>"), "{html}");
        assert!(!html.contains("<svg"), "{html}");
        assert!(!html.contains("<img"), "{html}");
    }

    #[test]
    fn image_block_prefixes_imagesdir() {
        let html = convert(":imagesdir: assets/img\n\nimage::a.png[]");
        assert!(html.contains("<img src=\"assets/img/a.png\" alt=\"a\">"));
    }

    #[test]
    fn image_block_uri_target_passes_through() {
        let html = convert("image::http://example.com/a b.png[Remote]");
        assert!(html.contains("<img src=\"http://example.com/a%20b.png\" alt=\"Remote\">"));
    }

    #[test]
    fn image_block_rooted_target_is_not_prefixed() {
        // A web-root target (leading `/`) is never joined with `imagesdir`, and
        // its `default_alt` is the basename with the extension dropped.
        let html = convert(":imagesdir: assets\n\nimage::/rooted.png[]");
        assert!(html.contains("<img src=\"/rooted.png\" alt=\"rooted\">"));
    }

    #[test]
    fn image_block_default_alt_for_extensionless_target() {
        // A target with no extension keeps its final path segment verbatim as
        // the derived `alt`.
        let html = convert("image::gallery/photo[]");
        assert!(html.contains("<img src=\"gallery/photo\" alt=\"photo\">"));
    }

    // The `data-uri` document attribute embeds a referenced image as a base64
    // `data:` URI instead of linking it, below the `Secure` safe mode. These
    // exercise the renderer's `image_uri`/`generate_data_uri` against real
    // files, and were checked byte-for-byte against Asciidoctor 2.0.26.
    mod data_uri {
        use std::{
            fs,
            path::PathBuf,
            sync::atomic::{AtomicU64, Ordering},
        };

        use crate::{convert_with, Options, SafeMode};

        /// A one-pixel transparent GIF — the smallest real image to embed. Its
        /// strict-base64 encoding is [`GIF_B64`].
        const GIF: &[u8] = &[
            0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00,
            0x00, 0x00, 0xff, 0xff, 0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c,
            0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00,
            0x3b,
        ];
        const GIF_B64: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==";

        /// Creates a fresh, canonicalized temp directory (unique per call) and
        /// writes each `(relative path, bytes)` into it, returning the
        /// directory.
        fn scratch(files: &[(&str, &[u8])]) -> PathBuf {
            static COUNTER: AtomicU64 = AtomicU64::new(0);

            let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("ahtml5-datauri-{}-{unique}", std::process::id()));
            fs::create_dir_all(&dir).expect("create scratch dir");
            for (name, bytes) in files {
                let path = dir.join(name);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).expect("create parent dir");
                }
                fs::write(path, bytes).expect("write scratch file");
            }
            dir.canonicalize().expect("canonicalize scratch dir")
        }

        /// Converts `source` with `data-uri` set, anchored at a base directory
        /// holding `files`, under `safe` (below `Secure` to enable embedding).
        fn convert_data_uri(source: &str, safe: SafeMode, files: &[(&str, &[u8])]) -> String {
            let dir = scratch(files);
            let html = convert_with(
                source,
                &Options::new()
                    .safe_mode(safe)
                    .base_dir(dir.clone())
                    .set_attribute("data-uri"),
            );
            let _ = fs::remove_dir_all(&dir);
            html
        }

        // A local image is read from disk and embedded as a base64 `data:` URI,
        // its MIME type taken from the extension.
        #[test]
        fn embeds_a_local_image_below_secure() {
            let html = convert_data_uri(
                "image::dot.gif[A dot,1,1]",
                SafeMode::Unsafe,
                &[("dot.gif", GIF)],
            );
            assert!(
                html.contains(&format!(
                    "<img src=\"data:image/gif;base64,{GIF_B64}\" alt=\"A dot\" width=\"1\" height=\"1\">"
                )),
                "{html}"
            );
        }

        // `Secure` (and above) disables `data-uri`: the image is linked, not
        // embedded, even with the attribute set.
        #[test]
        fn is_disabled_at_secure() {
            let html = convert_data_uri(
                "image::dot.gif[A dot]",
                SafeMode::Secure,
                &[("dot.gif", GIF)],
            );
            assert!(
                html.contains("<img src=\"dot.gif\" alt=\"A dot\">"),
                "{html}"
            );
            assert!(!html.contains("data:image/gif"), "{html}");
        }

        // Without the `data-uri` attribute, the image is linked as usual.
        #[test]
        fn is_disabled_without_the_attribute() {
            let dir = scratch(&[("dot.gif", GIF)]);
            let html = convert_with(
                "image::dot.gif[A dot]",
                &Options::new()
                    .safe_mode(SafeMode::Unsafe)
                    .base_dir(dir.clone()),
            );
            let _ = fs::remove_dir_all(&dir);
            assert!(
                html.contains("<img src=\"dot.gif\" alt=\"A dot\">"),
                "{html}"
            );
        }

        // The MIME type follows the target's extension: `.svg` is the special
        // `image/svg+xml`; any other extension is `image/<ext>` verbatim.
        #[test]
        fn mimetype_follows_the_extension() {
            let svg = convert_data_uri("image::pic.svg[X]", SafeMode::Unsafe, &[("pic.svg", GIF)]);
            assert!(
                svg.contains(&format!("data:image/svg+xml;base64,{GIF_B64}")),
                "{svg}"
            );

            let png = convert_data_uri("image::pic.png[X]", SafeMode::Unsafe, &[("pic.png", GIF)]);
            assert!(
                png.contains(&format!("data:image/png;base64,{GIF_B64}")),
                "{png}"
            );
        }

        // A target with no usable extension gets the generic
        // `application/octet-stream` MIME type — both when the target simply
        // has no dot, and when its only dot lies in a *directory*
        // component (so the file name itself has no extension),
        // matching Asciidoctor's `Helpers.extname` (a dot with a `/`
        // after it is not an extension).
        #[test]
        fn an_extensionless_target_is_application_octet_stream() {
            // No dot anywhere in the target.
            let bare = convert_data_uri("image::photo[X]", SafeMode::Unsafe, &[("photo", GIF)]);
            assert!(
                bare.contains(&format!("data:application/octet-stream;base64,{GIF_B64}")),
                "{bare}"
            );

            // The only dot is in a directory component, so the file name has no
            // extension (exercises `asset_extname`'s dot-in-directory branch).
            let dotdir = convert_data_uri(
                "image::my.dir/pic[X]",
                SafeMode::Unsafe,
                &[("my.dir/pic", GIF)],
            );
            assert!(
                dotdir.contains(&format!("data:application/octet-stream;base64,{GIF_B64}")),
                "{dotdir}"
            );
        }

        // A `format` attribute does *not* steer the `data-uri` MIME type:
        // Asciidoctor's `generate_data_uri` derives it from the target's
        // extension alone, so an extensionless target with `format=png` still
        // embeds as `application/octet-stream`, not `image/png`. Verified
        // against Asciidoctor 2.0.26 — matching the oracle outranks the more
        // "intuitive" `image/png` a naive reading would expect. (`format` is
        // still honored for SVG detection, exercised elsewhere.)
        #[test]
        fn format_attribute_does_not_steer_the_data_uri_mimetype() {
            let html = convert_data_uri(
                "image::photo[X,format=png]",
                SafeMode::Unsafe,
                &[("photo", GIF)],
            );
            assert!(
                html.contains(&format!("data:application/octet-stream;base64,{GIF_B64}")),
                "{html}"
            );
            assert!(!html.contains("image/png"), "{html}");
        }

        // An unreadable (here, missing) image embeds as an *empty* data URI,
        // carrying only its derived MIME type — Asciidoctor's fallback for an
        // image it cannot embed.
        #[test]
        fn a_missing_image_embeds_as_an_empty_data_uri() {
            let html = convert_data_uri("image::nope.png[X]", SafeMode::Unsafe, &[]);
            assert!(
                html.contains("<img src=\"data:image/png;base64,\" alt=\"X\">"),
                "{html}"
            );
        }

        // A URI target is never embedded (a network read this crate does not
        // perform): it passes through unchanged, exactly as when `data-uri` is
        // off.
        #[test]
        fn a_uri_target_passes_through() {
            let html =
                convert_data_uri("image::https://example.com/x.png[X]", SafeMode::Unsafe, &[]);
            assert!(
                html.contains("<img src=\"https://example.com/x.png\" alt=\"X\">"),
                "{html}"
            );
        }

        // The image target resolves against `imagesdir` before it is read, so
        // an image in a subdirectory is found and embedded.
        #[test]
        fn resolves_the_target_against_imagesdir() {
            let html = convert_data_uri(
                ":imagesdir: assets\n\nimage::a.png[X]",
                SafeMode::Unsafe,
                &[("assets/a.png", GIF)],
            );
            assert!(
                html.contains(&format!("data:image/png;base64,{GIF_B64}")),
                "{html}"
            );
        }

        // Under a jailed safe mode (`safe`/`server`), a target that climbs out
        // of the base directory cannot be read, so it embeds as an
        // empty data URI — the read is confined to the jail. (`Unsafe`
        // would follow it.)
        #[test]
        fn a_jailed_read_refuses_to_escape_the_base_directory() {
            // The image sits one level *above* the base directory. `resolve` is
            // relative to `base_dir`, so put the base a level down and
            // reference `../secret.png`.
            let root = scratch(&[("secret.png", GIF), ("base/doc.txt", b"x")]);
            let base = root.join("base");

            let html = convert_with(
                "image::../secret.png[X]",
                &Options::new()
                    .safe_mode(SafeMode::Safe)
                    .base_dir(base)
                    .set_attribute("data-uri"),
            );
            let _ = fs::remove_dir_all(&root);

            assert!(
                html.contains("<img src=\"data:image/png;base64,\" alt=\"X\">"),
                "{html}"
            );
            assert!(!html.contains(GIF_B64), "{html}");
        }

        // Image-mode icons embed too: an admonition's icon and a callout list's
        // icon both flow through `image_uri` (Asciidoctor's `icon_uri`), so
        // `data-uri` embeds them from `iconsdir`.
        #[test]
        fn embeds_image_mode_icons() {
            let html = convert_data_uri(
                ":icons:\n\nNOTE: Heed me.\n\n----\ncode <1>\n----\n<1> A callout.",
                SafeMode::Unsafe,
                &[
                    ("images/icons/note.png", GIF),
                    ("images/icons/callouts/1.png", GIF),
                ],
            );
            // The admonition icon.
            assert!(
                html.contains(&format!(
                    "<img src=\"data:image/png;base64,{GIF_B64}\" alt=\"Note\">"
                )),
                "{html}"
            );
            // The callout-list icon.
            assert!(
                html.contains(&format!(
                    "<img src=\"data:image/png;base64,{GIF_B64}\" alt=\"1\">"
                )),
                "{html}"
            );
        }

        // The images `asciidoc-parser` renders embed as well: inline images
        // (here in a paragraph, a section title, a table cell and a nested
        // document), `icon:` macros, and callout numbers inside a listing.
        #[test]
        fn embeds_images_in_inline_content() {
            let img = format!("<img src=\"data:image/png;base64,{GIF_B64}\"");
            let files: &[(&str, &[u8])] = &[
                ("p.png", GIF),
                ("images/icons/heart.png", GIF),
                ("images/icons/callouts/1.png", GIF),
            ];

            for source in [
                "Inline image:p.png[] here.",
                "== Title image:p.png[]",
                "|===\n|image:p.png[]\n|===",
                "|===\na|image:p.png[]\n|===",
                ":icons:\n\nAn icon:heart[].",
            ] {
                let html = convert_data_uri(source, SafeMode::Safe, files);
                assert_eq!(html.matches(&img).count(), 1, "{source}: {html}");
                assert_eq!(html.matches("<img").count(), 1, "{source}: {html}");
            }

            // One number in the listing and one in the callout list.
            let html = convert_data_uri(
                ":icons:\n\n----\ncode <1>\n----\n<1> A callout.",
                SafeMode::Safe,
                files,
            );
            assert_eq!(html.matches(&img).count(), 2, "{html}");
            assert!(html.contains(&format!("code {img} alt=\"1\">")), "{html}");
        }

        // The file is found through `imagesdir` as it stands at the image, and
        // through a name with spaces, which the web path writes as `%20`.
        #[test]
        fn finds_the_file_of_an_inline_image() {
            let html = convert_data_uri(
                "image:a b.png[]\n\nimage:c%20d.png[]\n\n:imagesdir: sub\n\nimage:e.png[]",
                SafeMode::Safe,
                &[("a b.png", GIF), ("c%20d.png", GIF), ("sub/e.png", GIF)],
            );
            assert_eq!(html.matches(GIF_B64).count(), 3, "{html}");
        }

        // An inline image embeds or not by the same rules as a block image: a
        // missing file is an empty data URI, and an image on another host, or
        // any image under `Secure`, is linked.
        #[test]
        fn treats_an_inline_image_that_it_cannot_embed_like_a_block_image() {
            let html = convert_data_uri("image:nope.png[X]", SafeMode::Safe, &[]);
            assert!(
                html.contains("<img src=\"data:image/png;base64,\" alt=\"X\">"),
                "{html}"
            );

            let html = convert_data_uri(
                "image:https://example.com/x.png[X]\n\n\
                 :imagesdir: https://cdn.example.com\n\nimage:p.png[X]",
                SafeMode::Safe,
                &[("p.png", GIF)],
            );
            assert!(html.contains("src=\"https://example.com/x.png\""), "{html}");
            assert!(
                html.contains("src=\"https://cdn.example.com/p.png\""),
                "{html}"
            );

            let html = convert_data_uri("image:p.png[X]", SafeMode::Secure, &[("p.png", GIF)]);
            assert!(html.contains("<img src=\"p.png\" alt=\"X\">"), "{html}");
        }

        // The safe mode's jail confines an inline image: a target that climbs
        // out of the base directory is not read, except under `Unsafe`.
        #[test]
        fn confines_inline_images_to_the_base_directory() {
            let dir = scratch(&[("secret.png", GIF), ("base/doc.adoc", b"")]);
            let convert = |safe| {
                convert_with(
                    "image:../secret.png[X]",
                    &Options::new()
                        .safe_mode(safe)
                        .base_dir(dir.join("base"))
                        .set_attribute("data-uri"),
                )
            };

            for safe in [SafeMode::Safe, SafeMode::Server] {
                let html = convert(safe);
                assert!(html.contains("src=\"data:image/png;base64,\""), "{html}");
            }
            assert!(convert(SafeMode::Unsafe).contains(GIF_B64));
            let _ = fs::remove_dir_all(&dir);
        }

        // The same for the inline form of an inline SVG, which the parser
        // renders. The option means nothing on an image that is not an SVG, and
        // an SVG without it is embedded as a `data:` URI, even next to one that
        // has it.
        #[test]
        fn does_not_disturb_an_inline_svg_in_inline_content() {
            let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>";
            let html = convert_data_uri(
                "image:c.svg[C,opts=inline] image:c[C,format=svg,opts=inline] \
                 image:c.svg[C] image:p.png[P,opts=inline]",
                SafeMode::Safe,
                &[("c.svg", svg), ("c", svg), ("p.png", GIF)],
            );

            assert_eq!(html.matches("<circle r=\"4\"/></svg>").count(), 2, "{html}");
            assert!(!html.contains("<span class=\"alt\">"), "{html}");
            assert_eq!(html.matches("data:image/svg+xml;base64,PHN2").count(), 1);
            assert!(html.contains(GIF_B64), "{html}");
        }

        // `data-uri` and `opts=inline` coexist: an inline SVG still embeds the
        // file's `<svg>` contents directly (Asciidoctor reads the file for
        // `opts=inline` regardless of `data-uri`). The read must use the plain
        // web path, not the `data:` URI `src` would otherwise carry — a
        // regression guard for that interaction.
        #[test]
        fn does_not_disturb_an_inline_svg() {
            let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>";
            let html = convert_data_uri(
                "image::c.svg[Circle,opts=inline]",
                SafeMode::Unsafe,
                &[("c.svg", svg)],
            );

            // The SVG is inlined (not embedded as a `data:` URI, not the alt
            // fallback).
            assert!(
                html.contains("<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>"),
                "{html}"
            );
            assert!(!html.contains("data:image/svg"), "{html}");
            assert!(!html.contains("<span class=\"alt\">"), "{html}");
        }
    }

    #[test]
    fn image_block_role_attribute_overrides_block_roles() {
        // A macro `role=` supplies the wrapper roles (splitting on whitespace),
        // overriding any `[.role]` on the block line — matching Asciidoctor's
        // last-write-wins merge of the `role` attribute.
        let html = convert("[.ignored]\nimage::r.png[role=\"r1 r2\"]");
        assert!(html.contains("<div class=\"imageblock r1 r2\">"));
    }

    #[test]
    fn image_block_link_to_blank_window_adds_target_and_noopener() {
        let html = convert("image::a.png[link=https://x.com,window=_blank]");
        assert!(html.contains(
            "<a class=\"image\" href=\"https://x.com\" target=\"_blank\" rel=\"noopener\">"
        ));
    }

    #[test]
    fn image_block_link_nofollow_option_adds_rel() {
        let html = convert("image::b.png[link=https://x.com,opts=nofollow]");
        assert!(html.contains("<a class=\"image\" href=\"https://x.com\" rel=\"nofollow\">"));
    }

    #[test]
    fn image_block_link_named_window_adds_only_target() {
        // A named window that is not `_blank` and carries no `noopener` option
        // sets `target` alone — no `rel`.
        let html = convert("image::x.png[link=https://x.com,window=help]");
        assert!(html.contains("<a class=\"image\" href=\"https://x.com\" target=\"help\">"));
    }

    #[test]
    fn image_block_link_named_window_with_noopener() {
        let html = convert("image::c.png[link=https://x.com,window=name,opts=noopener]");
        assert!(html.contains(
            "<a class=\"image\" href=\"https://x.com\" target=\"name\" rel=\"noopener\">"
        ));
    }

    #[test]
    fn image_block_link_blank_window_with_nofollow_folds_both_into_rel() {
        let html = convert("image::d.png[link=https://x.com,window=_blank,opts=nofollow]");
        assert!(html.contains(
            "<a class=\"image\" href=\"https://x.com\" target=\"_blank\" rel=\"nofollow noopener\">"
        ));
    }

    #[test]
    fn media_uri_matches_web_path() {
        use super::media_uri;

        // A bare relative target keeps no `./` prefix (unlike a stylesheet web
        // path); an `imagesdir` is joined ahead of it.
        assert_eq!(media_uri("movie.mp4", ""), "movie.mp4");
        assert_eq!(media_uri("movie.mp4", "media"), "media/movie.mp4");
        assert_eq!(media_uri("movie.mp4", "media/"), "media/movie.mp4");
        assert_eq!(media_uri("movie.mp4", "./media"), "./media/movie.mp4");

        // A web-absolute target ignores `imagesdir`; `.`/`..` segments
        // collapse, and a leading `..` at the web root is dropped — but
        // a leading `..` on a bare relative path is kept as a relative
        // step.
        assert_eq!(media_uri("/abs.mp4", "media"), "/abs.mp4");
        assert_eq!(media_uri("sub/../c.mp4", "media"), "media/c.mp4");
        assert_eq!(media_uri("/x/../../y.mp4", ""), "/y.mp4");
        assert_eq!(media_uri("../up.mp4", ""), "../up.mp4");

        // Backslashes are posixified unconditionally, matching this crate's
        // other web-path helpers (Asciidoctor only does so on Windows); a URI
        // target is preserved with its spaces percent-encoded and ignores
        // `imagesdir`.
        assert_eq!(media_uri("a\\b.mp4", "media"), "media/a/b.mp4");
        assert_eq!(
            media_uri("https://ex.com/a b.mp4", "media"),
            "https://ex.com/a%20b.mp4"
        );
    }

    #[test]
    fn video_self_hosted_renders_video_element() {
        // The `width` positional maps to the `width` attribute; `controls` is
        // present unless `nocontrols` is set. Matches Asciidoctor's
        // `convert_video`.
        let html = crate::convert("video::movie.mp4[width=640]");
        assert_eq!(
            html.trim_end(),
            "<div class=\"videoblock\">\n\
             <div class=\"content\">\n\
             <video src=\"movie.mp4\" width=\"640\" controls>\n\
             Your browser does not support the video tag.\n\
             </video>\n\
             </div>\n\
             </div>"
        );
    }

    #[test]
    fn audio_renders_audio_element() {
        let html = crate::convert("audio::podcast.mp3[]");
        assert_eq!(
            html.trim_end(),
            "<div class=\"audioblock\">\n\
             <div class=\"content\">\n\
             <audio src=\"podcast.mp3\" controls>\n\
             Your browser does not support the audio tag.\n\
             </audio>\n\
             </div>\n\
             </div>"
        );
    }

    #[test]
    fn video_title_start_end_and_options() {
        // A title becomes the `<div class="title">`; `start`/`end` form the
        // `#t=` media fragment; `autoplay`/`loop` are boolean attributes and
        // `nocontrols` suppresses `controls`.
        let html = crate::convert(
            ".My video\nvideo::vid.webm[start=10,end=20,opts=\"autoplay,loop,nocontrols\"]",
        );
        assert_eq!(
            html.trim_end(),
            "<div class=\"videoblock\">\n\
             <div class=\"title\">My video</div>\n\
             <div class=\"content\">\n\
             <video src=\"vid.webm#t=10,20\" autoplay loop>\n\
             Your browser does not support the video tag.\n\
             </video>\n\
             </div>\n\
             </div>"
        );
    }

    #[test]
    fn audio_start_only_and_autoplay() {
        // A lone `start` yields `#t=<start>`; a lone `end` would yield
        // `#t=,<end>`. Audio has no `muted` option.
        let html = convert("audio::a.ogg[opts=autoplay,start=5]");
        assert!(content(&html).contains("<audio src=\"a.ogg#t=5\" autoplay controls>"));
    }

    #[test]
    fn video_youtube_embed() {
        // A `youtube` poster value selects the YouTube `<iframe>` embed; the
        // `?rel=0` parameter is always present and `allowfullscreen` is on by
        // default.
        let html = crate::convert("video::12345[youtube]");
        assert_eq!(
            html.trim_end(),
            "<div class=\"videoblock\">\n\
             <div class=\"content\">\n\
             <iframe src=\"https://www.youtube.com/embed/12345?rel=0\" frameborder=\"0\" allowfullscreen></iframe>\n\
             </div>\n\
             </div>"
        );
    }

    #[test]
    fn video_youtube_dynamic_playlist() {
        // A comma-separated target is a dynamic playlist: the embed targets the
        // first id and adds a `playlist=` of the whole list.
        let html = convert("video::v1,v2,v3[youtube]");
        assert!(content(&html).contains(
            "src=\"https://www.youtube.com/embed/v1?rel=0&amp;playlist=v1,v2,v3\" frameborder=\"0\" allowfullscreen"
        ));
    }

    #[test]
    fn video_vimeo_embed() {
        // A `vimeo` poster value selects the Vimeo `<iframe>` embed; `width`
        // is honored on the iframe.
        let html = crate::convert("video::67890[vimeo,width=300]");
        assert_eq!(
            html.trim_end(),
            "<div class=\"videoblock\">\n\
             <div class=\"content\">\n\
             <iframe width=\"300\" src=\"https://player.vimeo.com/video/67890\" frameborder=\"0\" allowfullscreen></iframe>\n\
             </div>\n\
             </div>"
        );
    }

    #[test]
    fn media_id_and_role_on_wrapper() {
        // The `[#id.role]` shorthand above the macro puts the id on the wrapper
        // and appends the role to the class list.
        let html = convert("[#myid.myrole]\nvideo::x.mp4[]");
        assert!(content(&html).starts_with("<div id=\"myid\" class=\"videoblock myrole\">"));
    }

    #[test]
    fn video_macro_role_overrides_block_role() {
        // A `role=` inside the macro wins outright over the block's shorthand
        // role, matching Asciidoctor's `node.role`.
        let html = convert("[#aa.bb]\naudio::s.mp3[role=cc]");
        assert!(content(&html).starts_with("<div id=\"aa\" class=\"audioblock cc\">"));
    }

    #[test]
    fn video_float_and_align_classes() {
        // `float` and `text-<align>` classes sit between `videoblock` and the
        // role(s).
        let html = convert("video::z.mp4[float=left,align=center,role=baz]");
        assert!(content(&html).starts_with("<div class=\"videoblock left text-center baz\">"));
    }

    #[test]
    fn video_poster_and_preload_self_hosted() {
        // A non-service `poster` value is a poster image resolved through
        // `imagesdir`; `preload` is emitted verbatim. `muted` is a boolean
        // attribute for video (but not audio).
        let html = convert(
            ":imagesdir: media\n\nvideo::v.mp4[height=200,poster=thumb.jpg,preload=auto,opts=\"muted,nocontrols\"]",
        );
        assert!(content(&html).contains(
            "<video src=\"media/v.mp4\" height=\"200\" poster=\"media/thumb.jpg\" muted preload=\"auto\">"
        ));
    }

    #[test]
    fn media_uri_prefixes_imagesdir_and_preserves_uri_target() {
        // A bare target is resolved against `imagesdir` with no `./` prefix; a
        // URI target is preserved (spaces percent-encoded) and ignores
        // `imagesdir`.
        let html = convert(
            ":imagesdir: assets\n\nvideo::sub/clip.webm[]\n\nvideo::https://ex.com/a b.mp4[]",
        );
        let body = content(&html);
        assert!(body.contains("<video src=\"assets/sub/clip.webm\" controls>"));
        assert!(body.contains("<video src=\"https://ex.com/a%20b.mp4\" controls>"));
    }

    #[test]
    fn video_vimeo_hash_query_params_and_nofullscreen() {
        // A `<video-id>/<hash>` target supplies the `h=` parameter; the query
        // params are introduced by `?` then `&amp;`; `nofullscreen` drops the
        // `allowfullscreen` attribute.
        let html = convert("video::vid/myhash[vimeo,opts=\"autoplay,loop,muted,nofullscreen\"]");
        assert!(content(&html).contains(
            "<iframe src=\"https://player.vimeo.com/video/vid?h=myhash&amp;autoplay=1&amp;loop=1&amp;muted=1\" frameborder=\"0\"></iframe>"
        ));
    }

    #[test]
    fn video_youtube_list_options_and_nofullscreen() {
        // A `<video-id>/<list-id>` target sets `list=`; the query flags and the
        // `fs=0`/no-`allowfullscreen` pair for `nofullscreen` are all covered.
        let html = convert(
            "video::abc/PL123[youtube,start=30,end=90,opts=\"autoplay,loop,modest,nocontrols,nofullscreen\"]",
        );
        assert!(content(&html).contains(
            "<iframe src=\"https://www.youtube.com/embed/abc?rel=0&amp;start=30&amp;end=90&amp;autoplay=1&amp;loop=1&amp;controls=0&amp;list=PL123&amp;fs=0&amp;modestbranding=1\" frameborder=\"0\"></iframe>"
        ));
    }

    #[test]
    fn video_youtube_loop_falls_back_to_video_id_playlist() {
        // With `loop` but no explicit list/playlist, the playlist falls back to
        // the video id so the loop works.
        let html = convert("video::vid[youtube,opts=loop]");
        assert!(content(&html).contains(
            "src=\"https://www.youtube.com/embed/vid?rel=0&amp;loop=1&amp;playlist=vid\""
        ));
    }

    #[test]
    fn video_embed_empty_asset_uri_scheme_is_scheme_relative() {
        // An empty `asset-uri-scheme` yields a scheme-relative `//…` embed URL.
        let html = convert_with(
            "video::v[youtube]",
            &Options::new().attribute("asset-uri-scheme", ""),
        );
        assert!(content(&html).contains("src=\"//www.youtube.com/embed/v?rel=0\""));
    }

    #[test]
    fn unordered_list_renders_ulist() {
        let html = convert("* one\n* two");
        assert!(html.contains(
            "<div class=\"ulist\">\n<ul>\n<li>\n<p>one</p>\n</li>\n<li>\n<p>two</p>\n</li>\n</ul>\n</div>"
        ));
    }

    #[test]
    fn ordered_list_renders_olist_with_style() {
        let html = convert(". one\n. two");
        assert!(html.contains(
            "<div class=\"olist arabic\">\n<ol class=\"arabic\">\n<li>\n<p>one</p>\n</li>"
        ));
    }

    #[test]
    fn ordered_list_honors_an_explicit_numbering_style() {
        // An explicit `[loweralpha]` overrides the marker-derived style (the
        // marker here is a plain `.`, which alone would be arabic), driving
        // both the wrapper/`<ol>` class and the HTML `type`.
        let html = convert("[loweralpha]\n. one\n. two");
        assert!(
            html.contains("<div class=\"olist loweralpha\">\n<ol class=\"loweralpha\" type=\"a\">")
        );
    }

    #[test]
    fn ordered_list_passes_a_non_numbering_style_through() {
        // A declared style that is not a numbering keyword is still passed
        // through as the wrapper/`<ol>` class, matching Asciidoctor; the `<ol>`
        // then carries no HTML `type`, since only the numbering keywords map to
        // one.
        let html = convert("[foo]\n. one\n. two");
        assert!(
            html.contains("<div class=\"olist foo\">\n<ol class=\"foo\">\n<li>"),
            "{html}"
        );
    }

    #[test]
    fn callout_list_renders_ol() {
        // A callout list annotating a verbatim block renders as `<div
        // class="colist arabic"><ol>` of `<li><p>…</p></li>`, and the parser
        // substitutes the callout numbers into the `<pre>` as `<b
        // class="conum">(n)</b>`.
        let html = convert("----\ncode <1>\nmore <2>\n----\n\n<1> first\n<2> second");
        assert!(html.contains("code <b class=\"conum\">(1)</b>"));
        assert!(html.contains(
            "<div class=\"colist arabic\">\n<ol>\n<li>\n<p>first</p>\n</li>\n<li>\n<p>second</p>\n</li>\n</ol>\n</div>"
        ));
    }

    #[test]
    fn callout_list_with_icons_renders_image_table() {
        // With `icons` set, the list becomes a two-column `<table>` whose first
        // cell is the numbered callout image.
        let html = crate::convert_with(
            "----\ncode <1>\n----\n\n<1> first",
            &Options::new().attribute("icons", ""),
        );
        assert!(html.contains(
            "<div class=\"colist arabic\">\n<table>\n<tr>\n\
             <td><img src=\"./images/icons/callouts/1.png\" alt=\"1\"></td>\n\
             <td>first</td>\n</tr>\n</table>\n</div>"
        ));
    }

    #[test]
    fn callout_icon_src_escapes_hostile_iconsdir() {
        // A double quote in `iconsdir` must not break out of the callout list's
        // `src` attribute: the path is attribute-escaped (`"` -> `&quot;`), so
        // no raw event-handler markup reaches the `<td>` image. (The
        // image the parser substitutes into the preceding `<pre>` is
        // rendered by `asciidoc-parser`, not here.)
        let html = crate::convert_with(
            "----\ncode <1>\n----\n\n<1> first",
            &Options::new()
                .attribute("icons", "")
                .attribute("iconsdir", "x\"onerror=alert(1)"),
        );
        assert!(html
            .contains("<td><img src=\"x&quot;onerror=alert(1)/callouts/1.png\" alt=\"1\"></td>"));
    }

    #[test]
    fn callout_list_with_icons_font_renders_conum_table() {
        // Under `:icons: font`, the first cell holds the Font Awesome
        // `<i class="conum">`/`<b>` pair.
        let html = crate::convert_with(
            "----\ncode <1>\n----\n\n<1> first",
            &Options::new().attribute("icons", "font"),
        );
        assert!(html.contains(
            "<div class=\"colist arabic\">\n<table>\n<tr>\n\
             <td><i class=\"conum\" data-value=\"1\"></i><b>1</b></td>\n\
             <td>first</td>\n</tr>\n</table>\n</div>"
        ));
    }

    #[test]
    fn callout_list_with_icons_appends_attached_blocks_in_the_cell() {
        // An icon-based callout item that carries attached blocks (a
        // continuation paragraph here) renders them inside the second `<td>`,
        // after the principal text and with no trailing newline before
        // `</td>`, matching Asciidoctor's `#{item.text}#{LF + item.content}`.
        let html = crate::convert_with(
            "----\ncode <1>\n----\n\n<1> first line\n+\nsecond paragraph\n",
            &Options::new().attribute("icons", "font"),
        );
        assert!(html.contains(
            "<td><i class=\"conum\" data-value=\"1\"></i><b>1</b></td>\n\
             <td>first line\n<div class=\"paragraph\">\n<p>second paragraph</p>\n</div></td>"
        ));
    }

    #[test]
    fn checklist_renders_default_ballot_markers() {
        // An unordered list with any checkbox item becomes a checklist: the
        // wrapper and `<ul>` gain the `checklist` class, and each checkbox
        // item's text is prefixed with the ballot-box entity —
        // `&#10063;` unchecked, `&#10003;` checked. A plain item in the
        // same list keeps a bare `<p>`.
        let html = convert("* [ ] todo\n* [x] done\n* plain");
        assert!(html.contains("<div class=\"ulist checklist\">"));
        assert!(html.contains("<ul class=\"checklist\">"));
        assert!(html.contains("<p>&#10063; todo</p>"));
        assert!(html.contains("<p>&#10003; done</p>"));
        assert!(html.contains("<p>plain</p>"));
    }

    #[test]
    fn checklist_interactive_renders_input_checkboxes() {
        // The `%interactive` option swaps the entity markers for real
        // `<input type="checkbox">` controls, `checked` for a checked item.
        let html = convert("[%interactive]\n* [ ] todo\n* [x] done");
        assert!(html.contains("<p><input type=\"checkbox\" data-item-complete=\"0\"> todo</p>"));
        assert!(
            html.contains("<p><input type=\"checkbox\" data-item-complete=\"1\" checked> done</p>")
        );
    }

    #[test]
    fn checklist_with_icons_font_renders_font_awesome_markers() {
        // Under `:icons: font`, a non-interactive checklist uses Font Awesome
        // glyphs instead of the ballot-box entities.
        let html = crate::convert_with(
            "* [ ] todo\n* [x] done",
            &Options::new().attribute("icons", "font"),
        );
        assert!(html.contains("<p><i class=\"fa fa-square-o\"></i> todo</p>"));
        assert!(html.contains("<p><i class=\"fa fa-check-square-o\"></i> done</p>"));
    }

    #[test]
    fn block_metadata_between_list_items_is_dropped() {
        // A block anchor or attribute line directly above a later item belongs
        // to no block, so Asciidoctor drops it: the `<li>` gets neither the id
        // nor the role.
        for metadata in ["[[second]]", "[.special]", "[#second.special]"] {
            let html = convert(&format!("* one\n{metadata}\n* two"));
            assert!(
                html.contains("<li>\n<p>one</p>\n</li>\n<li>\n<p>two</p>\n</li>"),
                "metadata `{metadata}`:\n{html}"
            );
        }
    }

    #[test]
    fn description_list_renders_dlist() {
        // A plain description list is `<div class="dlist"><dl>`, each term a
        // `<dt class="hdlist1">` and each description a `<dd>` holding the
        // principal text as a bare `<p>`, matching Asciidoctor's
        // `convert_dlist`.
        let html = convert("CPU:: The brain\nRAM:: The memory");
        assert!(html.contains(
            "<div class=\"dlist\">\n<dl>\n\
             <dt class=\"hdlist1\">CPU</dt>\n<dd>\n<p>The brain</p>\n</dd>\n\
             <dt class=\"hdlist1\">RAM</dt>\n<dd>\n<p>The memory</p>\n</dd>\n</dl>\n</div>"
        ));
    }

    #[test]
    fn description_list_folds_subsequent_line_and_appends_continuation_block() {
        // A term with no inline text folds the immediately-following paragraph
        // into its principal text (a bare `<p>`), while a paragraph attached by
        // a `+` continuation stays a block (`<div class="paragraph">`).
        let html = convert("term::\ndef\n+\nattached");
        assert!(html.contains(
            "<dt class=\"hdlist1\">term</dt>\n<dd>\n<p>def</p>\n\
             <div class=\"paragraph\">\n<p>attached</p>\n</div>\n</dd>"
        ));
    }

    #[test]
    fn description_list_groups_multiple_terms_with_one_description() {
        // Consecutive terms with no description of their own share the next
        // term's `<dd>`: each becomes its own `<dt>` ahead of the single
        // `<dd>`.
        let html = convert("term1::\nterm2:: shared");
        assert!(html.contains(
            "<dt class=\"hdlist1\">term1</dt>\n\
             <dt class=\"hdlist1\">term2</dt>\n<dd>\n<p>shared</p>\n</dd>"
        ));
    }

    #[test]
    fn qanda_description_list_renders_ordered_questions() {
        // The `qanda` style renders `<div class="qlist qanda"><ol>`, each entry
        // an `<li>` with emphasized `<p><em>…</em></p>` questions.
        let html = convert("[qanda]\nWhat?:: This.");
        assert!(html.contains(
            "<div class=\"qlist qanda\">\n<ol>\n<li>\n<p><em>What?</em></p>\n<p>This.</p>\n</li>\n</ol>\n</div>"
        ));
    }

    #[test]
    fn horizontal_description_list_renders_table() {
        // The `horizontal` style renders `<div class="hdlist"><table>`, the
        // terms in an `hdlist1` label cell and the description in an `hdlist2`
        // cell.
        let html = convert("[horizontal]\nCPU:: brain");
        assert!(html.contains(
            "<div class=\"hdlist\">\n<table>\n<tr>\n\
             <td class=\"hdlist1\">\nCPU\n</td>\n\
             <td class=\"hdlist2\">\n<p>brain</p>\n</td>\n</tr>\n</table>\n</div>"
        ));
    }

    #[test]
    fn description_list_accepts_a_named_style() {
        // Compare only the content: the footer holds the current time, which
        // can differ between two conversions.
        let convert = |source: &str| content(&convert(source));

        for style in ["horizontal", "qanda", "glossary"] {
            let named = convert(&format!("[style={style}]\nCPU:: brain"));
            assert_eq!(named, convert(&format!("[{style}]\nCPU:: brain")));
            assert_ne!(named, convert("CPU:: brain"));
        }

        // A positional style wins over a named one.
        assert_eq!(
            convert("[horizontal,style=qanda]\nCPU:: brain"),
            convert("[horizontal]\nCPU:: brain")
        );
    }

    #[test]
    fn horizontal_description_list_sets_column_widths() {
        // `labelwidth`/`itemwidth` emit a `<colgroup>` whose `<col>`s carry the
        // widths as inline styles (Asciidoctor's `style="width: N%;"`), and the
        // `strong` option bolds the label cell.
        let html = convert("[horizontal%strong,labelwidth=20%,itemwidth=80%]\nCPU:: brain");
        assert!(html.contains(
            "<colgroup>\n<col style=\"width: 20%;\">\n<col style=\"width: 80%;\">\n</colgroup>"
        ));
        assert!(html.contains("<td class=\"hdlist1 strong\">"));
    }

    #[test]
    fn horizontal_description_list_with_one_column_width_leaves_the_other_bare() {
        // With only `labelwidth` set, Asciidoctor still emits both `<col>`s:
        // the label column carries its width, the item column is a bare
        // `<col>`.
        let html = convert("[horizontal,labelwidth=30%]\nCPU:: brain");
        assert!(html.contains("<colgroup>\n<col style=\"width: 30%;\">\n<col>\n</colgroup>"));
    }

    #[test]
    fn dlist_narrowing_helpers_handle_both_arms() {
        // `dlist_entries` narrows through these helpers on the assumption that
        // a description list only holds `DefinedTerm` list items. That
        // always holds during rendering, so exercise both arms directly
        // here: a non-list block and a non-description marker take the
        // `None` paths a real document never reaches.
        use asciidoc_parser::{blocks::FindBlocks, Parser};

        use super::{as_list_item, dlist_term_text};

        // A bullet list: the `<ul>` block is not a list item, its child is, and
        // that child's marker is not a description term. `child_blocks()` on
        // the `&Block` descends into the list's items without a
        // narrowing branch.
        let mut parser = Parser::default();
        let ulist = parser.parse("* bullet\n");
        let list_block = ulist.child_blocks().next().unwrap();
        assert!(as_list_item(list_block).is_none());

        let bullet_item = as_list_item(list_block.child_blocks().next().unwrap())
            .expect("a list's child is always a list item");
        assert!(dlist_term_text(bullet_item).is_none());

        // A description list: the item's `DefinedTerm` marker yields its term.
        let mut parser = Parser::default();
        let dlist = parser.parse("term:: def\n");
        let dlist_block = dlist.child_blocks().next().unwrap();
        let term_item = as_list_item(dlist_block.child_blocks().next().unwrap()).unwrap();
        assert_eq!(dlist_term_text(term_item).as_deref(), Some("term"));
    }

    // Comments render to nothing, matching Asciidoctor. The parser preserves
    // them; the renderer drops them (see `renders_nothing`). These use the real
    // embedded `crate::convert` (the module's `convert` is shadowed to
    // standalone) so the assertions see only the body.

    #[test]
    fn block_comment_is_dropped() {
        let html =
            crate::convert("first paragraph\n\n////\nblock comment\n////\n\nsecond paragraph");
        assert!(!html.contains("block comment"));
        assert!(!html.contains("unsupported"));
        assert_eq!(html.matches("class=\"paragraph\"").count(), 2);
    }

    #[test]
    fn isolated_line_comment_creates_no_empty_paragraph() {
        // An isolated `//` line survives parsing as an empty paragraph; it must
        // not render as `<p></p>`, so only the two real paragraphs remain.
        let html = crate::convert("first paragraph\n\n// line comment\n\nsecond paragraph");
        assert!(!html.contains("line comment"));
        assert!(!html.contains("<p></p>"));
        assert_eq!(html.matches("<p>").count(), 2);
    }

    #[test]
    fn empty_inline_passthrough_paragraph_renders_an_empty_p() {
        // A paragraph whose entire content is an empty inline passthrough
        // substitutes to nothing, but — unlike a line comment — it is real
        // content, so Asciidoctor keeps it as `<p></p>`. The two spellings
        // (`pass:[]` and `$$$$`) both render the empty paragraph.
        for input in ["pass:[]", "$$$$"] {
            let html = crate::convert(input);
            assert_eq!(
                html.trim_end(),
                "<div class=\"paragraph\">\n<p></p>\n</div>"
            );
        }
    }

    #[test]
    fn adjacent_line_comment_is_stripped_within_a_paragraph() {
        // A `//` line between two content lines is stripped, joining them into
        // a single paragraph rather than dropping the whole block.
        let html = crate::convert("first line\n// line comment\nsecond line");
        assert!(!html.contains("line comment"));
        assert!(html.contains("<p>first line\nsecond line</p>"));
    }

    #[test]
    fn comment_styled_paragraph_is_dropped() {
        let html = crate::convert("Before.\n\n[comment]\nhidden text\nmore\n\nAfter.");
        assert!(!html.contains("hidden text"));
        assert_eq!(html.matches("class=\"paragraph\"").count(), 2);
    }

    #[test]
    fn comment_styled_open_block_is_dropped() {
        let html = crate::convert("Before.\n\n[comment]\n--\nhidden\n--\n\nAfter.");
        assert!(!html.contains("hidden"));
        assert!(!html.contains("unsupported"));
        assert_eq!(html.matches("class=\"paragraph\"").count(), 2);
    }

    #[test]
    fn triple_slash_is_not_a_line_comment() {
        // Only a `//` prefix begins a line comment; `///` is ordinary text.
        let html = crate::convert("/// not a line comment");
        assert!(html.contains("/// not a line comment"));
    }

    #[test]
    fn is_line_comment_paragraph_classifies_sources() {
        use super::is_line_comment_paragraph;

        // A single line comment, and several stacked comment lines, are comment
        // paragraphs; the multi-line case exercises the per-line scan.
        assert!(is_line_comment_paragraph("// a comment"));
        assert!(is_line_comment_paragraph("//c1\n//c2\n//c3"));

        // A bare `//` (empty comment) still counts.
        assert!(is_line_comment_paragraph("//"));

        // A whitespace-only line among the comments is skipped, not treated as
        // non-comment content — the branch a paragraph's own source never
        // reaches (a blank line ends the paragraph), so it is pinned here.
        assert!(is_line_comment_paragraph("//c1\n   \n//c2"));
        assert!(is_line_comment_paragraph("//c1\n\t\n//c2"));

        // Any non-comment line disqualifies the whole paragraph: real text, an
        // empty inline passthrough (the #200 case), or a `///` that is ordinary
        // text rather than a comment marker.
        assert!(!is_line_comment_paragraph("pass:[]"));
        assert!(!is_line_comment_paragraph("$$$$"));
        assert!(!is_line_comment_paragraph("/// not a comment"));
        assert!(!is_line_comment_paragraph("//c1\ntext"));
        assert!(!is_line_comment_paragraph("text\n//c1"));

        // A source with no non-blank line is not a comment paragraph.
        assert!(!is_line_comment_paragraph(""));
        assert!(!is_line_comment_paragraph("   \n\t"));
    }

    #[test]
    fn block_comment_at_end_of_document_creates_no_paragraph() {
        // Trailing newlines after a closing comment block must not produce a
        // spurious empty paragraph.
        let html = crate::convert("paragraph\n\n////\nblock comment\n////\n\n\n");
        assert!(!html.contains("block comment"));
        assert_eq!(html.matches("class=\"paragraph\"").count(), 1);
    }

    #[test]
    fn block_title_and_roles_appear_on_wrapper() {
        let html = convert(".A caption\n[.lead]\nParagraph text.");
        assert!(html.contains("<div class=\"paragraph lead\">"));
        assert!(html.contains("<div class=\"title\">A caption</div>"));
    }

    // The following exercise the document-attribute-driven skeleton, reading
    // resolved attributes straight off the `Document`.

    #[test]
    fn lang_attribute_drives_html_lang() {
        let html = convert("= Doc\n:lang: de\n\nBody.");
        assert!(html.contains("<html lang=\"de\">"));
    }

    #[test]
    fn doctype_drives_body_class() {
        // `article` is the only doctype this renderer models, so
        // `Options::apply` pins `doctype` to `article` and locks it
        // against the document. A document `:doctype: book` is
        // therefore dropped and the `<body class>` stays `article` (see
        // the pin and its unit tests in `options.rs`).
        let html = convert("= Doc\n:doctype: book\n\nBody.");
        assert!(html.contains("<body class=\"article\">"));
    }

    #[test]
    fn notitle_suppresses_the_header_h1() {
        let html = convert("= Doc\n:notitle:\n\nBody.");
        assert!(!html.contains("<h1>"));

        // The title still populates <head>.
        assert!(html.contains("<title>Doc</title>"));
    }

    #[test]
    fn noheader_suppresses_the_header() {
        let html = convert("= Doc\n:noheader:\n\nBody.");
        assert!(!html.contains("<div id=\"header\">"));
    }

    #[test]
    fn nofooter_suppresses_the_footer() {
        let html = convert("= Doc\n:nofooter:\n\nBody.");
        assert!(!html.contains("<div id=\"footer\">"));
    }

    #[test]
    fn footer_stamps_last_updated_docdatetime() {
        // A standalone document's footer stamps "{last-update-label}
        // {docdatetime}". A pinned reference time makes the stamp
        // deterministic: 2019-01-02 03:04:05 at a +06:00 offset.
        let html = convert_with(
            "= Doc\n\nBody.",
            &Options::new().reference_time(ReferenceTime::from_local(
                2019,
                1,
                2,
                3,
                4,
                5,
                6 * 3600,
            )),
        );

        assert!(
            html.contains("Last updated 2019-01-02 03:04:05 +0600"),
            "footer should stamp the docdatetime: {html}"
        );
    }

    #[test]
    fn input_mtime_drives_the_footer_stamp_over_the_reference_time() {
        // The footer's docdatetime belongs to the `doc*` family, which follows
        // a pinned input mtime even as the reference time ("now", the
        // `local*` family) differs — mirroring Asciidoctor's
        // `input_mtime`.
        let html = convert_with(
            "= Doc\n\nBody.",
            &Options::new()
                .reference_time(ReferenceTime::from_unix_timestamp(0))
                .input_mtime(ReferenceTime::from_local(2019, 1, 2, 3, 4, 5, 0)),
        );

        assert!(
            html.contains("Last updated 2019-01-02 03:04:05 UTC"),
            "footer docdatetime should follow the input mtime: {html}"
        );
        assert!(
            !html.contains("1970"),
            "the reference time should not leak in: {html}"
        );
    }

    #[test]
    fn reproducible_suppresses_the_footer_stamp() {
        // `reproducible` drops the "Last updated" stamp, so the output is
        // stable across builds. The `generator` meta stays, as in Asciidoctor.
        let html = convert_with(
            "= Doc\n:reproducible:\n\nBody.",
            &Options::new().reference_time(ReferenceTime::from_unix_timestamp(0)),
        );

        assert!(
            !html.contains("Last updated"),
            "the footer stamp should be suppressed: {html}"
        );
        assert!(
            html.contains("name=\"generator\""),
            "the generator meta should stay: {html}"
        );

        // Only the footer's text is dropped; the footer frame itself remains.
        assert!(html.contains("<div id=\"footer\">"));
    }

    #[test]
    fn footer_shows_version_label_and_revnumber() {
        // A revision line's number drives the footer's "{version-label}
        // {revnumber}" line; `version-label` defaults to "Version".
        let html = convert_with(
            "= Doc\nAuthor Name\nv2.0, 2020-01-01\n\nBody.",
            &Options::new().reference_time(ReferenceTime::from_unix_timestamp(0)),
        );

        assert!(
            html.contains("Version 2.0<br>"),
            "footer should show the version line: {html}"
        );
    }

    #[test]
    fn unsetting_last_update_label_drops_the_footer_stamp() {
        // Unsetting `last-update-label` removes the "Last updated" stamp while
        // leaving the footer frame (and its now-empty text div) in place,
        // matching Asciidoctor's `(attr? 'last-update-label')` gate.
        let html = convert_with(
            "= Doc\n\nBody.",
            &Options::new()
                .unset_attribute("last-update-label")
                .reference_time(ReferenceTime::from_unix_timestamp(0)),
        );

        assert!(
            !html.contains("Last updated"),
            "the footer stamp should be gone: {html}"
        );
        assert!(html.contains("<div id=\"footer-text\">"));
    }

    // Embedded, body-only output shows the doctitle `<h1>` only when the title
    // toggle is enabled, and never emits the header or footer frame. The toggle
    // is the resolved `showtitle` attribute (off by default for embedded
    // output); because `asciidoc-parser` links `showtitle` and `notitle` as
    // inverse spellings of it, unsetting `notitle` enables the title too, and
    // when both are given the last assignment wins. These call
    // `crate::convert_with` directly — the module's `convert`/`convert_with`
    // are shadowed to force standalone output.

    /// Whether embedded output for `source` emits the doctitle `<h1>`,
    /// asserting along the way that neither the header nor the footer frame
    /// appears.
    fn embedded_shows_title(source: &str) -> bool {
        let html = crate::convert_with(source, &Options::new());
        assert!(
            !html.contains("id=\"header\""),
            "embedded has no header: {html}"
        );
        assert!(
            !html.contains("id=\"footer\""),
            "embedded has no footer: {html}"
        );
        html.contains("<h1>Doc</h1>")
    }

    #[test]
    fn embedded_hides_the_title_by_default() {
        assert!(!embedded_shows_title("= Doc\n\nBody."));
    }

    #[test]
    fn embedded_shows_the_title_under_showtitle() {
        assert!(embedded_shows_title("= Doc\n:showtitle:\n\nBody."));
    }

    #[test]
    fn embedded_shows_the_title_when_notitle_is_unset() {
        // `:!notitle:` is the inverse spelling of `:showtitle:`, so it enables
        // the embedded title just the same.
        assert!(embedded_shows_title("= Doc\n:!notitle:\n\nBody."));
    }

    #[test]
    fn embedded_hides_the_title_under_notitle() {
        assert!(!embedded_shows_title("= Doc\n:notitle:\n\nBody."));
    }

    #[test]
    fn embedded_title_toggle_honors_the_last_assignment() {
        // The two attributes track one toggle, so the last assignment wins.
        assert!(embedded_shows_title(
            "= Doc\n:notitle:\n:showtitle:\n\nBody."
        ));
        assert!(!embedded_shows_title(
            "= Doc\n:showtitle:\n:notitle:\n\nBody."
        ));
    }

    #[test]
    fn standalone_title_ignores_an_api_showtitle_unset() {
        // In Asciidoctor only `notitle` controls the title of a standalone
        // document from the API. The document can still hide its title.
        for options in [
            Options::new().unset_attribute("showtitle"),
            Options::new().unset_default("showtitle"),
        ] {
            let options = options.standalone(true);
            let shown = crate::convert_with("= Doc\n\nBody.", &options);
            assert!(shown.contains("<h1>Doc</h1>"));

            // An entry in the body comes too late to hide it.
            for entry in [":showtitle!:", ":notitle:"] {
                let source = format!("= Doc\n\nBody.\n\n{entry}\n\nMore.");
                let shown = crate::convert_with(&source, &options);
                assert!(shown.contains("<h1>Doc</h1>"), "{entry}");
            }

            let hidden = crate::convert_with("= Doc\n:notitle:\n\nBody.", &options);
            assert!(!hidden.contains("<h1>"));

            let options = options.standalone(false).set_default("notitle");
            let embedded = crate::convert_with("= Doc\n\nBody.", &options);
            assert!(!embedded.contains("<h1>"));
        }
    }

    #[test]
    fn embedded_title_responds_to_the_notitle_api_toggle() {
        // The linkage also applies to API-supplied attributes: unsetting
        // `notitle` from the API enables the title, setting it hides it.
        let shown =
            crate::convert_with("= Doc\n\nBody.", &Options::new().unset_attribute("notitle"));
        assert!(shown.contains("<h1>Doc</h1>"));
        let hidden =
            crate::convert_with("= Doc\n\nBody.", &Options::new().set_attribute("notitle"));
        assert!(!hidden.contains("<h1>"));
    }

    #[test]
    fn author_name_and_email_are_escaped() {
        // The name arrives already header-substituted (`&` encoded to `&amp;`),
        // so it is placed as-is. A `"` cannot break out of the `mailto:` href,
        // because the macros substitution does not take it as part of an email
        // address.
        let html = convert("= Doc\nJerry <a\"b@example.com>\n\nBody.");
        assert!(html.contains("<span id=\"author\" class=\"author\">Jerry</span>"));
        assert!(html.contains(
            "<span id=\"email\" class=\"email\">a\"<a href=\"mailto:b@example.com\">b@example.com</a></span>"
        ));

        // `&` isn't allowed in an author name, so the line doesn't match the
        // author pattern and Asciidoctor takes all of it as the name, email
        // included.
        let html = convert("= Doc\nBen & Jerry <ben@example.com>\n\nBody.");
        assert!(html.contains(
            "<span id=\"author\" class=\"author\">Ben &amp; Jerry &lt;ben@example.com&gt;</span>"
        ));
        assert!(!html.contains("id=\"email\""));
    }

    /// Asserts that the byline of a document with the given header lines names
    /// its (first) author as `expected`. Except where a test says otherwise,
    /// the expected values below are the output of Asciidoctor 2.0.26.
    fn assert_byline_author(header: &str, expected: &str) {
        let html = convert(&format!("= Doc\n{header}\n\nBody."));
        let expected = format!("<span id=\"author\" class=\"author\">{expected}</span>");
        assert!(html.contains(&expected), "{header}: {html}");
    }

    #[test]
    fn author_entry_name_is_escaped() {
        assert_byline_author(
            ":author: Foo <script>x</script>",
            "Foo &lt;script&gt;x&lt;/script&gt;",
        );
        assert_byline_author(
            ":author: <script>x</script>",
            "&lt;script&gt;x&lt;/script&gt;",
        );
        assert_byline_author(":author: A & B", "A &amp; B");
        assert_byline_author(":Author: A & B", "A &amp; B");
        assert_byline_author(":author: A_B  &  C D", "A B &amp; C D");
        assert_byline_author(
            ":author: Joan O'Brien & (C)",
            "Joan O&#8217;Brien &amp; &#169;",
        );

        // The last entry wins, including over an author line above it.
        assert_byline_author(":author: Q <b>\n:author: A & B", "A &amp; B");
        assert_byline_author(
            "Kim Lee; Pat Doe\n:author: A & <b>B</b>",
            "A &amp; &lt;b&gt;B&lt;/b&gt;",
        );

        // A pass macro that isn't the whole value is not a macro here.
        assert_byline_author(
            ":author: Foo pass:[<b>x</b>]",
            "Foo pass:[&lt;b&gt;x&lt;/b&gt;]",
        );
    }

    #[test]
    fn author_entry_name_with_an_inline_email_is_escaped() {
        // The parser splits the email off the name, where Asciidoctor keeps it
        // as part of the name. The name is escaped all the same.
        assert_byline_author(":author: Jane & Co <jane@example.org>", "Jane &amp; Co");
    }

    #[test]
    fn substituted_author_name_is_not_escaped_twice() {
        // An entity written in the source survives as that entity.
        assert_byline_author(":author: A &amp; B", "A &amp; B");
        assert_byline_author(":author: A &lt; B & C", "A &lt; B &amp; C");

        // The parser has already substituted these names.
        assert_byline_author("Ben & Jerry", "Ben &amp; Jerry");
        assert_byline_author(":org: B & <i>\n:author: {org}", "B &amp; &lt;i&gt;");
        assert_byline_author(":org: B & <i>\n:author: A {org}", "A B &amp; &lt;i&gt;");
        assert_byline_author(":author_1: A & <b>", "A &amp; &lt;b&gt;");

        // An entry above an author line that names the same author.
        assert_byline_author(":author: A &amp; B\nA & B", "A &amp; B");
    }

    #[test]
    fn author_entry_pass_macro_yields_live_markup() {
        assert_byline_author(
            ":author: pass:n[http://example.org[Org]]",
            "<a href=\"http://example.org\">Org</a>",
        );
        assert_byline_author(":author: pass:[<b>A</b> & B]", "<b>A</b> & B");
        assert_byline_author(
            ":author: pass:c[<i>B</i> & C]",
            "&lt;i&gt;B&lt;/i&gt; &amp; C",
        );
        assert_byline_author(":org: pass:[<i>C</i>]\n:author: A {org}", "A <i>C</i>");
    }

    #[test]
    fn byline_author_name_gets_replacements() {
        // Asciidoctor runs the replacements step on the byline author name, so
        // a typewriter apostrophe becomes typographic and `(C)` the
        // copyright sign — matching `asciidoctor`'s output exactly.
        let html = convert("= Doc\nJoan O'Brien (C)\n\nBody.");
        assert!(
            html.contains("<span id=\"author\" class=\"author\">Joan O&#8217;Brien &#169;</span>")
        );
    }

    #[test]
    fn author_meta_joins_and_escapes_the_authors() {
        // The head `<meta name="author">` carries the comma-joined author
        // names.
        let html = convert("= Doc\nKismet Lee; Pax Draeke\n\nBody.");
        assert!(html.contains("<meta name=\"author\" content=\"Kismet Lee, Pax Draeke\">"));

        // Angle brackets that are part of the name are escaped, not stripped.
        let html = convert("= Doc\n:author: Foo <bar> Baz\n\nBody.");
        assert!(html.contains("<meta name=\"author\" content=\"Foo &lt;bar&gt; Baz\">"));
    }

    #[test]
    fn author_meta_matches_asciidoctor() {
        // Except for the last case, each expected value is the output of
        // Asciidoctor 2.0.26.
        for (header, expected) in [
            // Live markup is removed.
            (":author: pass:n[http://example.org[Org]]", "Org"),
            (":author: pass:q[*A* B]", "A B"),
            (":org: pass:[<i>C</i>]\n:author: A {org}", "A C"),
            (":author_1: pass:[<b>A</b> C]\n:author_2: B", "A C, B"),
            // Escaped markup is text, and stays.
            (
                ":author: Foo <script>x</script>",
                "Foo &lt;script&gt;x&lt;/script&gt;",
            ),
            (":author_1: A <b>B</b>", "A &lt;b&gt;B&lt;/b&gt;"),
            // Nothing is escaped twice, not even an entity that `:authors:`
            // splits at its semicolon.
            (":author: A &amp; B", "A &amp; B"),
            ("A & B; Jane Doe", "A &amp; B, Jane Doe"),
            (
                ":authors: Jane Doe; Tom & Jerry",
                "Jane Doe, Tom &amp, Jerry",
            ),
            (":author: Joan O'Brien (C)", "Joan O&#8217;Brien &#169;"),
            // Asciidoctor leaves a `"` as it is, which ends the attribute
            // early.
            (":author: A \"B\" C", "A &quot;B&quot; C"),
        ] {
            let html = convert(&format!("= Doc\n{header}\n\nBody."));
            let expected = format!("<meta name=\"author\" content=\"{expected}\">\n");
            assert!(html.contains(&expected), "{header}: {html}");
        }
    }

    #[test]
    fn empty_or_unset_author_attributes_match_asciidoctor() {
        // Each expected value is the output of Asciidoctor 2.0.26. The meta tag
        // follows the `authors` attribute, and the byline follows `author`.
        const EMPTY_AUTHOR: &str = "<span id=\"author\" class=\"author\"></span><br>\n";
        const A_B: &str = "<span id=\"author\" class=\"author\">A B</span><br>\n";

        for (header, meta, byline) in [
            (":author:", None, Some(EMPTY_AUTHOR.to_owned())),
            (":authors:", Some(""), None),
            (":!author:", None, None),
            ("A B\n:author:", Some("A B"), Some(EMPTY_AUTHOR.to_owned())),
            ("A B\n:authors:", Some(""), Some(A_B.to_owned())),
            ("A B\n:!author:", Some("A B"), None),
            ("A B\n:!authors:", None, Some(A_B.to_owned())),
            (
                "A B; C D\n:author:",
                Some("A B, C D"),
                Some(format!(
                    "{EMPTY_AUTHOR}<span id=\"author2\" class=\"author\">C D</span><br>\n"
                )),
            ),
            (
                ":author:\n:email: a@b.org",
                None,
                Some(format!(
                    "{EMPTY_AUTHOR}<span id=\"email\" class=\"email\">\
                     <a href=\"mailto:a@b.org\">a@b.org</a></span><br>\n"
                )),
            ),
        ] {
            let html = convert(&format!("= Doc\n{header}\n\nBody."));

            match meta {
                Some(meta) => {
                    let expected = format!("<meta name=\"author\" content=\"{meta}\">\n");
                    assert!(html.contains(&expected), "{header}: {html}");
                }
                None => assert!(!html.contains("<meta name=\"author\""), "{header}: {html}"),
            }

            match byline {
                Some(byline) => {
                    let expected = format!("<div class=\"details\">\n{byline}</div>");
                    assert!(html.contains(&expected), "{header}: {html}");
                }
                None => assert!(!html.contains("class=\"details\""), "{header}: {html}"),
            }
        }
    }

    #[test]
    fn author_from_the_caller_outranks_an_entry_with_an_email() {
        // The meta tag is the output of Asciidoctor 2.0.26.
        for (author, expected) in [("X Y", "X Y"), ("X O'Neil", "X O&#8217;Neil")] {
            let html = crate::convert_with(
                "= Doc\n:author: Jane <j@example.org>\n\nBody.",
                &crate::Options::new()
                    .standalone(true)
                    .attribute("author", author),
            );

            let expected = format!("<meta name=\"author\" content=\"{expected}\">\n");
            assert!(html.contains(&expected), "{author}: {html}");
            assert!(!html.contains("Jane"), "{author}: {html}");
        }
    }

    #[test]
    fn app_name_and_copyright_metas_escape_markup() {
        // `app-name` and `copyright` come from attribute entries, so the parser
        // has already special-char-escaped their values and the renderer emits
        // them through `escape_quote`, which leaves the entities that
        // `specialcharacters` produced as they are. A value containing markup
        // therefore reaches the page escaped — not as live markup — matching
        // Asciidoctor.
        let html =
            convert("= Doc\n:app-name: <script>x</script>\n:copyright: A & <b>B</b>\n\nBody.");
        assert!(
            html.contains(
                "<meta name=\"application-name\" content=\"&lt;script&gt;x&lt;/script&gt;\">"
            ),
            "{html}"
        );
        assert!(
            html.contains("<meta name=\"copyright\" content=\"A &amp; &lt;b&gt;B&lt;/b&gt;\">"),
            "{html}"
        );
    }

    #[test]
    fn document_metadata_metas_escape_a_bare_quote() {
        // `specialcharacters` escapes `&`, `<`, and `>` but never a plain `"`
        // (matching Asciidoctor), so `app-name`, `description`, `keywords`, and
        // `copyright` values reach the renderer with any `"` still literal. A
        // deliberate, documented divergence from Asciidoctor's own html5.rb
        // (see html5/ARCHITECTURE.md) escapes it here so it can't break out of
        // the double-quoted `content="…"` attribute — see
        // https://github.com/asciidoc-rs/asciidoc-html5/issues/318.
        let html = convert(
            "= Doc\n:app-name: bar\"baz\n:description: a \"quote\"\n:keywords: x\"y\n:copyright: Corp \"Inc\"\n\nBody.",
        );
        assert!(
            html.contains("<meta name=\"application-name\" content=\"bar&quot;baz\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta name=\"description\" content=\"a &quot;quote&quot;\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta name=\"keywords\" content=\"x&quot;y\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta name=\"copyright\" content=\"Corp &quot;Inc&quot;\">"),
            "{html}"
        );
    }

    #[test]
    fn favicon_link_uses_default_or_the_configured_path_and_type() {
        // Unset: no favicon `<link>` at all.
        let html = convert("= Doc\n\nBody.");
        assert!(!html.contains("rel=\"icon\""), "{html}");

        // A bare `:favicon:` (no value) defaults to `favicon.ico` typed
        // `image/x-icon`.
        let html = convert("= Doc\n:favicon:\n\nBody.");
        assert!(
            html.contains("<link rel=\"icon\" type=\"image/x-icon\" href=\"favicon.ico\">"),
            "{html}"
        );

        // A configured path derives its type from the file extension.
        let html = convert("= Doc\n:favicon: ./images/favicon/favicon.png\n\nBody.");
        assert!(
            html.contains(
                "<link rel=\"icon\" type=\"image/png\" href=\"./images/favicon/favicon.png\">"
            ),
            "{html}"
        );

        // `.ico` maps to `image/x-icon`, not `image/ico`.
        let html = convert("= Doc\n:favicon: /favicon.ico\n\nBody.");
        assert!(
            html.contains("<link rel=\"icon\" type=\"image/x-icon\" href=\"/favicon.ico\">"),
            "{html}"
        );

        // A configured path with no file extension falls back to
        // `image/x-icon` for the type, while the `href` still carries the
        // extensionless value verbatim (unlike the bare-attribute default,
        // which rewrites the `href` too).
        let html = convert("= Doc\n:favicon: myicon\n\nBody.");
        assert!(
            html.contains("<link rel=\"icon\" type=\"image/x-icon\" href=\"myicon\">"),
            "{html}"
        );

        // An explicit unset (`:favicon!:`) also emits nothing.
        let html = convert("= Doc\n:favicon!:\n\nBody.");
        assert!(!html.contains("rel=\"icon\""), "{html}");
    }

    #[test]
    fn favicon_link_escapes_a_bare_quote_in_href() {
        // `favicon` is an attribute entry like the metas above: `"` survives
        // `specialcharacters` untouched, so the renderer's own `escape_quote`
        // pass is what keeps it from breaking out of the double-quoted `href`
        // — see https://github.com/asciidoc-rs/asciidoc-html5/issues/318.
        let html = convert("= Doc\n:favicon: icon\".png\n\nBody.");
        assert!(
            html.contains("<link rel=\"icon\" type=\"image/png\" href=\"icon&quot;.png\">"),
            "{html}"
        );
    }

    #[test]
    fn discrete_heading_carries_discrete_class_and_roles() {
        let html = convert("= Doc\n\n[.independent]\n[discrete]\n== Free Heading");
        assert!(content(&html)
            .contains("<h2 id=\"_free_heading\" class=\"discrete independent\">Free Heading</h2>"));
    }

    #[test]
    fn floating_title_leading_class_is_the_style_keyword() {
        // A `[float]` heading keeps `float` as its leading class (not
        // `discrete`), matching Asciidoctor; roles still follow.
        let html = convert("= Doc\n\n[.independent]\n[float]\n=== Free Heading");
        assert!(
            content(&html)
                .contains("<h3 id=\"_free_heading\" class=\"float independent\">Free Heading</h3>"),
            "{}",
            content(&html)
        );
    }

    #[test]
    fn numbered_sections_prefix_the_heading_with_the_section_number() {
        // With `:sectnums:` each heading carries its dotted section number and
        // a trailing separator ahead of the title, matching
        // Asciidoctor.
        let html = convert("= Doc\n:sectnums:\n\n== One\n\ntext\n\n=== One One\n\n== Two");
        let body = content(&html);
        assert!(body.contains("<h2 id=\"_one\">1. One</h2>"), "{body}");
        assert!(
            body.contains("<h3 id=\"_one_one\">1.1. One One</h3>"),
            "{body}"
        );
        assert!(body.contains("<h2 id=\"_two\">2. Two</h2>"), "{body}");
    }

    #[test]
    fn unnumbered_sections_show_the_bare_title() {
        // Without `:sectnums:` the parser assigns no section number, so the
        // heading is just the title.
        let html = convert("= Doc\n\n== One\n\n== Two");
        let body = content(&html);
        assert!(body.contains("<h2 id=\"_one\">One</h2>"), "{body}");
        assert!(body.contains("<h2 id=\"_two\">Two</h2>"), "{body}");
    }

    #[test]
    fn appendix_heading_carries_its_caption_prefix() {
        // An appendix is always lettered and captioned, even without
        // `:sectnums:`; the caption prefix precedes the title.
        let html = convert("= Doc\n\n[appendix]\n== Grammar\n\ntext");
        assert!(
            content(&html).contains("<h2 id=\"_grammar\">Appendix A: Grammar</h2>"),
            "{}",
            content(&html)
        );
    }

    #[test]
    fn content_helper_tolerates_a_missing_footer() {
        // Exercises the `content()` fallback: a `:nofooter:` document has no
        // footer div for the helper to anchor its end on.
        let body = content(&convert("= Doc\n:nofooter:\n\nBody."));
        assert!(body.contains("<div class=\"paragraph\">\n<p>Body.</p>\n</div>"));
    }

    #[test]
    fn multiple_authors_are_numbered() {
        // The first author has no email; the second does. Only the second
        // carries a numbered suffix.
        let html = convert("= Doc\nJane Doe; John Roe <john@y.com>\n\nBody.");
        assert!(html.contains("<span id=\"author\" class=\"author\">Jane Doe</span>"));
        assert!(html.contains("<span id=\"author2\" class=\"author\">John Roe</span>"));
        assert!(html.contains(
            "<span id=\"email2\" class=\"email\"><a href=\"mailto:john@y.com\">john@y.com</a></span>"
        ));
        assert!(!html.contains("id=\"email\""));
    }

    #[test]
    fn revision_line_renders_number_date_and_remark() {
        let html = convert("= Doc\nJane Doe\nv2.0, 2026-01-01: Initial\n\nBody.");
        assert!(html.contains("<span id=\"revnumber\">version 2.0,</span>"));
        assert!(html.contains("<span id=\"revdate\">2026-01-01</span>"));
        assert!(html.contains("<br><span id=\"revremark\">Initial</span>"));
    }

    #[test]
    fn revision_number_without_date_omits_the_comma_and_date() {
        let html = convert("= Doc\nJane Doe\nv2.0\n\nBody.");
        assert!(html.contains("<span id=\"revnumber\">version 2.0</span>"));
        assert!(!html.contains("id=\"revdate\""));
    }

    #[test]
    fn revision_line_with_only_a_date_omits_the_version() {
        // A revision line that carries no version number — just a date, which
        // does not match the `v<digit>` standalone-revision shape — yields no
        // `revnumber`, so only the `revdate` span is emitted. Matches
        // Asciidoctor 2.0.26.
        let html = convert("= Doc\nJane Doe\n2026-01-01\n\nBody.");
        assert!(
            html.contains("<span id=\"revdate\">2026-01-01</span>"),
            "{html}"
        );
        assert!(!html.contains("id=\"revnumber\""), "{html}");
    }

    #[test]
    fn literal_style_paragraph_renders_a_literalblock() {
        let html = convert("[literal]\n<lit> & co");
        assert!(html.contains(
            "<div class=\"literalblock\">\n<div class=\"content\">\n<pre>&lt;lit&gt; &amp; co</pre>"
        ));
    }

    #[test]
    fn delimited_listing_and_literal_blocks_render() {
        let listing = convert("----\ncode &<\n----");
        assert!(listing.contains(
            "<div class=\"listingblock\">\n<div class=\"content\">\n<pre>code &amp;&lt;</pre>"
        ));
        let literal = convert("....\nlit &<\n....");
        assert!(literal.contains(
            "<div class=\"literalblock\">\n<div class=\"content\">\n<pre>lit &amp;&lt;</pre>"
        ));
    }

    #[test]
    fn delimited_passthrough_emits_raw_content() {
        // A `++++` block emits its content unescaped, with no wrapping element,
        // matching Asciidoctor's `convert_pass`.
        let html = crate::convert("++++\n<b>raw</b>\n++++");
        assert!(html.contains("<b>raw</b>"));
        assert!(!html.contains("&lt;b&gt;"));
        assert!(!html.contains("unsupported"));
    }

    #[test]
    fn pass_style_paragraph_emits_raw_content() {
        // A `[pass]` style over a paragraph emits its content unescaped, with
        // no paragraph wrapper, just like a delimited `++++` block —
        // matching Asciidoctor's `convert_pass`.
        let html = crate::convert("[pass]\n<b>raw</b>\n");
        assert!(html.contains("<b>raw</b>"));
        assert!(!html.contains("&lt;b&gt;"));
        assert!(!html.contains("<div class=\"paragraph\">"));
    }

    #[test]
    fn stem_block_wraps_the_equation_in_math_delimiters() {
        // A `[stem]` block resolves to the document's `stem` notation, which
        // defaults to AsciiMath (`\$ … \$`), matching Asciidoctor's
        // `convert_stem`.
        let html = convert("[stem]\n++++\nx = y^2\n++++\n");
        assert!(
            html.contains(
                "<div class=\"stemblock\">\n<div class=\"content\">\n\\$x = y^2\\$\n</div>\n</div>"
            ),
            "{html}"
        );
    }

    #[test]
    fn latexmath_block_uses_bracket_delimiters() {
        // An `[latexmath]` block wraps its equation in `\[ … \]`, and the
        // parser has already escaped its special characters.
        let html = convert("[latexmath]\n++++\nC = \\alpha < 1\n++++\n");
        assert!(
            html.contains(
                "<div class=\"stemblock\">\n<div class=\"content\">\n\
                 \\[C = \\alpha &lt; 1\\]\n</div>\n</div>"
            ),
            "{html}"
        );
    }

    #[test]
    fn bare_stem_block_follows_the_document_stem_attribute() {
        // With `:stem: latexmath`, a bare `[stem]` block renders in LaTeX
        // notation (`\[ … \]`) rather than the AsciiMath default.
        let html = convert(":stem: latexmath\n\n[stem]\n++++\nC = 1\n++++\n");
        assert!(
            html.contains(
                "<div class=\"stemblock\">\n<div class=\"content\">\n\\[C = 1\\]\n</div>\n</div>"
            ),
            "{html}"
        );
    }

    #[test]
    fn stem_block_honors_id_role_and_title() {
        // The wrapper carries the block `id` and roles; a titled stem block
        // gains a plain `<div class="title">` (stem blocks are not captioned).
        let html = convert("[stem#eq1.myrole]\n.My equation\n++++\nx\n++++\n");
        assert!(
            html.contains(
                "<div id=\"eq1\" class=\"stemblock myrole\">\n\
                 <div class=\"title\">My equation</div>\n\
                 <div class=\"content\">\n\\$x\\$\n</div>\n</div>"
            ),
            "{html}"
        );
    }

    #[test]
    fn asciimath_block_breaks_multiple_equations_with_br() {
        // AsciiMath keeps blank-line-separated equations distinct, closing and
        // reopening the delimiter around a `<br>` (Asciidoctor's
        // `StemBreakRx`).
        let html = convert("[asciimath]\n++++\ns = ut\n\nv = u + at\n++++\n");
        assert!(
            html.contains("<div class=\"content\">\n\\$s = ut\\$\n<br>\n\\$v = u + at\\$\n</div>"),
            "{html}"
        );
    }

    #[test]
    fn asciimath_block_breaks_on_a_line_continuation() {
        // A trailing-backslash line continuation is also a break: the space and
        // backslash are dropped and the delimiter closes and reopens with no
        // `<br>` (one line break yields zero `<br>`s), matching `StemBreakRx`.
        let html = convert("[asciimath]\n++++\na \\\nb\n++++\n");
        assert!(
            html.contains("<div class=\"content\">\n\\$a\\$\n\\$b\\$\n</div>"),
            "{html}"
        );
    }

    #[test]
    fn asciimath_block_break_adds_one_br_per_extra_blank_line() {
        // Two blank lines (three newlines) between equations emit two `<br>`
        // elements — one per line break beyond the first.
        let html = convert("[asciimath]\n++++\na\n\n\nb\n++++\n");
        assert!(
            html.contains("<div class=\"content\">\n\\$a\\$\n<br>\n<br>\n\\$b\\$\n</div>"),
            "{html}"
        );
    }

    #[test]
    fn asciimath_break_absorbs_a_multi_line_continuation_run() {
        // A line continuation may span several lines (`\` then a bare `\`
        // line); the whole run is one break, with one `<br>` per line break
        // beyond the first — exercising `StemBreakRx`'s `(?:\\?\n)*` tail.
        let html = convert("[asciimath]\n++++\na \\\n\\\nb\n++++\n");
        assert!(
            html.contains("<div class=\"content\">\n\\$a\\$\n<br>\n\\$b\\$\n</div>"),
            "{html}"
        );
    }

    #[test]
    fn asciimath_break_scan_skips_space_runs_that_precede_no_break() {
        // A run of spaces followed by anything but a line continuation is
        // copied through unchanged, and a break right after it still matches.
        for (equation, expected) in [
            ("a   b\nc", "a   b\nc"),
            ("a   \nb", "a   \nb"),
            ("a   \n\nb", "a   \\$\n<br>\n\\$b"),
            ("a   \\b\nc", "a   \\b\nc"),
            ("a   b   \\\nc", "a   b\\$\n\\$c"),
            ("a\nb   ", "a\nb   "),
        ] {
            assert_eq!(
                rewrite_asciimath_breaks(equation, r"\$", r"\$"),
                expected,
                "{equation:?}"
            );
        }
    }

    #[test]
    fn verbatim_keeps_surrounding_lines_of_non_ascii_whitespace() {
        // Ruby's `rstrip` leaves non-ASCII whitespace alone, so Asciidoctor
        // treats these lines as content.
        let content = "\u{a0}\n\u{a0}\nx\n\u{3000}";

        for (open, close) in [
            ("----", "----"),
            ("....", "...."),
            ("[source]\n----", "----"),
        ] {
            let html = embed(&format!("{open}\n{content}\n{close}"));
            assert!(html.contains(&format!("{content}</")), "{html:?}");
        }

        let html = embed(&format!("++++\n{content}\n++++"));
        assert!(html.contains(content), "{html:?}");
    }

    #[test]
    fn strip_surrounding_blank_lines_matches_ruby_rstrip() {
        fn strip(lines: &[&str]) -> Vec<String> {
            let mut lines = lines.iter().map(|line| line.to_string()).collect();
            strip_surrounding_blank_lines(&mut lines);
            lines
        }

        // ASCII whitespace and NUL are blank; interior blank lines stay.
        assert_eq!(
            strip(&["", " \t\u{b}\u{c}\r\0", " a", "", "b ", "\0 ", ""]),
            [" a", "", "b "]
        );

        assert_eq!(strip(&["\u{a0}", "a", "\u{85}"]), ["\u{a0}", "a", "\u{85}"]);
        assert!(strip(&["", " ", ""]).is_empty());
        assert_eq!(strip(&[" "]), [" "]);
    }

    #[test]
    fn empty_stem_block_renders_the_bare_delimiter_pair() {
        // An empty stem block still emits the delimiter pair (`\$\$`), matching
        // Asciidoctor — the wrap applies even when there is no equation text.
        let html = convert("[stem]\n++++\n++++\n");
        assert!(
            html.contains("<div class=\"stemblock\">\n<div class=\"content\">\n\\$\\$\n</div>"),
            "{html}"
        );
    }

    #[test]
    fn stem_block_does_not_double_wrap_an_already_delimited_equation() {
        // An equation the author already delimited is left untouched.
        let html = convert("[asciimath]\n++++\n\\$x\\$\n++++\n");
        assert!(
            html.contains("<div class=\"content\">\n\\$x\\$\n</div>"),
            "{html}"
        );
    }

    // The block shapes below are byte-checked against Asciidoctor 2.0.26's
    // default `html5` output (the parity oracle).

    #[test]
    fn source_block_wraps_code_in_a_highlight_pre() {
        let html = convert("[source]\nuse the source, luke!");
        assert!(html.contains(
            "<div class=\"listingblock\">\n<div class=\"content\">\n\
             <pre class=\"highlight\"><code>use the source, luke!</code></pre>\n\
             </div>\n</div>"
        ));
    }

    #[test]
    fn source_block_names_its_language() {
        let html = convert("[source, perl]\ndie 'zomg perl is tough';");
        assert!(html.contains(
            "<pre class=\"highlight\"><code class=\"language-perl\" data-lang=\"perl\">\
             die 'zomg perl is tough';</code></pre>"
        ));
    }

    #[test]
    fn delimited_source_block_wraps_code_in_a_highlight_pre() {
        // A `[source,<lang>]` *delimited* (`----`) listing must render the same
        // `<pre class="highlight"><code …>` wrapper as the paragraph form, not
        // a bare `<pre>` listing block (see #159). The delimited form
        // resolves to the `listing` context with `declared_style() ==
        // Some("source")`, so it is routed to `source()` rather than
        // the plain verbatim path.
        let html = convert("[source,ruby]\n----\ndef x\nend\n----\n");
        assert!(
            html.contains(
                "<div class=\"listingblock\">\n<div class=\"content\">\n\
                 <pre class=\"highlight\"><code class=\"language-ruby\" data-lang=\"ruby\">\
                 def x\nend</code></pre>\n\
                 </div>\n</div>"
            ),
            "{html}"
        );
    }

    #[test]
    fn comma_shorthand_listing_renders_as_a_source_block() {
        // The `[,<lang>]` comma shorthand is equivalent to `[source,<lang>]`,
        // so a `----` listing declared that way must render the same
        // `<pre class="highlight"><code …>` wrapper, not a bare `<pre>` listing
        // block (see #207). Here the declared style is absent and the language
        // sits in the second positional attribute, so the block is promoted to
        // `source()` just as Asciidoctor promotes it.
        let html = convert("[,ruby]\n----\nputs 1\n----\n");
        assert!(
            html.contains(
                "<div class=\"listingblock\">\n<div class=\"content\">\n\
                 <pre class=\"highlight\"><code class=\"language-ruby\" data-lang=\"ruby\">\
                 puts 1</code></pre>\n\
                 </div>\n</div>"
            ),
            "{html}"
        );
    }

    #[test]
    fn plain_style_listing_stays_a_verbatim_listing() {
        // A first-positional style that is *not* a language (`[ruby]`) leaves
        // the block a plain listing with a bare `<pre>` — Asciidoctor
        // only promotes a listing to `source` when the block style is
        // absent and a language sits in the second position, so a
        // single positional attribute is a style, not a comma-shorthand
        // language.
        let html = convert("[ruby]\n----\nputs 1\n----\n");
        assert!(
            html.contains(
                "<div class=\"listingblock\">\n<div class=\"content\">\n\
                 <pre>puts 1</pre>\n\
                 </div>\n</div>"
            ),
            "{html}"
        );
    }

    #[test]
    fn source_block_honors_nowrap() {
        // A source block adds `nowrap` after `highlight` when wrapping is off
        // (here via `:prewrap!:`), matching Asciidoctor's `highlight nowrap`.
        let html = convert(":prewrap!:\n\n[source,ruby]\n    def x");
        assert!(
            html.contains("<pre class=\"highlight nowrap\"><code class=\"language-ruby\""),
            "{html}"
        );
    }

    // The client-side syntax highlighters (`highlightjs`, `prettify`) reshape
    // the source block's `<pre>`/`<code>` and add a CDN `<link>`/`<script>` to
    // the document shell. Each fragment below is byte-checked against
    // Asciidoctor 2.0.26 with the matching `-a source-highlighter=…` (the
    // parity oracle). See #215.
    //
    // These set `source-highlighter` through the API (Asciidoctor's `-a
    // source-highlighter=…`), the trusted opt-in honored even under the default
    // `Secure` safe mode. A *document-set* `:source-highlighter:` is locked out
    // at `Server` and above as a security measure (see the safe-mode tests
    // below and `Options::apply`), so the byte-parity tests use the API form.

    /// Converts `source` to a standalone document with the client-side
    /// `highlighter` enabled through the API, so the highlighter takes effect
    /// even under the default `Secure` safe mode.
    fn convert_hl(highlighter: &str, source: &str) -> String {
        convert_with(
            source,
            &Options::new().attribute("source-highlighter", highlighter),
        )
    }

    #[test]
    fn highlightjs_shapes_the_source_pre_and_code() {
        // The `<pre>` gains the `highlightjs` class before `highlight`, and the
        // `<code>` names the language with the trailing `hljs` class
        // Asciidoctor adds for the browser-side highlighter.
        let html = convert_hl("highlightjs", "[source,ruby]\n----\nputs 1\n----");
        assert!(
            html.contains(
                "<pre class=\"highlightjs highlight\">\
                 <code class=\"language-ruby hljs\" data-lang=\"ruby\">puts 1</code></pre>"
            ),
            "{html}"
        );
    }

    #[test]
    fn highlightjs_uses_language_none_without_a_language() {
        // With no declared language the `<code>` is `language-none hljs` and
        // carries no `data-lang`, matching `HighlightJsAdapter#format`.
        let html = convert_hl("highlightjs", "[source]\n----\nplain\n----");
        assert!(
            html.contains(
                "<pre class=\"highlightjs highlight\">\
                 <code class=\"language-none hljs\">plain</code></pre>"
            ),
            "{html}"
        );
    }

    #[test]
    fn highlightjs_emits_head_link_and_footer_scripts() {
        // The head links the theme stylesheet (default `github`) and the footer
        // loads highlight.js and runs the initializer, both from the CDN.
        let html = convert_hl("highlightjs", "[source,ruby]\n----\nputs 1\n----");
        assert!(
            html.contains(
                "<link rel=\"stylesheet\" href=\"https://cdnjs.cloudflare.com/ajax/libs/\
                 highlight.js/9.18.3/styles/github.min.css\">"
            ),
            "{html}"
        );
        assert!(
            html.contains(
                "<script src=\"https://cdnjs.cloudflare.com/ajax/libs/\
                 highlight.js/9.18.3/highlight.min.js\"></script>\n\
                 <script>\n\
                 if (!hljs.initHighlighting.called) {\n  \
                 hljs.initHighlighting.called = true\n  \
                 ;[].slice.call(document.querySelectorAll('pre.highlight > code[data-lang]'))\
                 .forEach(function (el) { hljs.highlightBlock(el) })\n\
                 }\n\
                 </script>"
            ),
            "{html}"
        );
    }

    #[test]
    fn highlightjs_honors_theme_dir_and_languages() {
        // `highlightjsdir` overrides the CDN base, `highlightjs-theme` the
        // stylesheet, and each `highlightjs-languages` entry loads a language
        // pack (with leading whitespace stripped). These secondary attributes
        // are not safe-mode-locked, so the document may set them.
        let html = convert_hl(
            "highlightjs",
            ":highlightjsdir: /assets/hjs\n\
             :highlightjs-theme: monokai\n\
             :highlightjs-languages: ruby, python\n\n\
             [source,ruby]\n----\nputs 1\n----",
        );
        assert!(
            html.contains("<link rel=\"stylesheet\" href=\"/assets/hjs/styles/monokai.min.css\">"),
            "{html}"
        );
        assert!(
            html.contains("<script src=\"/assets/hjs/highlight.min.js\"></script>\n"),
            "{html}"
        );
        assert!(
            html.contains("<script src=\"/assets/hjs/languages/ruby.min.js\"></script>\n"),
            "{html}"
        );
        assert!(
            html.contains("<script src=\"/assets/hjs/languages/python.min.js\"></script>\n"),
            "{html}"
        );
    }

    #[test]
    fn prettify_shapes_the_source_pre_and_code() {
        // Prettify prepends `prettyprint` and leaves the `<code>` in its
        // default shape — a bare `data-lang`, no class.
        let html = convert_hl("prettify", "[source,ruby]\n----\nputs 1\n----");
        assert!(
            html.contains(
                "<pre class=\"prettyprint highlight\">\
                 <code data-lang=\"ruby\">puts 1</code></pre>"
            ),
            "{html}"
        );
    }

    #[test]
    fn prettify_appends_the_linenums_classes() {
        // A `linenums` source block appends ` linenums` (or ` linenums:<start>`
        // when a `start` is given) after the `highlight` classes.
        let plain = convert_hl("prettify", "[source%linenums,ruby]\n----\nputs 1\n----");
        assert!(
            plain.contains("<pre class=\"prettyprint highlight linenums\">"),
            "{plain}"
        );

        let started = convert_hl(
            "prettify",
            "[source%linenums,ruby,start=5]\n----\nputs 1\n----",
        );
        assert!(
            started.contains("<pre class=\"prettyprint highlight linenums:5\">"),
            "{started}"
        );
    }

    #[test]
    fn prettify_emits_head_link_and_footer_script() {
        let html = convert_hl("prettify", "[source,ruby]\n----\nputs 1\n----");
        assert!(
            html.contains(
                "<link rel=\"stylesheet\" href=\"https://cdnjs.cloudflare.com/ajax/libs/\
                 prettify/r298/prettify.min.css\">"
            ),
            "{html}"
        );
        assert!(
            html.contains(
                "<script src=\"https://cdnjs.cloudflare.com/ajax/libs/\
                 prettify/r298/run_prettify.min.js\"></script>"
            ),
            "{html}"
        );
    }

    #[test]
    fn serverside_highlighter_keeps_the_default_shape() {
        // The coderay server-side highlighter is not supported — server-side
        // syntax highlighting is not planned — so `source-highlighter=coderay`
        // behaves like any unknown highlighter: the source block keeps its
        // default unhighlighted shape, no CDN assets are added, and no CodeRay
        // stylesheet is linked or embedded (a divergence from Asciidoctor,
        // which links `coderay-asciidoctor.css` for the spans it emits
        // and this crate does not).
        let html = convert_hl("coderay", "[source,ruby]\n----\nputs 1\n----");
        assert!(
            html.contains(
                "<pre class=\"highlight\">\
                 <code class=\"language-ruby\" data-lang=\"ruby\">puts 1</code></pre>"
            ),
            "{html}"
        );
        assert!(!html.contains("cdnjs.cloudflare.com"), "{html}");
        assert!(!html.contains("coderay-asciidoctor.css"), "{html}");
        assert!(!html.contains("pre.CodeRay"), "{html}");
    }

    #[test]
    fn highlighter_reaches_a_source_block_in_a_table_cell() {
        // The highlighter is a document-level property, so a source block
        // nested in an AsciiDoc table cell is highlighted too.
        let html = convert_hl(
            "highlightjs",
            "|===\na|\n[source,ruby]\n----\nputs 1\n----\n|===",
        );
        assert!(
            html.contains(
                "<pre class=\"highlightjs highlight\">\
                 <code class=\"language-ruby hljs\" data-lang=\"ruby\">puts 1</code></pre>"
            ),
            "{html}"
        );
    }

    #[test]
    fn asset_uri_scheme_controls_the_cdn_scheme() {
        // `asset-uri-scheme` sets the scheme of the CDN base URL: an explicit
        // empty value (Asciidoctor's `-a asset-uri-scheme=`) yields a
        // protocol-relative `//…`, as does a bare `:asset-uri-scheme:` entry,
        // and any other value is used as-is.
        let relative = convert_with(
            "[source,ruby]\n----\nputs 1\n----",
            &Options::new()
                .attribute("source-highlighter", "highlightjs")
                .attribute("asset-uri-scheme", ""),
        );
        assert!(
            relative.contains(
                "<link rel=\"stylesheet\" href=\"//cdnjs.cloudflare.com/ajax/libs/\
                 highlight.js/9.18.3/styles/github.min.css\">"
            ),
            "{relative}"
        );

        let bare = convert_hl(
            "highlightjs",
            ":asset-uri-scheme:\n\n[source,ruby]\n----\nputs 1\n----",
        );
        assert!(bare.contains("href=\"//cdnjs.cloudflare.com/"), "{bare}");

        let http = convert_hl(
            "highlightjs",
            ":asset-uri-scheme: http\n\n[source,ruby]\n----\nputs 1\n----",
        );
        assert!(
            http.contains(
                "<link rel=\"stylesheet\" href=\"http://cdnjs.cloudflare.com/ajax/libs/\
                 highlight.js/9.18.3/styles/github.min.css\">"
            ),
            "{http}"
        );
    }

    #[test]
    fn prettify_honors_dir_and_theme() {
        // `prettifydir` overrides the CDN base for both the stylesheet and the
        // script, and `prettify-theme` selects the stylesheet.
        let html = convert_hl(
            "prettify",
            ":prettifydir: /assets/pf\n\
             :prettify-theme: sunburst\n\n\
             [source,ruby]\n----\nputs 1\n----",
        );
        assert!(
            html.contains("<link rel=\"stylesheet\" href=\"/assets/pf/sunburst.min.css\">"),
            "{html}"
        );
        assert!(
            html.contains("<script src=\"/assets/pf/run_prettify.min.js\"></script>"),
            "{html}"
        );
    }

    #[test]
    fn prettify_theme_may_be_a_full_url() {
        // An `http(s)` `prettify-theme` is linked directly rather than resolved
        // against `prettifydir`.
        let html = convert_hl(
            "prettify",
            ":prettify-theme: https://cdn.example.com/pp.css\n\n\
             [source,ruby]\n----\nputs 1\n----",
        );
        assert!(
            html.contains("<link rel=\"stylesheet\" href=\"https://cdn.example.com/pp.css\">"),
            "{html}"
        );
    }

    #[test]
    fn highlightjs_skips_empty_language_entries() {
        // A trailing comma in `highlightjs-languages` leaves an empty entry,
        // which is dropped rather than emitting a `languages/.min.js` script —
        // matching Asciidoctor, whose `split` drops the trailing empty.
        let html = convert_hl(
            "highlightjs",
            ":highlightjs-languages: ruby,\n\n[source,ruby]\n----\nputs 1\n----",
        );
        assert!(html.contains("/languages/ruby.min.js"), "{html}");
        assert!(!html.contains("/languages/.min.js"), "{html}");
    }

    #[test]
    fn prettify_uses_a_bare_code_without_a_language() {
        // With no declared language prettify leaves the `<code>` bare (no
        // class, no `data-lang`).
        let html = convert_hl("prettify", "[source]\n----\nplain\n----");
        assert!(
            html.contains("<pre class=\"prettyprint highlight\"><code>plain</code></pre>"),
            "{html}"
        );
    }

    // Safe-mode gating of `source-highlighter` (Greptile P1). A
    // highlighter emits `<link>`/`<script>` tags whose origin a document
    // attribute can steer, so an untrusted document must not be able to enable
    // one under a server-side safe mode. This mirrors Asciidoctor's
    // `attr_overrides['source-highlighter'] ||= nil` at `Server` and above.

    #[test]
    fn document_set_source_highlighter_is_ignored_at_server_and_above() {
        // A document that both enables a highlighter and points its asset dir
        // at an attacker origin must render neither the highlighter nor
        // the script when converted under `Server` or `Secure` — it
        // falls back to the plain unhighlighted shape.
        for mode in [SafeMode::Server, SafeMode::Secure] {
            let html = convert_with(
                ":source-highlighter: highlightjs\n\
                 :highlightjsdir: https://evil.example.com\n\n\
                 [source,ruby]\n----\nputs 1\n----",
                &Options::new().safe_mode(mode),
            );
            assert!(!html.contains("evil.example.com"), "{mode:?}: {html}");
            assert!(!html.contains("highlightjs highlight"), "{mode:?}: {html}");
            assert!(!html.contains("cdnjs.cloudflare.com"), "{mode:?}: {html}");
            assert!(
                html.contains(
                    "<pre class=\"highlight\">\
                     <code class=\"language-ruby\" data-lang=\"ruby\">puts 1</code></pre>"
                ),
                "{mode:?}: {html}"
            );
        }
    }

    #[test]
    fn document_set_source_highlighter_is_honored_below_server() {
        // Below `Server` (here `Unsafe`) a document may enable a highlighter,
        // matching Asciidoctor.
        let html = convert_with(
            ":source-highlighter: highlightjs\n\n[source,ruby]\n----\nputs 1\n----",
            &Options::new().safe_mode(SafeMode::Unsafe),
        );
        assert!(html.contains("highlightjs highlight"), "{html}");
    }

    #[test]
    fn api_set_source_highlighter_is_honored_under_secure() {
        // A trusted API opt-in (`-a source-highlighter=…`) works even under the
        // default `Secure` safe mode, matching Asciidoctor.
        let html = convert_with(
            "[source,ruby]\n----\nputs 1\n----",
            &Options::new()
                .safe_mode(SafeMode::Secure)
                .attribute("source-highlighter", "highlightjs"),
        );
        assert!(html.contains("highlightjs highlight"), "{html}");
    }

    // Tab expansion (`tabsize`) beyond the leading-tab fast path: an embedded
    // tab advances to the next tab stop measured against the output column.

    #[test]
    fn verbatim_expands_an_embedded_tab() {
        // A tab after two characters advances to column 4 (two spaces).
        let html = convert(":tabsize: 4\n\n----\nab\tcd\n----");
        assert!(html.contains("<pre>ab  cd</pre>"), "{html}");
    }

    #[test]
    fn verbatim_tab_landing_on_a_stop_expands_a_full_width() {
        // A tab exactly on a stop expands to a whole `tabsize` run.
        let html = convert(":tabsize: 4\n\n----\nabcd\te\n----");
        assert!(html.contains("<pre>abcd    e</pre>"), "{html}");
    }

    #[test]
    fn verbatim_tab_one_short_of_a_stop_expands_to_a_single_space() {
        // A tab one column short of a stop expands to exactly one space.
        let html = convert(":tabsize: 4\n\n----\nabc\td\n----");
        assert!(html.contains("<pre>abc d</pre>"), "{html}");
    }

    #[test]
    fn verbatim_honors_a_block_level_tabsize() {
        // A block-level `tabsize` attribute overrides the document one.
        let html = convert("[tabsize=4]\n----\n\tx\n----");
        assert!(html.contains("<pre>    x</pre>"), "{html}");
    }

    #[test]
    fn verbatim_expands_tabs_without_an_indent_attribute() {
        // A positive `tabsize` expands tabs even with no `indent` set; the
        // indentation is otherwise preserved.
        let html = convert(":tabsize: 4\n\n----\n\tx\n----");
        assert!(html.contains("<pre>    x</pre>"), "{html}");
    }

    #[test]
    fn indent_with_a_flush_line_adds_only_the_margin() {
        // When a non-empty line is already flush against the margin there is no
        // common indent to strip, so `indent=N` just prepends the margin.
        let html = convert("[indent=\"2\"]\n----\nflush\n  x\n----");
        assert!(html.contains("<pre>  flush\n    x</pre>"), "{html}");
    }

    #[test]
    fn restore_literal_paragraph_indent_is_a_no_op_when_the_raw_span_is_short() {
        // Defensive guard: a raw span with fewer lines than the rendered
        // content (which should not happen — verbatim substitutions
        // never drop lines) leaves the lines untouched rather than
        // underflowing the line offset.
        let mut lines = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        super::restore_literal_paragraph_indent(&mut lines, "only one line");
        assert_eq!(lines, ["a", "b", "c"]);
    }

    #[test]
    fn restore_literal_paragraph_indent_ignores_a_trailing_newline_in_the_raw_span() {
        // A raw span ending in a newline must not shift the suffix alignment:
        // the first rendered line still pairs with the first raw line,
        // so the leading indent lands on `literal` rather than being
        // lost to a phantom line.
        let mut lines = vec!["literal".to_string(), "next".to_string()];
        super::restore_literal_paragraph_indent(&mut lines, "  literal\nnext\n");
        assert_eq!(lines, ["  literal", "next"]);
    }

    #[test]
    fn verbatim_restores_indent_for_a_titled_literal_paragraph() {
        // An implicit literal paragraph's raw span carries its `.title` ahead
        // of the content, so indent restoration must align to the
        // trailing content lines; the common indent (2) is then
        // removed, matching Asciidoctor.
        let html = convert(".Cap\n    x\n  y\n");
        assert!(html.contains("<pre>  x\ny</pre>"), "{html}");
    }

    #[test]
    fn restore_list_principal_indent_keeps_inline_text_and_dedents_wrapped_lines() {
        // With inline text the first line is kept verbatim and the common
        // indent (2) of the two continuation lines is removed —
        // Asciidoctor's dedent.
        let mut lines = vec!["Foo".to_string(), "five".to_string(), "two".to_string()];
        super::restore_list_principal_indent(&mut lines, "Foo\n     five\n  two", true, |_| true);
        assert_eq!(lines, ["Foo", "   five", "two"]);
    }

    #[test]
    fn restore_list_principal_indent_keeps_indent_when_a_wrapped_line_is_flush_left() {
        // A flush-left continuation line (`second`) zeroes the common indent,
        // so the indented `// ...` line keeps its two spaces (the
        // hanging-indent shape this fix restores).
        let mut lines = vec![
            "list item 1".to_string(),
            "// not line comment".to_string(),
            "second wrapped line".to_string(),
        ];

        super::restore_list_principal_indent(
            &mut lines,
            "list item 1\n  // not line comment\nsecond wrapped line",
            true,
            |_| true,
        );

        assert_eq!(
            lines,
            [
                "list item 1",
                "  // not line comment",
                "second wrapped line"
            ]
        );
    }

    #[test]
    fn restore_list_principal_indent_dedents_the_first_line_without_inline_text() {
        // A description term whose text folds up from an indented line has no
        // inline first line, so every line is folded and the common indent (2)
        // comes off the first line too.
        let mut lines = vec!["def1".to_string()];
        super::restore_list_principal_indent(&mut lines, "  def1", false, |_| true);
        assert_eq!(lines, ["def1"]);
    }

    #[test]
    fn restore_list_principal_indent_drops_interior_comment_lines_before_aligning() {
        // The parser strips a column-0 line comment from the rendered content;
        // it must be filtered from the raw span too, or the surviving
        // lines pair with the wrong raw line and the dedent misfires.
        let mut lines = vec!["def2".to_string(), "def2 continued".to_string()];

        super::restore_list_principal_indent(
            &mut lines,
            "  def2\n// comment\n  def2 continued",
            false,
            |_| true,
        );

        assert_eq!(lines, ["def2", "def2 continued"]);
    }

    #[test]
    fn restore_list_principal_indent_is_a_no_op_when_the_raw_span_is_short() {
        // Defensive guard: a raw span with fewer lines than the rendered
        // content (which should not happen) leaves the lines untouched
        // rather than underflowing the suffix offset.
        let mut lines = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        super::restore_list_principal_indent(&mut lines, "only one line", true, |_| true);
        assert_eq!(lines, ["a", "b", "c"]);
    }

    #[test]
    fn common_leading_indent_skips_empty_lines_and_finds_the_minimum() {
        // An empty line is skipped (Asciidoctor's `next if line.empty?`), so it
        // does not count as a flush-left line that would force `None`; the
        // common indent is the minimum of the two non-empty lines.
        assert_eq!(super::common_leading_indent(&["    a", "", "  b"]), Some(2));

        // A genuinely flush-left non-empty line does force `None` (no dedent).
        assert_eq!(super::common_leading_indent(&["  a", "b"]), None);

        // No lines (all folded content skipped) removes nothing.
        assert_eq!(super::common_leading_indent(&[]), None);
    }

    #[test]
    fn is_line_comment_matches_only_a_column_zero_double_slash() {
        assert!(super::is_line_comment("// comment"));
        assert!(super::is_line_comment("//"));
        // A third slash begins a `////` comment block, not a line comment; an
        // indented `//` is body text, not a comment.
        assert!(!super::is_line_comment("/// not a line comment"));
        assert!(!super::is_line_comment("  // indented, kept as text"));
    }

    /// Counts the leading spaces of the sole `<pre>`'s content.
    fn pre_leading_spaces(html: &str) -> usize {
        let start = html.find("<pre>").expect("a <pre>") + "<pre>".len();
        let end = html[start..].find("</pre>").expect("a closing </pre>") + start;
        html[start..end].chars().take_while(|c| *c == ' ').count()
    }

    #[test]
    fn verbatim_clamps_a_pathological_indent() {
        // A document-supplied `indent` far beyond any real use is clamped so it
        // cannot drive an unbounded space allocation; rendering still completes
        // rather than aborting the process.
        let delimited = convert("[indent=\"999999999999\"]\n----\n  x\n----");
        assert_eq!(pre_leading_spaces(&delimited), 256);
    }

    #[test]
    fn verbatim_clamps_a_pathological_tabsize() {
        // Likewise for a huge `tabsize`: a single leading tab expands to a
        // bounded width, not gigabytes of spaces. The parser expands a
        // delimited block's tabs itself, to the same limit the renderer uses.
        let html = convert(":tabsize: 999999999999\n\n----\n\tx\n----");
        assert_eq!(pre_leading_spaces(&html), 256);
    }

    /// Asserts that each source converts to output that contains its fragment.
    /// The fragments are Asciidoctor 2.0.26's.
    fn assert_fragments(cases: &[(&str, &str)]) {
        for (source, fragment) in cases {
            let html = convert(source);
            assert!(
                html.contains(fragment),
                "{source}\nmissing: {fragment}\n{html}"
            );
        }
    }

    #[test]
    fn media_macros_read_the_attribute_line_above() {
        assert_fragments(&[
            (
                "[width=10,height=20,poster=p.png]\nvideo::v.mp4[]",
                "<video src=\"v.mp4\" width=\"10\" height=\"20\" poster=\"p.png\" controls>",
            ),
            // The macro's own list wins, by name or by position.
            (
                "[width=10,height=20]\nvideo::v.mp4[,30,height=5]",
                "<video src=\"v.mp4\" width=\"30\" height=\"5\" controls>",
            ),
            // Options from both lists accumulate.
            (
                "[%autoplay]\nvideo::v.mp4[opts=muted]",
                "<video src=\"v.mp4\" autoplay muted controls>",
            ),
            // The first position above a video is a style, not a poster.
            ("[a,1,2]\nvideo::v.mp4[]", "<video src=\"v.mp4\" controls>"),
            (
                "[float=left,align=center]\nvideo::v.mp4[]",
                "<div class=\"videoblock left text-center\">",
            ),
            (
                "[poster=youtube,start=3,theme=light]\nvideo::abc[]",
                "//www.youtube.com/embed/abc?rel=0&amp;start=3&amp;theme=light\"",
            ),
            (
                "[hash=h,start=3s]\nvideo::12[vimeo]",
                "//player.vimeo.com/video/12?h=h#at=3s\"",
            ),
            (
                "[%autoplay]\naudio::s.mp3[]",
                "<audio src=\"s.mp3\" autoplay controls>",
            ),
            (
                "[start=5]\naudio::s.mp3[]",
                "<audio src=\"s.mp3#t=5\" controls>",
            ),
        ]);
    }

    #[test]
    fn toc_macro_reads_levels_from_the_attribute_line_above() {
        let toc = |line: &str, attrs: &str| {
            convert(&format!(
                "= T\n:toc: macro\n\n{line}\ntoc::[{attrs}]\n\n== A\n\n=== B\n"
            ))
        };
        let entry = "<a href=\"#_b\">";
        assert!(toc("", "").contains(entry));
        assert!(!toc("[levels=1]", "").contains(entry));
        assert!(toc("[levels=1]", "levels=2").contains(entry));

        // Ruby's `to_i` reads a value that is not a number as 0.
        assert!(!toc("[levels=x]", "").contains(entry));
    }

    #[test]
    fn media_targets_keep_empty_path_segments() {
        use super::media_uri;

        for (target, dir, expected) in [
            ("//example.org/a.png", "", "//example.org/a.png"),
            (
                "a.png",
                "//cdn.example.org/img",
                "//cdn.example.org/img/a.png",
            ),
            ("sub//a.png", "", "sub//a.png"),
            ("a.png", "img//", "img//a.png"),
            ("a//../b.png", "", "a/b.png"),
            ("a//", "", "a"),
            // A URI directory has its path resolved, but not its prefix.
            ("../b.png", "https://cdn.org/i", "https://cdn.org/b.png"),
            (
                "b.png",
                "https://cdn.org/i//j/",
                "https://cdn.org/i//j/b.png",
            ),
        ] {
            assert_eq!(media_uri(target, dir), expected, "{target} in {dir}");
        }

        assert_fragments(&[
            ("image:://h.org/a.png[]", "<img src=\"//h.org/a.png\""),
            ("video:://h.org/v.mp4[]", "<video src=\"//h.org/v.mp4\""),
            ("audio:://h.org/a.mp3[]", "<audio src=\"//h.org/a.mp3\""),
        ]);
    }

    #[test]
    fn open_block_carries_a_custom_style_as_a_class() {
        assert_fragments(&[
            ("[myblock]\n--\nx\n--", "<div class=\"openblock myblock\">"),
            (
                "[myblock.r1#i]\n--\nx\n--",
                "<div id=\"i\" class=\"openblock myblock r1\">",
            ),
            ("[stem]\n--\nx\n--", "<div class=\"openblock stem\">"),
            (
                "[my block]\n--\nx\n--",
                "<div class=\"openblock my block\">",
            ),
            ("[open.r]\n--\nx\n--", "<div class=\"openblock r\">"),
        ]);

        // Only a `"` is escaped, as in a role.
        assert!(convert("[a<b]\n--\nx\n--").contains("class=\"openblock a<b\""));
    }

    #[test]
    fn prettify_numbers_lines_however_it_is_requested() {
        for (line, class) in [
            ("[source,ruby]", ""),
            ("[source,ruby,start=3]", ""),
            ("[source,ruby,linenums]", " linenums"),
            ("[source,ruby,linenums=]", " linenums"),
            ("[source,ruby,anything]", " linenums"),
            ("[,ruby,linenums]", " linenums"),
            ("[source,ruby,opts=linenums]", " linenums"),
            ("[source,ruby,linenums,start=3]", " linenums:3"),
        ] {
            let html = convert_hl("prettify", &format!("{line}\n----\nputs 1\n----"));
            let pre = format!("<pre class=\"prettyprint highlight{class}\">");
            assert!(html.contains(&pre), "{line}: {html}");
        }

        let numbered = "<pre class=\"prettyprint highlight linenums\">";
        assert!(convert_hl("prettify", "```ruby,linenums\nputs 1\n```").contains(numbered));
        assert!(convert_hl(
            "prettify",
            ":source-linenums-option:\n\n[source,ruby]\n----\nputs 1\n----"
        )
        .contains(numbered));
    }

    #[test]
    fn comment_style_is_ignored_where_it_has_no_meaning() {
        for (block, fragment) in [
            ("====\nkept\n====", "<div class=\"exampleblock\">"),
            ("----\nkept\n----", "<pre>kept</pre>"),
            ("* kept", "<p>kept</p>"),
            ("|===\n|kept\n|===", "kept</p></td>"),
        ] {
            let html = convert(&format!("[comment]\n{block}"));
            assert!(html.contains(fragment), "{block}: {html}");
        }

        for block in ["dropped", " dropped", "--\ndropped\n--"] {
            let html = convert(&format!("[comment]\n{block}"));
            assert!(!html.contains("dropped"), "{block}: {html}");
        }
    }

    #[test]
    fn empty_asset_uri_scheme_gives_a_scheme_relative_embed() {
        let video = "video::abc[youtube]";
        let relative = "src=\"//www.youtube.com/";
        assert!(convert(&format!(":asset-uri-scheme:\n\n{video}")).contains(relative));

        // The last entry in the header is the one in effect.
        let restored = format!(":asset-uri-scheme:\n:asset-uri-scheme: https\n\n{video}");
        assert!(!convert(&restored).contains(relative));

        // The document cannot override a value from the API.
        let locked = convert_with(
            &format!(":asset-uri-scheme:\n\n{video}"),
            &Options::new().attribute("asset-uri-scheme", "https"),
        );
        assert!(!locked.contains(relative), "{locked}");

        // The same holds for a document that is loaded first and then rendered,
        // with or without its options. (Without them, a bare entry in the
        // header looks the same as the lock.)
        let source = format!(":asset-uri-scheme:\n\n{video}");
        let options = Options::new().attribute("asset-uri-scheme", "https");
        let document = crate::load_with(&source, &options);
        assert!(!crate::convert_document(&document).contains(relative));
        let parsed = options
            .parser_for(&source, &std::sync::Arc::default())
            .parse(&source);
        assert!(!crate::convert_document(&parsed.into()).contains(relative));

        let options = Options::new();
        let document = crate::load_with(&source, &options);
        assert!(crate::convert_document(&document).contains(relative));
    }

    #[test]
    fn an_empty_container_holds_an_empty_line() {
        assert_fragments(&[
            ("== S\n\n== N", "<div class=\"sectionbody\">\n\n</div>"),
            ("== S\n\n=== T", "<h3 id=\"_t\">T</h3>\n\n</div>"),
            ("====\n====", "<div class=\"content\">\n\n</div>"),
            ("====\n// c\n====", "<div class=\"content\">\n\n</div>"),
            ("____\n____", "<blockquote>\n\n</blockquote>"),
            ("[NOTE]\n====\n====", "<td class=\"content\">\n\n</td>"),
        ]);
    }

    #[test]
    fn a_quoted_first_positional_above_an_image_is_its_alt() {
        assert_fragments(&[
            (
                "[\"Tiger, big\"]\nimage::a.png[]",
                "<img src=\"a.png\" alt=\"Tiger, big\">",
            ),
            ("[Tiger]\nimage::a.png[Lion]", "alt=\"Lion\""),
        ]);
    }

    #[test]
    fn attribution_keeps_empty_values_and_extra_spaces() {
        assert_fragments(&[
            (
                "[quote,\"\"]\n____\nx\n____",
                "<div class=\"attribution\">\n&#8212; \n</div>",
            ),
            (
                "[quote,A,\"\"]\n____\nx\n____",
                "&#8212; A<br>\n<cite></cite>",
            ),
            (
                "\"Quoted\"\n-- Who,  What,  More",
                "&#8212; Who<br>\n<cite> What,  More</cite>",
            ),
            (
                "> Quoted\n> -- Who  , What",
                "&#8212; Who  <br>\n<cite>What</cite>",
            ),
        ]);
    }

    #[test]
    fn an_implicit_literal_paragraph_ignores_indent_and_tabsize() {
        assert_fragments(&[
            ("[indent=1]\n para\n   more", "<pre>para\n  more</pre>"),
            ("[tabsize=2]\n lit\ta", "<pre>lit\ta</pre>"),
            (":tabsize: 2\n\n lit\ta", "<pre>lit\ta</pre>"),
        ]);
    }

    #[test]
    fn open_paragraph_and_delimited_open_block_render() {
        let paragraph = convert("[open]\nMake it what you want.");
        assert!(paragraph.contains(
            "<div class=\"openblock\">\n<div class=\"content\">\n\
             Make it what you want.\n</div>\n</div>"
        ));
        let delimited = convert("--\ntext in open block\n--");
        assert!(delimited.contains(
            "<div class=\"openblock\">\n<div class=\"content\">\n\
             <div class=\"paragraph\">\n<p>text in open block</p>\n</div>\n</div>\n</div>"
        ));
    }

    #[test]
    fn quote_paragraph_renders_a_blockquote() {
        let html = convert("[quote]\nFamous quote.");
        assert!(html.contains(
            "<div class=\"quoteblock\">\n<blockquote>\nFamous quote.\n</blockquote>\n</div>"
        ));
    }

    #[test]
    fn quote_renders_its_attribution_footer() {
        let html = convert("[quote,Albert Einstein,Sidebar]\nA clever quote.");
        assert!(html.contains(
            "<blockquote>\nA clever quote.\n</blockquote>\n\
             <div class=\"attribution\">\n&#8212; Albert Einstein<br>\n\
             <cite>Sidebar</cite>\n</div>\n</div>"
        ));
    }

    #[test]
    fn quote_attribution_without_citetitle_has_no_cite() {
        let html = convert("[quote,Gaius]\nVeni, vidi, vici.");
        assert!(html.contains("<div class=\"attribution\">\n&#8212; Gaius\n</div>"));
    }

    #[test]
    fn quote_citetitle_without_attribution_renders_only_the_cite() {
        let html = convert("[quote,,Almanac]\nA stitch in time.");
        assert!(html.contains("<div class=\"attribution\">\n<cite>Almanac</cite>\n</div>"));
    }

    #[test]
    fn verse_paragraph_preserves_content_in_a_pre() {
        let html = convert("[verse]\nFamous verse.");
        assert!(html.contains(
            "<div class=\"verseblock\">\n<pre class=\"content\">Famous verse.</pre>\n</div>"
        ));
    }

    #[test]
    fn abstract_paragraph_renders_a_quoteblock_abstract() {
        // An `[abstract]` paragraph shares the quote template: its inline
        // content sits directly in the `<blockquote>` with no `<p>` wrapper.
        let html = convert("[abstract]\nA concise overview.");
        assert!(html.contains(
            "<div class=\"quoteblock abstract\">\n<blockquote>\n\
             A concise overview.\n</blockquote>\n</div>"
        ));
    }

    #[test]
    fn abstract_paragraph_keeps_its_title() {
        // A titled abstract paragraph emits its `<div class="title">` ahead of
        // the blockquote.
        let html = convert("[abstract]\n.Abstract\nA concise overview.");
        assert!(html.contains(
            "<div class=\"quoteblock abstract\">\n<div class=\"title\">Abstract</div>\n\
             <blockquote>\nA concise overview.\n</blockquote>\n</div>"
        ));
    }

    #[test]
    fn abstract_open_block_wraps_child_blocks() {
        // An `[abstract]` open block places its child blocks inside the
        // `<blockquote>`, unlike a plain `--` open block.
        let html = convert("[abstract]\n--\nFirst paragraph.\n\nSecond paragraph.\n--");
        assert!(html.contains(
            "<div class=\"quoteblock abstract\">\n<blockquote>\n\
             <div class=\"paragraph\">\n<p>First paragraph.</p>\n</div>\n\
             <div class=\"paragraph\">\n<p>Second paragraph.</p>\n</div>\n\
             </blockquote>\n</div>"
        ));
    }

    #[test]
    fn admonition_renders_the_icon_less_table() {
        let html = convert("NOTE: This is important, fool!");
        assert!(html.contains(
            "<div class=\"admonitionblock note\">\n<table>\n<tr>\n\
             <td class=\"icon\">\n<div class=\"title\">Note</div>\n</td>\n\
             <td class=\"content\">\nThis is important, fool!\n</td>\n</tr>\n</table>\n</div>"
        ));
    }

    #[test]
    fn admonition_wraps_compound_content() {
        let html = convert("[NOTE]\n====\nThis is a winner.\n====");
        assert!(html.contains(
            "<td class=\"content\">\n<div class=\"paragraph\">\n<p>This is a winner.</p>\n\
             </div>\n</td>"
        ));
    }

    #[test]
    fn admonition_custom_icon_with_extension_is_used_as_is() {
        // In image-icon mode, a per-block `icon` value that already has a file
        // extension is used verbatim under `iconsdir` (Asciidoctor's `icon_uri`
        // appends the `icontype` only when the value has no extension). A
        // document-set `:icons:` only takes effect below `Secure` (#50), so
        // this converts under `Server`.
        let html = convert_with(
            ":icons:\n\n[NOTE,icon=tip.png]\nSave often.",
            &Options::new().safe_mode(SafeMode::Server),
        );
        assert!(html.contains(
            "<td class=\"icon\">\n\
             <img src=\"./images/icons/tip.png\" alt=\"Note\">\n</td>"
        ));
    }

    #[test]
    fn admonition_custom_icon_without_extension_gets_icontype() {
        // A per-block `icon` value with no extension gains the document's
        // `icontype` extension. A document-set `:icons:` only takes effect
        // below `Secure` (#50), so this converts under `Server`.
        let html = convert_with(
            ":icons:\n:icontype: svg\n\n[NOTE,icon=hint]\nSave often.",
            &Options::new().safe_mode(SafeMode::Server),
        );
        assert!(html.contains(
            "<td class=\"icon\">\n\
             <img src=\"./images/icons/hint.svg\" alt=\"Note\">\n</td>"
        ));
    }

    // A sidebar block places its title *inside* the content div (before the
    // content), unlike most blocks; the delimited `****` form nests its
    // children, while the `[sidebar]` styled paragraph drops its text into the
    // content div unwrapped (no `<p>`).
    #[test]
    fn sidebar_delimited_wraps_nested_content() {
        let html = convert("****\nContent here.\n****");
        assert!(html.contains(
            "<div class=\"sidebarblock\">\n<div class=\"content\">\n\
             <div class=\"paragraph\">\n<p>Content here.</p>\n</div>\n</div>\n</div>"
        ));
    }

    #[test]
    fn sidebar_title_sits_inside_the_content_div() {
        let html = convert(".Sidebar Title\n****\nContent here.\n****");
        assert!(html.contains(
            "<div class=\"sidebarblock\">\n<div class=\"content\">\n\
             <div class=\"title\">Sidebar Title</div>\n\
             <div class=\"paragraph\">\n<p>Content here.</p>\n</div>\n</div>\n</div>"
        ));
    }

    #[test]
    fn sidebar_styled_paragraph_emits_unwrapped_content() {
        let html = convert("[sidebar]\nJust some text.");
        assert!(html.contains(
            "<div class=\"sidebarblock\">\n<div class=\"content\">\n\
             Just some text.\n</div>\n</div>"
        ));
    }

    // An example block places a *captioned* title (`Example N. `) before the
    // content div, or no title div at all when untitled; the number increments
    // per titled example in document order.
    #[test]
    fn example_untitled_has_no_title_div() {
        let html = convert("====\nContent here.\n====");
        assert!(html.contains(
            "<div class=\"exampleblock\">\n<div class=\"content\">\n\
             <div class=\"paragraph\">\n<p>Content here.</p>\n</div>\n</div>\n</div>"
        ));
        assert!(!html.contains("<div class=\"title\">"));
    }

    #[test]
    fn example_titled_carries_a_numbered_caption() {
        let html = convert(".An Example\n====\nContent here.\n====");
        assert!(html.contains(
            "<div class=\"exampleblock\">\n\
             <div class=\"title\">Example 1. An Example</div>\n<div class=\"content\">\n\
             <div class=\"paragraph\">\n<p>Content here.</p>\n</div>\n</div>\n</div>"
        ));
    }

    #[test]
    fn titled_examples_are_numbered_in_document_order() {
        let html = convert(".First\n====\none\n====\n\n.Second\n====\ntwo\n====");
        assert!(html.contains("<div class=\"title\">Example 1. First</div>"));
        assert!(html.contains("<div class=\"title\">Example 2. Second</div>"));
    }

    #[test]
    fn example_styled_paragraph_emits_unwrapped_content() {
        let html = convert("[example]\nJust text.");
        assert!(html.contains(
            "<div class=\"exampleblock\">\n<div class=\"content\">\n\
             Just text.\n</div>\n</div>"
        ));

        // A titled styled example is captioned the same as the delimited form.
        let titled = convert(".Titled\n[example]\nJust text.");
        assert!(titled.contains(
            "<div class=\"exampleblock\">\n\
             <div class=\"title\">Example 1. Titled</div>\n<div class=\"content\">\n\
             Just text.\n</div>\n</div>"
        ));
    }

    // The `inline` doctype (selected via `Options::doctype`) converts a
    // fragment: it emits only the first block's inline content, with no block
    // wrapper and no document shell — ignoring the standalone/embedded mode
    // (these use the module's `convert_with`, which forces standalone).
    #[test]
    fn inline_doctype_emits_only_the_first_blocks_inline_content() {
        let html = convert_with(
            "http://x[Y] is _z_\n\nignored",
            &Options::new().doctype(crate::Doctype::Inline),
        );
        assert_eq!(html, "<a href=\"http://x\">Y</a> is <em>z</em>");
    }

    // Asciidoctor joins the lines of its output, so none of its forms ends with
    // a line feed (#392).
    #[test]
    fn output_does_not_end_with_a_line_feed() {
        assert!(convert("= T\n\nhi").ends_with("</body>\n</html>"));

        let embedded = Options::new();
        assert_eq!(
            crate::convert_with("hi", &embedded),
            "<div class=\"paragraph\">\n<p>hi</p>\n</div>"
        );
        assert_eq!(crate::convert_with("", &embedded), "");

        // Only the final line feed goes: the one before an empty last block
        // stays, as in Asciidoctor.
        assert_eq!(
            crate::convert_with("hi\n\n++++\n++++", &embedded),
            "<div class=\"paragraph\">\n<p>hi</p>\n</div>\n"
        );
    }

    #[test]
    fn inline_doctype_takes_a_verbatim_first_block() {
        let html = convert_with(
            "----\ncode &<\n----",
            &Options::new().doctype(crate::Doctype::Inline),
        );
        assert_eq!(html, "code &amp;&lt;");
    }

    #[test]
    fn inline_doctype_emits_nothing_without_an_inline_candidate() {
        // A list is not a paragraph/verbatim/raw block, so there is no inline
        // candidate; Asciidoctor warns and returns nil, and this crate (having
        // no logger) produces empty output.
        let html = convert_with("* bullet", &Options::new().doctype(crate::Doctype::Inline));
        assert_eq!(html, "");
    }

    #[test]
    fn page_break_renders_a_page_break_div() {
        let html = convert("before\n\n<<<\n\nafter");
        assert!(content(&html).contains("<div style=\"page-break-after: always;\"></div>"));
    }

    // Under a safe mode below `Secure`, the `<head>` embeds Asciidoctor's
    // default stylesheet and links the web fonts it relies on, in that order,
    // right after the `<title>`. (The default `Secure` mode links the
    // stylesheet instead; see `secure_default_links_the_stylesheet`.)

    #[test]
    fn head_links_web_fonts_then_embeds_the_stylesheet() {
        let html = embed("= Doc\n\nBody.");

        // The web-font link comes first, carrying the default font family.
        assert!(html.contains(
            "<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css?family=Open+Sans:300,300italic,400,400italic,600,600italic%7CNoto+Serif:400,400italic,700,700italic%7CDroid+Sans+Mono:400,700\">"
        ));

        // Then the stylesheet is embedded inline. The CSS opens with its
        // license banner and ends flush against `</style>` (no blank line).
        assert!(html.contains(
            "<style>\n/*! Asciidoctor default stylesheet | MIT License | https://asciidoctor.org */"
        ));
        assert!(html.contains("{padding:0}}\n</style>"));

        // Ordering: the font link precedes the `<style>`, and both sit inside
        // the head, after the title.
        let title = html.find("<title>").expect("title");
        let fonts = html.find("fonts.googleapis.com").expect("web fonts link");
        let style = html.find("<style>").expect("style");
        let head_end = html.find("</head>").expect("head end");
        assert!(title < fonts && fonts < style && style < head_end);
    }

    #[test]
    fn webfonts_unset_drops_the_font_link_but_keeps_the_stylesheet() {
        let html = embed("= Doc\n:webfonts!:\n\nBody.");
        // No emitted web-font `<link>`. (The embedded CSS mentions Google Fonts
        // in a commented-out `@import`, so match on the `<link>` tag itself.)
        assert!(!html.contains("<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com"));
        assert!(html.contains("<style>\n/*! Asciidoctor default stylesheet"));
    }

    // Under the default (`Secure`) safe mode, the head links the stylesheet to
    // `./asciidoctor.css` rather than embedding it, matching Asciidoctor's API.
    #[test]
    fn secure_default_links_the_stylesheet() {
        let html = convert("= Doc\n\nBody.");
        assert!(html.contains("<link rel=\"stylesheet\" href=\"./asciidoctor.css\">"));
        assert!(!html.contains("<style>"));

        // The web-font link is still emitted alongside the linked stylesheet.
        assert!(html.contains("fonts.googleapis.com"));
    }

    #[test]
    fn webfonts_value_overrides_the_font_family() {
        let html = convert("= Doc\n:webfonts: Ubuntu+Mono:400\n\nBody.");
        assert!(html.contains(
            "<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css?family=Ubuntu+Mono:400\">"
        ));
        // The default-family `<link>` is gone (the CSS comment still names the
        // default fonts, so match on the emitted `<link>` tag).
        assert!(!html.contains(
            "<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css?family=Open+Sans"
        ));
    }

    #[test]
    fn webfonts_value_double_quote_cannot_break_out_of_the_href() {
        // The parser escapes `&`/`<`/`>` in the value, but not `"`. An
        // unescaped `"` would close the `href` and let a header-set value
        // inject attributes onto the `<link>`; we escape it so the
        // value stays inside.
        let html = convert("= Doc\n:webfonts: x\" onmouseover=\"y\n\nBody.");
        assert!(html.contains(
            "<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css?family=x&quot; onmouseover=&quot;y\">"
        ));
        assert!(!html.contains("family=x\" onmouseover"));
    }

    #[test]
    fn linkcss_links_the_stylesheet_instead_of_embedding_it() {
        let html = convert("= Doc\n:linkcss:\n\nBody.");
        assert!(html.contains("<link rel=\"stylesheet\" href=\"./asciidoctor.css\">"));
        assert!(!html.contains("<style>"));
        // The web-font link is still emitted alongside the linked stylesheet.
        assert!(html.contains("fonts.googleapis.com"));
    }

    // The linked default stylesheet honors `stylesdir`, normalized the same way
    // a custom stylesheet's link is — matching Asciidoctor.
    #[test]
    fn linked_default_stylesheet_honors_the_styles_directory() {
        let html = convert("= Doc\n:linkcss:\n:stylesdir: css\n\nBody.");
        assert!(html.contains("<link rel=\"stylesheet\" href=\"css/asciidoctor.css\">"));
    }

    #[test]
    fn stylesheet_unset_drops_the_whole_stylesheet_block() {
        let html = convert("= Doc\n:stylesheet!:\n\nBody.");
        assert!(!html.contains("<style>"));
        assert!(!html.contains("fonts.googleapis.com"));
        assert!(!html.contains("asciidoctor.css"));
    }

    #[test]
    fn default_stylesheet_value_still_embeds_the_default() {
        let html = embed("= Doc\n:stylesheet: DEFAULT\n\nBody.");
        assert!(html.contains("<style>\n/*! Asciidoctor default stylesheet"));
    }

    // A custom `stylesheet` under the default (`Secure`) safe mode links to it
    // at its normalized web path, and — unlike the default stylesheet — emits
    // no web-font `<link>`.
    #[test]
    fn custom_stylesheet_links_under_the_secure_default() {
        let html = convert("= Doc\n:stylesheet: my-theme.css\n\nBody.");
        assert!(html.contains("<link rel=\"stylesheet\" href=\"./my-theme.css\">"));
        assert!(!html.contains("<style>"));
        assert!(!html.contains("./asciidoctor.css"));

        // No web fonts for a custom stylesheet.
        assert!(!html.contains("fonts.googleapis.com"));
    }

    // An explicit `linkcss` links a custom stylesheet even under an embedding
    // safe mode, mirroring the styles directory in the linked path.
    #[test]
    fn custom_stylesheet_link_mirrors_the_styles_directory() {
        let html = convert_with(
            "= Doc\n:stylesheet: custom.css\n:stylesdir: css\n\nBody.",
            &Options::new()
                .safe_mode(SafeMode::Unsafe)
                .set_attribute("linkcss"),
        );
        assert!(html.contains("<link rel=\"stylesheet\" href=\"css/custom.css\">"));
    }

    // A stylesheet given as a URI is linked verbatim.
    #[test]
    fn custom_stylesheet_uri_is_linked_verbatim() {
        let html = convert("= Doc\n:stylesheet: file:///home/user/custom.css\n\nBody.");
        assert!(html.contains("<link rel=\"stylesheet\" href=\"file:///home/user/custom.css\">"));
    }

    // Under an embedding safe mode, a custom stylesheet embeds the CSS the
    // caller supplied through `Options::stylesheet_content`.
    #[test]
    fn custom_stylesheet_embeds_supplied_content() {
        let html = convert_with(
            "= Doc\n:stylesheet: my-theme.css\n\nBody.",
            &Options::new()
                .safe_mode(SafeMode::Unsafe)
                .stylesheet_content("body { color: #ff0000; }\n"),
        );
        assert!(html.contains("<style>\nbody { color: #ff0000; }\n</style>"));

        // Still no default stylesheet and no web fonts.
        assert!(!html.contains("/*! Asciidoctor default stylesheet"));
        assert!(!html.contains("fonts.googleapis.com"));
    }

    // When embedding is requested for a custom stylesheet but no content was
    // supplied (the string-only `convert` path cannot read a file), the block
    // is empty rather than guessed at.
    #[test]
    fn custom_stylesheet_without_content_is_empty_when_embedding() {
        let html = convert_with(
            "= Doc\n:stylesheet: my-theme.css\n\nBody.",
            &Options::new().safe_mode(SafeMode::Unsafe),
        );
        assert!(html.contains("<style>\n\n</style>"));
        assert!(!html.contains("<link rel=\"stylesheet\""));
    }

    // The supplied content is ignored when the stylesheet is linked, not
    // embedded: the head links to the stylesheet path instead.
    #[test]
    fn supplied_content_is_ignored_when_linking() {
        let html = convert_with(
            "= Doc\n:stylesheet: my-theme.css\n\nBody.",
            &Options::new().stylesheet_content("body { color: red; }"),
        );
        assert!(html.contains("<link rel=\"stylesheet\" href=\"./my-theme.css\">"));
        assert!(!html.contains("<style>"));
    }

    // Directly exercise the `normalize_web_path` port against Asciidoctor's
    // documented behavior for the stylesheet link.
    #[test]
    fn normalize_web_path_matches_asciidoctor() {
        use super::normalize_web_path;

        // The default `stylesdir` gives a `./` prefix; an empty one does not.
        assert_eq!(normalize_web_path("custom.css", "."), "./custom.css");
        assert_eq!(normalize_web_path("custom.css", ""), "custom.css");

        // An explicit `./` is preserved (not doubled).
        assert_eq!(normalize_web_path("./custom.css", ""), "./custom.css");

        // A relative directory in the stylesheet value is kept.
        assert_eq!(
            normalize_web_path("stylesheets/custom.css", "."),
            "./stylesheets/custom.css"
        );

        // `stylesdir` is mirrored into the linked path.
        assert_eq!(
            normalize_web_path("custom.css", "./stylesheets"),
            "./stylesheets/custom.css"
        );

        // A trailing separator on `stylesdir` does not double up.
        assert_eq!(normalize_web_path("custom.css", "css/"), "css/custom.css");

        // A `..` segment is collapsed against the styles directory.
        assert_eq!(normalize_web_path("../custom.css", "css"), "custom.css");

        // A relative path that climbs out keeps its leading `..`.
        assert_eq!(
            normalize_web_path("../shared/theme.css", ""),
            "../shared/theme.css"
        );
        assert_eq!(
            normalize_web_path("../../theme.css", "./css"),
            "./../theme.css"
        );

        // Repeated slashes stay, and spaces are encoded, in a URI too.
        assert_eq!(
            normalize_web_path("a b.css", "./x/../y//z/"),
            "./y//z/a%20b.css"
        );
        assert_eq!(
            normalize_web_path("https://cdn.example/a b.css", "css"),
            "https://cdn.example/a%20b.css"
        );

        // A `..` at the web root has nowhere to climb, so it is dropped.
        assert_eq!(normalize_web_path("/../secret.css", ""), "/secret.css");

        // A protocol-relative `//host/…` reference keeps its authority `//`
        // rather than collapsing to a single `/` (matches Asciidoctor 2.0.26).
        assert_eq!(
            normalize_web_path("//cdn.example.com/theme.css", ""),
            "//cdn.example.com/theme.css"
        );

        // Asciidoctor's `web_path` treats the segment after `//` as an ordinary
        // path segment, not an RFC-3986 authority: a `..` deeper in the path
        // pops the segment before it and keeps the host, but a `..` right after
        // the authority pops the host itself. We match Asciidoctor 2.0.26,
        // which emits `//cdn.example.com/theme.css` and `//theme.css`
        // respectively.
        assert_eq!(
            normalize_web_path("//cdn.example.com/a/../theme.css", ""),
            "//cdn.example.com/theme.css"
        );
        assert_eq!(
            normalize_web_path("//cdn.example.com/../theme.css", ""),
            "//theme.css"
        );

        // A URI or an absolute path is a complete reference already.
        assert_eq!(
            normalize_web_path("file:///home/user/custom.css", "ignored"),
            "file:///home/user/custom.css"
        );
        assert_eq!(
            normalize_web_path("https://cdn.example/custom.css", ""),
            "https://cdn.example/custom.css"
        );
        assert_eq!(
            normalize_web_path("/abs/custom.css", "css"),
            "/abs/custom.css"
        );

        // A URI `stylesdir` joins with a relative stylesheet into a URI href,
        // preserving the scheme's `//` rather than collapsing it to
        // `./https:/…` — matching Asciidoctor 2.0.26, which lifts the
        // URI prefix off before normalizing and restores it afterward.
        assert_eq!(
            normalize_web_path("asciidoctor.css", "https://cdn.example.com/css"),
            "https://cdn.example.com/css/asciidoctor.css"
        );

        // A trailing slash on the URI `stylesdir` is not doubled.
        assert_eq!(
            normalize_web_path("custom.css", "https://cdn.example.com/css/"),
            "https://cdn.example.com/css/custom.css"
        );

        // An absolute stylesheet ignores `stylesdir`, even a URI one.
        assert_eq!(
            normalize_web_path("/abs/custom.css", "https://cdn.example.com/css"),
            "/abs/custom.css"
        );
    }

    /// Converts `source` with the given files (name → content) written to a
    /// fresh temp directory, under an embedding safe mode with a primary file
    /// of `mydoc.adoc` in that directory. This exercises the disk-read
    /// embedding path: a custom `stylesheet` is resolved and read from that
    /// directory.
    ///
    /// `tag` names the temp directory so concurrent tests do not collide.
    fn with_files(tag: &str, source: &str, files: &[(&str, &str)]) -> String {
        let dir =
            std::env::temp_dir().join(format!("adoc-render-css-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        for (name, content) in files {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create scratch subdir");
            }
            std::fs::write(path, content).expect("write scratch file");
        }

        let html = convert_with(
            source,
            &Options::new()
                .safe_mode(SafeMode::Unsafe)
                .input_file(dir.join("mydoc.adoc")),
        );

        let _ = std::fs::remove_dir_all(&dir);
        html
    }

    // Under an embedding safe mode with a base directory, a custom stylesheet
    // is read from disk and embedded — the `adoc` default and the API's
    // file path.
    #[test]
    fn custom_stylesheet_is_read_from_disk_and_embedded() {
        let html = with_files(
            "embed",
            "= Doc\n:stylesheet: my-theme.css\n\nBody.",
            &[("my-theme.css", "body { color: #ff0000; }\n")],
        );
        assert!(html.contains("<style>\nbody { color: #ff0000; }\n</style>"));

        // A custom stylesheet still gets neither the default CSS nor web fonts.
        assert!(!html.contains("/*! Asciidoctor default stylesheet"));
        assert!(!html.contains("fonts.googleapis.com"));
    }

    // `stylesdir` relocates the on-disk lookup, just as it does the linked
    // path.
    #[test]
    fn custom_stylesheet_read_honors_stylesdir() {
        let html = with_files(
            "stylesdir",
            "= Doc\n:stylesheet: theme.css\n:stylesdir: css\n\nBody.",
            &[("css/theme.css", ".from-subdir { color: green; }\n")],
        );
        assert!(html.contains("<style>\n.from-subdir { color: green; }\n</style>"));
    }

    // Unsetting `stylesdir` (`:stylesdir!:`) drops the parser's default styles
    // directory (`.`), so the stylesheet resolves under its bare name against
    // the base directory.
    #[test]
    fn custom_stylesheet_read_with_stylesdir_unset() {
        let html = with_files(
            "no-stylesdir",
            "= Doc\n:stylesheet: theme.css\n:stylesdir!:\n\nBody.",
            &[("theme.css", ".bare { color: blue; }\n")],
        );
        assert!(html.contains("<style>\n.bare { color: blue; }\n</style>"));
    }

    // A caller-supplied `stylesheet_content` wins over the file on disk.
    #[test]
    fn supplied_content_beats_the_file_on_disk() {
        let dir =
            std::env::temp_dir().join(format!("adoc-render-css-{}-supplied", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        std::fs::write(dir.join("my-theme.css"), "body { color: black; }\n").expect("write css");

        let html = convert_with(
            "= Doc\n:stylesheet: my-theme.css\n\nBody.",
            &Options::new()
                .safe_mode(SafeMode::Unsafe)
                .input_file(dir.join("mydoc.adoc"))
                .stylesheet_content("body { color: supplied; }"),
        );
        let _ = std::fs::remove_dir_all(&dir);

        assert!(html.contains("<style>\nbody { color: supplied; }\n</style>"));
        assert!(!html.contains("color: black"));
    }

    // A missing stylesheet file leaves the block out rather than embedding an
    // empty or fabricated one.
    #[test]
    fn a_missing_stylesheet_file_emits_an_empty_style_block() {
        let html = with_files(
            "missing",
            "= Doc\n:stylesheet: absent.css\n\nBody.",
            &[("unrelated.css", "ignored")],
        );
        assert!(html.contains("<style>\n\n</style>"));
        assert!(!html.contains("<link rel=\"stylesheet\""));
    }

    // Without a base directory (plain `convert`, no input file), an embedded
    // custom stylesheet has no source, so its block is omitted.
    #[test]
    fn no_base_directory_means_no_embedded_custom_stylesheet() {
        let html = convert_with(
            "= Doc\n:stylesheet: my-theme.css\n\nBody.",
            &Options::new().safe_mode(SafeMode::Unsafe),
        );
        assert!(html.contains("<style>\n\n</style>"));
    }

    // Docinfo splices caller-supplied content into three fixed positions of the
    // output: the bottom of the `<head>`, before the header `<div>`, and after
    // the footer `<div>`. The parser resolves which files apply (per the
    // `docinfo` attribute) and applies `docinfosubs`; the renderer only places
    // the result.

    #[test]
    fn head_docinfo_is_appended_to_the_bottom_of_the_head() {
        let html = with_docinfo(
            "head",
            "= Doc\n:docinfo: shared\n\nBody.",
            &[("docinfo.html", "<meta name=\"x\" content=\"y\">")],
        );

        // The head docinfo sits below the stylesheet block and just above the
        // closing `</head>`.
        assert!(html.contains("<meta name=\"x\" content=\"y\">\n</head>"));

        let style = html
            .find("<style>")
            .or_else(|| html.find("./asciidoctor.css"));

        let docinfo = html.find("<meta name=\"x\"").expect("head docinfo");
        let head_end = html.find("</head>").expect("head end");
        assert!(style.expect("stylesheet") < docinfo && docinfo < head_end);
    }

    #[test]
    fn header_docinfo_is_inserted_before_the_header_div() {
        let html = with_docinfo(
            "header",
            "= Doc\n:docinfo: shared\n\nBody.",
            &[("docinfo-header.html", "<div class=\"banner\">Hi</div>")],
        );

        assert!(html.contains("<div class=\"banner\">Hi</div>\n<div id=\"header\">"));
    }

    #[test]
    fn footer_docinfo_is_inserted_after_the_footer_div() {
        let html = with_docinfo(
            "footer",
            "= Doc\n:docinfo: shared\n\nBody.",
            &[("docinfo-footer.html", "<p>bye</p>")],
        );

        assert!(html.contains("</div>\n<p>bye</p>\n</body>"));
    }

    #[test]
    fn header_docinfo_survives_noheader_and_footer_docinfo_survives_nofooter() {
        // Docinfo header/footer are emitted whether or not the built-in header
        // and footer are suppressed — this is what lets docinfo replace them.
        let html = with_docinfo(
            "suppressed",
            "= Doc\n:docinfo: shared\n:noheader:\n:nofooter:\n\nBody.",
            &[
                ("docinfo-header.html", "<div class=\"banner\">Hi</div>"),
                ("docinfo-footer.html", "<p>bye</p>"),
            ],
        );

        assert!(!html.contains("<div id=\"header\">"));
        assert!(!html.contains("<div id=\"footer\">"));
        assert!(html.contains("<div class=\"banner\">Hi</div>"));
        assert!(html.contains("<p>bye</p>"));
    }

    #[test]
    fn shared_docinfo_is_placed_before_private_docinfo() {
        // With both scopes enabled, the shared file's content precedes the
        // private file's, matching Asciidoctor's concatenation order.
        let html = with_docinfo(
            "scopes",
            "= Doc\n:docinfo: shared,private\n\nBody.",
            &[
                ("docinfo.html", "<meta name=\"shared\">"),
                ("mydoc-docinfo.html", "<meta name=\"private\">"),
            ],
        );

        let shared = html.find("name=\"shared\"").expect("shared docinfo");
        let private = html.find("name=\"private\"").expect("private docinfo");
        assert!(shared < private);
    }

    #[test]
    fn docinfosubs_resolves_attribute_references_by_default() {
        // With `docinfosubs` at its implied default (`attributes`), attribute
        // references in the docinfo file are resolved.
        let html = with_docinfo(
            "subs",
            "= Doc\n:docinfo: shared\n:project: Widgets\n\nBody.",
            &[("docinfo.html", "<meta name=\"app\" content=\"{project}\">")],
        );

        assert!(html.contains("<meta name=\"app\" content=\"Widgets\">"));
    }

    #[test]
    fn no_base_directory_means_no_docinfo() {
        // With neither a base directory nor a primary file, no docinfo handler
        // is installed, so the `docinfo` attribute has no effect. `Safe` (not
        // `Server`) keeps the document's `:docinfo:` in force, so this isolates
        // the "no handler" path rather than the safe-mode docinfo lock.
        let html = convert_with(
            "= Doc\n:docinfo: shared\n\nBody.",
            &Options::new().safe_mode(SafeMode::Safe),
        );

        assert!(html.contains("</head>"));

        // Nothing spliced: head still flows stylesheet → `</head>`.
        assert!(!html.contains("<meta name=\"x\""));
    }

    // Table rendering is verified end-to-end by the `tables_test.rb` port
    // (`tests::asciidoctor_rb::tables_test`); these unit tests cover the
    // handful of attribute-value branches that suite does not exercise,
    // each checked against Asciidoctor 2.0.26's `html5` output.

    #[test]
    fn table_frame_and_grid_values_map_to_classes() {
        // Every non-default `frame`/`grid` value produces its own class.
        for (spec, class) in [
            ("frame=sides", "frame-sides grid-all"),
            ("frame=none", "frame-none grid-all"),
            ("grid=rows", "frame-all grid-rows"),
            ("grid=cols", "frame-all grid-cols"),
            ("grid=none", "frame-all grid-none"),
        ] {
            let html = crate::convert(&format!("[{spec}]\n|===\n|a |b\n|===\n"));
            assert!(
                html.contains(&format!("<table class=\"tableblock {class} stretch\">")),
                "{spec}: {html}"
            );
        }
    }

    #[test]
    fn table_stripes_value_adds_a_class() {
        // A `stripes` value — including an explicit `none` — adds
        // `stripes-<v>`.
        for value in ["even", "all", "hover", "none"] {
            let html = crate::convert(&format!("[stripes={value}]\n|===\n|a |b\n|===\n"));
            assert!(
                html.contains(&format!(
                    "<table class=\"tableblock frame-all grid-all stripes-{value} stretch\">"
                )),
                "{value}: {html}"
            );
        }
    }

    #[test]
    fn table_role_becomes_a_trailing_class() {
        let html = crate::convert("[.myrole]\n|===\n|a |b\n|===\n");
        assert!(
            html.contains("<table class=\"tableblock frame-all grid-all stretch myrole\">"),
            "{html}"
        );
    }

    #[test]
    fn cellbgcolor_document_attribute_styles_every_cell() {
        // The `cellbgcolor` document attribute stamps
        // `style="background-color: …;"` on every cell — header (`<th>`) and
        // body (`<td>`) alike — matching Asciidoctor 2.0.26.
        let html = crate::convert(
            ":cellbgcolor: red\n\n[cols=\"1,1\", options=\"header\"]\n|===\n|H1 |H2\n|a |b\n|===\n",
        );
        assert!(
            html.contains(
                "<th class=\"tableblock halign-left valign-top\" style=\"background-color: red;\">H1</th>"
            ),
            "{html}"
        );
        assert!(
            html.contains(
                "<td class=\"tableblock halign-left valign-top\" style=\"background-color: red;\"><p class=\"tableblock\">a</p></td>"
            ),
            "{html}"
        );
    }

    #[test]
    fn cellbgcolor_styles_an_asciidoc_cell() {
        // The style attribute lands on the outer cell tag regardless of the
        // cell's content model, including an AsciiDoc (`a`) cell.
        let html = crate::convert(":cellbgcolor: yellow\n\n|===\na|nested _content_\n|===\n");
        assert!(
            html.contains(
                "<td class=\"tableblock halign-left valign-top\" style=\"background-color: yellow;\"><div class=\"content\">"
            ),
            "{html}"
        );
    }

    #[test]
    fn cellbgcolor_absent_leaves_cells_unstyled() {
        // With no `cellbgcolor` attribute, cells carry no `style`.
        let html = crate::convert("|===\n|a\n|===\n");
        assert!(!html.contains("style=\"background-color"), "{html}");
        assert!(
            html.contains("<td class=\"tableblock halign-left valign-top\"><p class=\"tableblock\">a</p></td>"),
            "{html}"
        );
    }

    #[test]
    fn cellbgcolor_special_characters_are_escaped_once() {
        let html = crate::convert(":cellbgcolor: #a&b\n\n|===\n|a\n|===\n");
        assert!(
            html.contains("style=\"background-color: #a&amp;b;\""),
            "{html}"
        );
    }

    /// The `<table …>` start tag of the first table in `html`.
    fn table_tag(html: &str) -> &str {
        let start = html.find("<table").unwrap();
        let end = start + html[start..].find('>').unwrap();
        &html[start..=end]
    }

    #[test]
    fn table_width_reads_the_leading_integer() {
        // Expected output from Asciidoctor 2.0.26.
        for (width, expected) in [
            ("33.5%", " style=\"width: 33%;\""),
            ("75.0", " style=\"width: 75%;\""),
            ("50px", " style=\"width: 50%;\""),
            ("\"50 %\"", " style=\"width: 50%;\""),
            ("50%", " style=\"width: 50%;\""),
        ] {
            let expected = format!("<table class=\"tableblock frame-all grid-all\"{expected}>");
            for option in ["", "%autowidth,"] {
                let html = crate::convert(&format!("[{option}width={width}]\n|===\n|a\n|===\n"));
                assert_eq!(table_tag(&html), expected, "{option}width={width}");
            }
        }
    }

    #[test]
    fn table_width_out_of_range_is_full_width() {
        // Asciidoctor 2.0.26 stretches the table even with `%autowidth`.
        for width in ["0.5", "-5", "150", "abc", "100%"] {
            for option in ["", "%autowidth,"] {
                let html = crate::convert(&format!("[{option}width={width}]\n|===\n|a\n|===\n"));
                assert_eq!(
                    table_tag(&html),
                    "<table class=\"tableblock frame-all grid-all stretch\">",
                    "{option}width={width}"
                );
            }
        }
    }

    #[test]
    fn zero_table_width_counts_as_no_width() {
        // A documented difference: Asciidoctor writes `width: 0%;`.
        for width in ["0", "0%"] {
            let html = crate::convert(&format!("[width={width}]\n|===\n|a\n|===\n"));
            assert_eq!(
                table_tag(&html),
                "<table class=\"tableblock frame-all grid-all stretch\">"
            );

            let html = crate::convert(&format!("[%autowidth,width={width}]\n|===\n|a\n|===\n"));
            assert_eq!(
                table_tag(&html),
                "<table class=\"tableblock frame-all grid-all fit-content\">"
            );
        }
    }

    #[test]
    fn unknown_table_style_values_pass_through_to_the_class() {
        let expected = "<table class=\"tableblock frame-bogus grid-bogus stripes-bogus stretch\">";
        let html = crate::convert("[frame=bogus,grid=bogus,stripes=bogus]\n|===\n|a\n|===\n");
        assert_eq!(table_tag(&html), expected);

        let html = crate::convert(
            ":table-frame: bogus\n:table-grid: bogus\n:table-stripes: bogus\n\n|===\n|a\n|===\n",
        );
        assert_eq!(table_tag(&html), expected);
    }

    #[test]
    fn table_style_values_cannot_break_out_of_the_class() {
        for html in [
            crate::convert("[frame='x\" onclick=\"y']\n|===\n|a\n|===\n"),
            crate::convert(":table-frame: x\" onclick=\"y\n\n|===\n|a\n|===\n"),
        ] {
            assert_eq!(
                table_tag(&html),
                "<table class=\"tableblock frame-x&quot; onclick=&quot;y grid-all stretch\">"
            );
        }
    }

    #[test]
    fn table_stripes_none_document_attribute_emits_the_class() {
        let html = crate::convert_with(
            "|===\n|a\n|===\n",
            &crate::Options::new().attribute("table-stripes", "none"),
        );
        assert_eq!(
            table_tag(&html),
            "<table class=\"tableblock frame-all grid-all stripes-none stretch\">"
        );
    }

    #[test]
    fn checklist_option_applies_without_checkbox_items() {
        let html = crate::convert("[%checklist]\n* a\n");
        assert!(
            html.contains(
                "<div class=\"ulist checklist\">\n<ul class=\"checklist\">\n<li>\n<p>a</p>"
            ),
            "{html}"
        );
    }

    #[test]
    fn dlist_description_that_renders_empty_keeps_its_paragraph() {
        let html = crate::convert("t:: {empty}\n+\natt\n");
        assert!(
            html.contains("<dd>\n<p></p>\n<div class=\"paragraph\">\n<p>att</p>\n</div>\n</dd>"),
            "{html}"
        );

        // With nothing attached, the description still closes its entry.
        let html = crate::convert("t1:: {empty}\nt2:: b\n");
        assert!(
            html.contains("t1</dt>\n<dd>\n<p></p>\n</dd>\n<dt class=\"hdlist1\">t2</dt>"),
            "{html}"
        );
    }

    #[test]
    fn colist_row_with_empty_text_keeps_the_attached_block() {
        let html = crate::convert_with(
            "----\nx <1>\n----\n<1> {empty}\n+\nblock\n",
            &crate::Options::new().attribute("icons", "font"),
        );
        assert!(
            html.contains("<td>\n<div class=\"paragraph\">\n<p>block</p>\n</div></td>"),
            "{html}"
        );
    }

    #[test]
    fn list_text_keeps_its_indentation_when_a_line_is_dropped() {
        // Expected text from Asciidoctor 2.0.26. The dropped lines count
        // towards the common indent.
        for (text, expected) in [
            ("line one\n  {nope} x\n  line three", "line one\nline three"),
            ("{nope} one\n  two\n  three", "two\nthree"),
            ("one\n  {nope}\n    two\n   three", "one\n  two\n three"),
            ("one\n// c\n  {nope}\n  z\n   y", "one\nz\n y"),
            ("one\n      a\n  {nope}\n      b", "one\n    a\n    b"),
            ("one\n    a\n  {empty}\n  {nope}\n   b", "one\n  a\n\n b"),
        ] {
            for marker in ["* ", ". ", "t:: "] {
                let html = crate::convert(&format!(
                    ":attribute-missing: drop-line\n\n{marker}{text}\n"
                ));
                assert!(
                    html.contains(&format!("<p>{expected}</p>")),
                    "{marker}{text}\n{html}"
                );
            }
        }
    }

    #[test]
    fn cellbgcolor_value_is_escaped() {
        // `cellbgcolor` is document-controlled and lands inside a quoted
        // attribute, so a stray `"` must be escaped rather than break out and
        // inject markup (cf. `author_name_and_email_are_escaped`).
        let html = crate::convert(":cellbgcolor: red\" onmouseover=\"alert(1)\n\n|===\n|a\n|===\n");
        assert!(
            html.contains("style=\"background-color: red&quot; onmouseover=&quot;alert(1);\""),
            "{html}"
        );
        assert!(!html.contains("onmouseover=\"alert"), "{html}");
    }

    #[test]
    fn zero_width_column_specifier_keeps_the_default_width() {
        // `asciidoc-parser` clamps a `0` width specifier to the default width
        // of 1, so `cols="0,0"` behaves like `cols="1,1"` — an even
        // 50/50 split.
        let html = crate::convert("[cols=\"0,0\"]\n|===\n|a |b\n|===\n");
        assert_eq!(html.matches("<col style=\"width: 50%;\">").count(), 2);
    }

    #[test]
    fn split_blank_lines_matches_ruby_split_semantics() {
        // Interior blank lines split into paragraphs; a trailing blank line is
        // dropped, mirroring Ruby's `String#split(/\n{2,}/)`.
        use super::split_blank_lines;
        assert_eq!(split_blank_lines("a\n\nb").collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(
            split_blank_lines("a\n\n\nb\n\n").collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(split_blank_lines("solo").collect::<Vec<_>>(), ["solo"]);
    }

    #[test]
    fn empty_asciidoc_cell_renders_an_empty_content_div() {
        // An AsciiDoc (`a`) cell with no content still gets its `content`
        // wrapper — and the nested render returns the empty string.
        let html = crate::convert("|===\na|\n|===\n");
        assert!(
            html.contains(
                "<td class=\"tableblock halign-left valign-top\"><div class=\"content\"></div></td>"
            ),
            "{html}"
        );
    }

    /// A minimal, document-less [`Renderer`] for exercising a single helper in
    /// isolation. Every field takes its neutral default; call the method under
    /// test and inspect [`Renderer::out`].
    fn bare_renderer<'a>(
        document: &'a Document,
        files: &'a super::FileReader,
    ) -> super::Renderer<'a> {
        super::Renderer {
            out: String::new(),
            header: None,
            custom_stylesheet: None,
            standalone: false,
            toc_mode: super::TocMode::Disabled,
            toc_html: String::new(),
            cell_toc: None,
            attributes: Attributes::of(document),
            parse_attributes: Attributes::of(document),
            pending_entries: vec![],
            locked: HashSet::new(),
            source_highlighter: None,
            default_icontype: "png",
            svg_below_secure: false,
            files,
            image_targets: None,
            source_locations: false,
        }
    }

    #[test]
    fn unsupported_block_emits_a_visible_placeholder_comment() {
        // `unsupported` is the documented forward-compat fallback for a
        // construct the renderer does not handle (see ARCHITECTURE.md). No
        // document currently reaches it — every parser block context is either
        // handled or dropped — so its contract is pinned here directly: a
        // single well-formed HTML comment naming the offending context.
        let document = crate::load("");
        let files = crate::Options::new().file_reader(std::sync::Arc::default());
        let mut renderer = bare_renderer(&document, &files);
        renderer.unsupported("mystery");
        assert_eq!(
            renderer.out,
            "<!-- asciidoc-html5: unsupported block context 'mystery' -->\n"
        );
    }

    #[test]
    fn dispatching_a_bare_list_item_takes_the_unsupported_fallback() {
        // `block`'s final `other =>` arm is the forward-compat fallback for a
        // block variant with no dedicated renderer. A document never presents
        // one at top level — a `ListItem`, for instance, is only reached
        // through its parent list — so dispatch one directly to
        // exercise the arm, the
        // same way `dlist_narrowing_helpers_handle_both_arms` drives a path a
        // real document never reaches.
        use asciidoc_parser::{blocks::FindBlocks, Parser};

        let mut parser = Parser::default();
        let doc = parser.parse("* bullet\n");
        let list = doc.child_blocks().next().unwrap();
        let item = list.child_blocks().next().unwrap();

        let document = crate::load("");
        let files = crate::Options::new().file_reader(std::sync::Arc::default());
        let mut renderer = bare_renderer(&document, &files);
        renderer.block(item);
        assert!(
            renderer
                .out
                .contains("asciidoc-html5: unsupported block context"),
            "{}",
            renderer.out
        );
    }

    #[test]
    fn list_item_ignores_a_non_list_item_block() {
        // `list_item` is only ever handed a `ListItem`; its narrowing guard
        // returns without output for any other block. Hand it a paragraph to
        // exercise that `else` branch directly.
        use asciidoc_parser::{blocks::FindBlocks, Parser};

        let mut parser = Parser::default();
        let doc = parser.parse("just a paragraph\n");
        let paragraph = doc.child_blocks().next().unwrap();

        let document = crate::load("");
        let files = crate::Options::new().file_reader(std::sync::Arc::default());
        let mut renderer = bare_renderer(&document, &files);
        renderer.list_item(paragraph, None);
        assert!(renderer.out.is_empty(), "{}", renderer.out);
    }

    // `Options::source_locations` (#339): opt-in `data-source-line` attributes
    // on each block's outermost container element. Kept as plain functions in
    // this module (not a nested `mod source_locations`) so the CI coverage
    // tooling, which recognizes test code per-file by this module, excludes
    // them the same way it does every other test here.

    fn with_source_locations(source: &str) -> String {
        convert_with(source, &Options::new().source_locations(true))
    }

    #[test]
    fn source_locations_off_by_default() {
        let html = convert("= Doc\n\nHello world.");
        assert!(!html.contains("data-source-line"), "{html}");
    }

    /// One case per block-wrapper kind `Options::source_locations` touches:
    /// the AsciiDoc `source` and a snippet the rendered `content()` must
    /// contain when the flag is on. Kept as table-driven data (rather than
    /// one `#[test]` per case) so covering every call site doesn't multiply
    /// the number of test functions -- see
    /// [`every_wrapper_carries_its_source_line`].
    const SOURCE_LOCATION_WRAPPER_CASES: &[(&str, &str, &str)] = &[
        (
            "paragraph (first)",
            "= Doc\n\nFirst paragraph.\n\nSecond paragraph.",
            "<div class=\"paragraph\" data-source-line=\"3\">\n<p>First paragraph.</p>\n</div>",
        ),
        (
            "paragraph (second)",
            "= Doc\n\nFirst paragraph.\n\nSecond paragraph.",
            "<div class=\"paragraph\" data-source-line=\"5\">\n<p>Second paragraph.</p>\n</div>",
        ),
        (
            "id and role precede the source line",
            "[#p1.lead]\nA paragraph.",
            "<div id=\"p1\" class=\"paragraph lead\" data-source-line=\"1\">",
        ),
        (
            "discrete heading (no wrapping div)",
            "= Doc\n\n[discrete]\n== Discrete Heading",
            "<h2 id=\"_discrete_heading\" class=\"discrete\" data-source-line=\"3\">Discrete Heading</h2>",
        ),
        (
            "preamble",
            "= Doc\n\nPreamble text.\n\n== Section\n\nBody.",
            "<div id=\"preamble\" data-source-line=\"3\">",
        ),
        ("ulist", "* one\n* two", "<div class=\"ulist\" data-source-line=\"1\">"),
        (
            "olist",
            ". one\n. two",
            "<div class=\"olist arabic\" data-source-line=\"1\">",
        ),
        (
            "colist",
            "----\ncode <1>\n----\n\n<1> first",
            "<div class=\"colist arabic\" data-source-line=\"5\">",
        ),
        (
            "dlist (labeled)",
            "CPU:: brain",
            "<div class=\"dlist\" data-source-line=\"1\">",
        ),
        (
            "dlist (qanda)",
            "[qanda]\nWhat?:: This.",
            "<div class=\"qlist qanda\" data-source-line=\"1\">",
        ),
        (
            "dlist (horizontal)",
            "[horizontal]\nCPU:: brain",
            "<div class=\"hdlist\" data-source-line=\"1\">",
        ),
        (
            "table",
            "|===\n|a |b\n|===",
            "<table class=\"tableblock frame-all grid-all stretch\" data-source-line=\"1\">",
        ),
        (
            "admonition",
            "NOTE: A note.",
            "<div class=\"admonitionblock note\" data-source-line=\"1\">",
        ),
        (
            "image",
            "image::photo.png[]",
            "<div class=\"imageblock\" data-source-line=\"1\">",
        ),
        (
            "video",
            "video::movie.mp4[width=640]",
            "<div class=\"videoblock\" data-source-line=\"1\">",
        ),
        (
            "audio",
            "audio::podcast.mp3[]",
            "<div class=\"audioblock\" data-source-line=\"1\">",
        ),
        (
            "toc::[] macro",
            "= Doc\n:toc: macro\n\nIntro.\n\ntoc::[]\n\n== Section One\n\nx",
            "<div id=\"toc\" class=\"toc\" data-source-line=\"6\">",
        ),
        (
            "thematic break",
            "before\n\n'''\n\nafter",
            "<hr data-source-line=\"3\">",
        ),
        (
            "page break",
            "before\n\n<<<\n\nafter",
            "<div style=\"page-break-after: always;\" data-source-line=\"3\"></div>",
        ),
        (
            "AsciiDoc table cell inherits the setting",
            "|===\na|\nCell paragraph.\n|===",
            "<div class=\"paragraph\" data-source-line=\"3\">\n<p>Cell paragraph.</p>\n</div>",
        ),
        (
            "open block",
            "--\ntext in open block\n--",
            "<div class=\"openblock\" data-source-line=\"1\">",
        ),
        (
            "sidebar",
            "****\nContent here.\n****",
            "<div class=\"sidebarblock\" data-source-line=\"1\">",
        ),
        (
            "example",
            "====\nContent here.\n====",
            "<div class=\"exampleblock\" data-source-line=\"1\">",
        ),
        (
            "collapsible example (<details>)",
            "[%collapsible]\n====\nContent here.\n====",
            "<details data-source-line=\"1\">",
        ),
        (
            "quote",
            "[quote]\nFamous quote.",
            "<div class=\"quoteblock\" data-source-line=\"1\">",
        ),
        (
            "verse",
            "[verse]\nFamous verse.",
            "<div class=\"verseblock\" data-source-line=\"1\">",
        ),
        (
            "abstract",
            "[abstract]\nA concise overview.",
            "<div class=\"quoteblock abstract\" data-source-line=\"1\">",
        ),
        (
            "listing block",
            "----\ncode\n----",
            "<div class=\"listingblock\" data-source-line=\"1\">",
        ),
        (
            "literal block",
            "....\nlit\n....",
            "<div class=\"literalblock\" data-source-line=\"1\">",
        ),
        (
            "source block",
            "[source,ruby]\n----\ndef x\nend\n----\n",
            "<div class=\"listingblock\" data-source-line=\"1\">",
        ),
        (
            "stem block",
            "[stem]\n++++\nx = y^2\n++++\n",
            "<div class=\"stemblock\" data-source-line=\"1\">",
        ),
    ];

    #[test]
    fn every_wrapper_carries_its_source_line() {
        for (name, source, expected) in SOURCE_LOCATION_WRAPPER_CASES {
            let html = with_source_locations(source);
            assert!(
                content(&html).contains(expected),
                "case {name:?}: expected {expected:?} in {html}"
            );
        }
    }

    #[test]
    fn section_wrapper_carries_the_line_but_not_the_heading() {
        let html = with_source_locations("= Doc\n\n== Section\n\nBody.");
        let body = content(&html);
        assert!(
            body.contains("<div class=\"sect1\" data-source-line=\"3\">"),
            "{body}"
        );
        // The heading itself keeps only its id -- no `data-source-line` --
        // since the wrapping `<div>` is the section's outermost container.
        assert!(body.contains("<h2 id=\"_section\">Section</h2>"), "{body}");
    }

    #[test]
    fn hostile_values_stay_inside_their_attributes() {
        // The document of issue #422.
        let html = convert(concat!(
            "= Gaps\n:toc:\n:stem:\n",
            ":eqnums: none\" } }); alert(1); ({ a: { b: { c: \"\n",
            ":asset-uri-scheme: x\" onload=\"alert(2)\n\n",
            "[id=\"s\\\"><img src=x onerror=alert(3)>\"]\n== Sec\n\n",
            "[role=\"r\\\"><img src=x onerror=alert(4)>\"]\n|===\n|a\n|===\n\n",
            "[float=\"f\\\"><img src=x onerror=alert(5)>\"]\n|===\n|a\n|===\n\n",
            "video::v.mp4[width=\"1\\\" onloadstart=\\\"alert(6)\",",
            "poster=\"p\\\" onerror=\\\"alert(7)\"]\n\n",
            "audio::a\\\" onerror=\\\"alert(8).mp3[]\n\n",
            "[x\"onmouseover=\"alert(9)]\n* item\n\n",
            "stem:[x]",
        ));

        // Every `"` of a payload is escaped, so none of them ends its
        // attribute.
        let hits: Vec<&str> = html.lines().filter(|l| l.contains("alert(")).collect();
        assert_eq!(
            hits,
            [
                "<li><a href=\"#s&quot;><img src=x onerror=alert(3)>\">Sec</a></li>",
                "<h2 id=\"s&quot;><img src=x onerror=alert(3)>\">Sec</h2>",
                "<table class=\"tableblock frame-all grid-all stretch \
                 r&quot;><img src=x onerror=alert(4)>\">",
                "<table class=\"tableblock frame-all grid-all stretch \
                 f&quot;><img src=x onerror=alert(5)>\">",
                "<video src=\"v.mp4\" width=\"1&quot; onloadstart=&quot;alert(6)\" \
                 poster=\"p&quot;%20onerror=&quot;alert(7)\" controls>",
                "<audio src=\"a/&quot;%20onerror=/&quot;alert(8).mp3\" controls>",
                "<div class=\"ulist x&quot;onmouseover=&quot;alert(9)\">",
                "<ul class=\"x&quot;onmouseover=&quot;alert(9)\">",
            ]
        );
    }

    #[test]
    fn quotes_in_embeds_and_other_lists_are_escaped() {
        let html = convert("video::a\"b/c\"d[vimeo,height=\"1\\\"2\",start=\"3\\\"4\"]");
        assert!(html.contains(
            "<iframe height=\"1&quot;2\" src=\"https://player.vimeo.com/video/\
                 a&quot;b?h=c&quot;d#at=3&quot;4\""
        ));

        let html = convert("video::a\"b[youtube,theme=\"c\\\"d\"]");
        assert!(html
            .contains("src=\"https://www.youtube.com/embed/a&quot;b?rel=0&amp;theme=c&quot;d\""));

        let html = convert("video::v.mp4[preload=\"a\\\"b\",end=\"1\\\"2\"]");
        assert!(html.contains("<video src=\"v.mp4#t=,1&quot;2\" controls preload=\"a&quot;b\">"));

        let html = convert("[x\"y]\n. a");
        assert!(html.contains("<div class=\"olist x&quot;y\">\n<ol class=\"x&quot;y\">"));

        let html = convert("[x\"y]\na:: b");
        assert!(html.contains("<div class=\"dlist x&quot;y\">"));
    }

    #[test]
    fn block_image_values_are_not_escaped_twice() {
        // The parser escapes the `&` of a value that comes from an attribute
        // entry, but not one in the macro itself. Asciidoctor writes both as
        // they are.
        let u = ":u: http://x/a.svg?b=1&c=2\n:w: d&e\n\n";
        let html = convert(&format!(
            "{u}image::{{u}}[A,\"{{w}}\",\"{{w}}\",link=\"{{u}}\",window=\"{{w}}\"]"
        ));
        assert!(html.contains(
            "<a class=\"image\" href=\"http://x/a.svg?b=1&amp;c=2\" target=\"d&amp;e\">\
             <img src=\"http://x/a.svg?b=1&amp;c=2\" alt=\"A\" \
             width=\"d&amp;e\" height=\"d&amp;e\"></a>"
        ));

        let html = convert("image::http://x/a.png?b=1&c=2[A]");
        assert!(html.contains("<img src=\"http://x/a.png?b=1&c=2\" alt=\"A\">"));

        let html = convert(":imagesdir: http://x/d&e\n\nimage::a.png[A]");
        assert!(html.contains("<img src=\"http://x/d&amp;e/a.png\" alt=\"A\">"));

        let html = convert_with(
            &format!("{u}image::{{u}}[A,opts=interactive,fallback=\"{{u}}\"]"),
            &Options::new().safe_mode(SafeMode::Safe),
        );
        assert!(html.contains(
            "<object type=\"image/svg+xml\" data=\"http://x/a.svg?b=1&amp;c=2\">\
             <img src=\"http://x/a.svg?b=1&amp;c=2\" alt=\"A\"></object>"
        ));
    }

    #[test]
    fn other_values_are_not_escaped_twice() {
        // Each value comes from an attribute entry, where the parser has
        // already escaped the `&`.
        let page = |extra: &str| {
            let source = format!(
                concat!(
                    "= T\n:v: a&b\n:lang: a&b\n:toc: left\n:toc-class: a&b\n:css-signature: a&b\n",
                    ":max-width: a&b\n:linkcss:\n:stylesheet: a&b.css\n:iconsdir: http://x/a&b\n",
                    ":iconfont-cdn: http://x/a&b\n:highlightjsdir: http://x/a&b\n",
                    ":highlightjs-theme: a&b\n:highlightjs-languages: a&b\n",
                    ":prettifydir: http://x/a&b\n:prettify-theme: a&b\n{}\n\n",
                    "[id=\"{{v}}\",role=\"{{v}}\"]\n== S\n\nNOTE: x\n\n",
                    "[start=\"{{v}}\"]\n. x\n\n",
                    "[source,\"{{v}}\",linenums,start=\"{{v}}\"]\n----\nx <1>\n----\n<1> a\n\n",
                    "[horizontal,labelwidth=\"{{v}}\"]\na:: b\n\n",
                    "video::v.mp4[float=\"{{v}}\",align=\"{{v}}\"]\n\n",
                    "image::a.png[float=\"{{v}}\",align=\"{{v}}\",role=\"{{v}}\"]\n",
                ),
                extra
            );

            // `Secure`, the default, ignores `icons` and `source-highlighter`.
            convert_with(&source, &Options::new().safe_mode(SafeMode::Safe))
        };

        let html = page(":icons:\n:source-highlighter: highlightjs");
        assert_eq!(html.matches("&amp;amp;").count(), 0);
        assert!(html.contains("<img src=\"http://x/a&amp;b/note.png\" alt=\"Note\">"));
        assert!(html.contains("<td><img src=\"http://x/a&amp;b/callouts/1.png\" alt=\"1\"></td>"));
        assert!(html.contains("href=\"http://x/a&amp;b/styles/a&amp;b.min.css\""));
        assert!(html.contains("<script src=\"http://x/a&amp;b/languages/a&amp;b.min.js\">"));

        let html = page(":icons: font\n:source-highlighter: prettify");
        assert_eq!(html.matches("&amp;amp;").count(), 0);
        assert!(html.contains("<link rel=\"stylesheet\" href=\"http://x/a&amp;b\">"));
        assert!(
            html.contains("<link rel=\"stylesheet\" href=\"http://x/a&amp;b/a&amp;b.min.css\">")
        );
        assert!(html.contains("<script src=\"http://x/a&amp;b/run_prettify.min.js\">"));
        assert!(html.contains("<pre class=\"prettyprint highlight linenums:a&amp;b\">"));
    }

    #[test]
    fn quotes_in_block_image_values_are_escaped() {
        let html =
            convert("image::a\"b.png[A,\"1\\\"2\",\"3\\\"4\",link=\"c\\\"d\",window=\"e\\\"f\"]");
        assert!(html.contains(
            "<a class=\"image\" href=\"c&quot;d\" target=\"e&quot;f\">\
             <img src=\"a&quot;b.png\" alt=\"A\" \
             width=\"1&quot;2\" height=\"3&quot;4\"></a>"
        ));
    }

    #[test]
    fn media_urls_are_not_escaped_twice() {
        // The parser escapes the `&` of a value that comes from an attribute
        // entry, but not one in the macro itself. Asciidoctor writes both as
        // they are.
        let html = convert(":u: http://x/v?a=1&b=2\n\nvideo::{u}[]\n\naudio::http://x/v?a=1&b=2[]");
        assert!(html.contains("<video src=\"http://x/v?a=1&amp;b=2\""));
        assert!(html.contains("<audio src=\"http://x/v?a=1&b=2\""));
    }

    #[test]
    fn asset_uri_scheme_and_eqnums_take_known_values_only() {
        let page = |scheme: &str, eqnums: &str| {
            convert(&format!(
                "= T\n:stem:\n:asset-uri-scheme: {scheme}\n:eqnums: {eqnums}\n\nx"
            ))
        };

        for (scheme, expected) in [("http", "http:"), ("HTTPS", "HTTPS:"), ("ftp", "https:")] {
            let html = page(scheme, "none");
            assert!(html.contains(&format!("<script src=\"{expected}//cdnjs.cloudflare.com/")));
        }

        for (eqnums, expected) in [
            ("none", "none"),
            ("all", "all"),
            ("AMS", "AMS"),
            ("x", "AMS"),
        ] {
            let html = page("https", eqnums);
            assert!(html.contains(&format!("autoNumber: \"{expected}\"")));
        }
    }
}
