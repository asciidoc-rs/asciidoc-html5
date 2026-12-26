# HTML5 renderer architecture

This document sketches the architecture of the `asciidoc-html5` renderer: how it
consumes the parse tree produced by
[`asciidoc-parser`](https://crates.io/crates/asciidoc-parser) and turns it into
an HTML5 document compatible with Asciidoctor's default `html5` backend. It
describes the baseline that exists today and the shape the full renderer grows
into.

The companion code lives in [`src/renderer.rs`](src/renderer.rs) (the walker)
and [`src/html.rs`](src/html.rs) (attribute/escaping helpers), with the public
entry points in [`src/lib.rs`](src/lib.rs).

## Scope and the guiding principle

The single most important architectural fact is this:

> **The parser does inline. This crate does blocks.**

`asciidoc-parser` builds a structured **inline AST** for each block's content at
parse time, then immediately folds it to HTML through its default
[`HtmlInlineRenderer`] and caches the result. By the time we hold a [`Document`],
every block's content and every title is **already an Asciidoctor-compatible
inline HTML fragment** — `<strong>`, `<em>`, `<code>`, `<a href>`, `<mark>`,
resolved cross references, escaped special characters, and so on — delivered as
a finished `&str` ([`Content::rendered`], surfaced on blocks as
[`IsBlock::rendered_content`]). The inline AST itself exists inside the
parser ([`Content::inlines`]); this crate never walks it directly, only the
HTML it folds to.

So this crate never parses or formats inline markup. Its whole job is to emit the
**block-level scaffolding** — the nested `<div class="…">` structure Asciidoctor
wraps around those fragments — by visiting the document's blocks in order.

Two consequences:

- If we ever want a non-HTML backend (DocBook, a diffing renderer, …), the lever
  is the parser's [`InlineRenderer`] trait, set *before* parsing via
  `Parser::with_inline_renderer`. It is not something this crate can retrofit
  onto an already-parsed `Document`.
- We must still HTML-escape the few strings *we* place into markup ourselves —
  attribute values like ids, roles, and image `alt`/`src`. Block content and
  titles are already escaped by the parser and are emitted verbatim.

## The pipeline

```
source ──► Parser::parse ──► Document ──► convert_document ──► HTML5 string
           (asciidoc-parser)            (this crate)
```

- [`convert`] is the convenience path: parse with a default [`Parser`], then
  render. `Parser::parse` also resolves cross references against the document's
  own catalog, so single-document output needs no extra pass.
- [`Document`] is this crate's own type. It holds the parser's `Document`, to
  which it dereferences, together with the [`Options`] that it was loaded with.
  Rendering reads some images and stylesheets from disk, so it needs a safe mode
  and a base directory. Taking them from the document means that the parse and
  render steps cannot disagree about them.
- [`convert_document`] is the embed path for callers that already hold a
  `Document` (e.g. a future Antora-style generator that parses many files,
  merges catalogs, and calls [`Document::resolve_references`] with a combined
  index before rendering each one). It renders under the document's own options.
  `convert_document_with` replaces only the settings that the parse step does not
  read (`Options::with_render_settings_of`): `standalone`, `stylesheet_content`
  and `source_locations`.
- [`load`]/[`load_file`] are the *load* half — parse only, returning the owned
  `Document` without rendering — so the two steps above the arrow can be
  run separately: `load` then `convert_document`. They exist because the load
  step has to honor [`Options`] (attributes, safe mode, the `include::`/docinfo
  jail), which the bare `asciidoc-parser` [`Parser`] exposes only as scattered
  builder methods; `load`/`load_with` apply the whole `Options` bundle in one
  call, the same seeding [`convert`]/[`convert_with`] perform. By construction
  `convert_document(&load_with(source, options))` equals
  `convert_with(source, options)`.
- [`load_deferred_with`] is the *load* half for a multi-document pipeline (e.g. that
  future Antora-style generator): it applies the same `Options` bundle as
  `load_with` but parses with `Parser::parse_deferred`, so the returned
  `Document` leaves cross-references unresolved. The document retains the
  handlers and attributes its parse was configured with, so
  `Document::resolve_references` needs no `Parser` to re-render an affected
  block's images and paths. Parsing with a hand-built `Parser` instead (and
  converting the result with `Document::from`) silently drops everything
  `Options::apply` seeds, and has no base directory, so `load_deferred_with` is
  the supported seam.

## The walker

Rendering is a recursive descent over the block tree, accumulating into a single
`String` buffer. The design is deliberately small and uniform:

```
render_document(&Document) -> String
  └── Renderer { out: String }
        ├── document()      emit <head>, header, #content, footer skeleton
        ├── header()        <div id="header"> — <h1>, authors, revision
        ├── blocks(Iter)    for each sibling block → block()
        └── block(&Block)   ── THE DISPATCH POINT ──
              ├── Simple  → paragraph() | open_block()/sidebar()/example()/abstract_block() | source() | verbatim()
              ├── Section → section()   → recurses via blocks(nested_blocks())
              ├── Preamble→ preamble()  → recurses
              ├── Break   → break_block()
              ├── RawDelimited → verbatim() (by resolved_context)
              ├── CompoundDelimited → open_block()/sidebar()/example()/abstract_block() (by context_kind + style) → recurses
              ├── Quote   → quote()     → quote/verse, recurses (compound quotes)
              ├── Admonition → admonition() → recurses (compound admonitions)
              ├── Toc     → toc_macro()  (the toc::[] macro placement)
              └── _       → unsupported()  (visible HTML comment)
```

`block()` matches on the [`Block`] enum variant. For delimited blocks whose
variant alone is ambiguous (a `RawDelimitedBlock` is listing *or* literal *or*
passthrough), it dispatches on [`IsBlock::resolved_context`] — the parser's
resolved block "type" string (`"listing"`, `"sidebar"`, `"example"`, …).

Compound blocks (sections, the preamble, the delimited example/sidebar/open
blocks, tables, and later lists) recurse back into `blocks()` over their
[`IsBlock::nested_blocks`]. That is the whole recursion: one dispatch function,
one `nested_blocks` iterator, and the tree walks itself. Adding a construct is
adding one match arm and one `render_*` method.

The `'src` lifetime threads through the walk because several `IsBlock` accessors
borrow `&'src self` (the self-referential-lifetime pattern the parser uses).
`document.nested_blocks()` yields `&'src Block<'src>`, and each block's own
`nested_blocks()` yields the same, so the walker methods are written
`fn block<'src>(&mut self, block: &'src Block<'src>)` and the lifetimes line up
without any cloning.

## Mapping the parse tree to HTML

The target shapes come from Asciidoctor's `html5` backend, cross-checked against
the pinned test suite in [`ref/asciidoctor/test`](../ref/asciidoctor) and the
language docs in [`ref/asciidoc-lang`](../ref/asciidoc-lang). The table below is
the working map; **✅ = wired up in the baseline**, ⬜ = next phases.

| Parse node | `resolved_context` | HTML shape (Asciidoctor `html5`) | |
|---|---|---|---|
| `Block::Simple` (Paragraph) | `paragraph` | `<div class="paragraph"><p>…</p></div>` | ✅ |
| `Block::Simple` (Paragraph, `[open]`) | `open` | `<div class="openblock"><div class="content">…</div></div>` | ✅ |
| `Block::Simple` (Paragraph, `[abstract]`) | `paragraph` | `<div class="quoteblock abstract">[<div class="title">…</div>]<blockquote>…</blockquote></div>` | ✅ |
| `Block::Simple` (Listing) | `listing` | `<div class="listingblock"><div class="content"><pre>…</pre></div></div>` | ✅ |
| `Block::Simple` (Source) | `listing` | `<div class="listingblock"><div class="content"><pre class="highlight"><code class="language-…">…</code></pre></div></div>` | ✅ |
| `Block::Simple` (Literal) | `literal` | `<div class="literalblock"><div class="content"><pre>…</pre></div></div>` | ✅ |
| `Block::Section` | `section` | `<div class="sectN"><hM id>…</hM><div class="sectionbody">…</div></div>` | ✅ |
| `Block::Preamble` | `preamble` | `<div id="preamble"><div class="sectionbody">…</div></div>` | ✅ |
| `Block::Break` (Thematic) | `thematic_break` | `<hr>` | ✅ |
| `Block::RawDelimited` | `listing`/`literal` | as listing/literal above | ✅ |
| `Block::RawDelimited` | `pass` | raw passthrough (no wrapper) | ✅ |
| `Block::RawDelimited`/`Simple` (`[comment]`, `////`) | `comment` | *(no output; dropped)*; the style is ignored on any other block | ✅ |
| `Block::List` (Unordered) | `list` | `<div class="ulist"><ul><li><p>…</p></li></ul></div>` | ✅ |
| `Block::List` (Ordered) | `list` | `<div class="olist arabic"><ol class="arabic">…</ol></div>` | ✅ |
| `Block::List` (Description) | `list` | `<div class="dlist"><dl><dt class="hdlist1">…</dt><dd>…</dd></dl></div>` | ✅ |
| `Block::List` (Callout) | `list` | `<div class="colist arabic"><ol>…</ol></div>` (icons: `<table>`) | ✅ |
| `Block::CompoundDelimited` | `example` | `<div class="exampleblock">[<div class="title">Example N. …</div>]<div class="content">…</div></div>` | ✅ |
| `Block::CompoundDelimited` | `sidebar` | `<div class="sidebarblock"><div class="content">[<div class="title">…</div>]…</div></div>` | ✅ |
| `Block::CompoundDelimited` | `open` | `<div class="openblock"><div class="content">…</div></div>` | ✅ |
| `Block::CompoundDelimited` (`[abstract]`) | `open` | `<div class="quoteblock abstract">[<div class="title">…</div>]<blockquote>…</blockquote></div>` | ✅ |
| `Block::Admonition` | `admonition` | `<div class="admonitionblock note"><table><tr><td class="icon">…</td><td class="content">…</td></tr></table></div>` | ✅ |
| `Block::Quote` | `quote` | `<div class="quoteblock"><blockquote>…</blockquote><div class="attribution">…</div></div>` | ✅ |
| `Block::Quote` | `verse` | `<div class="verseblock"><pre class="content">…</pre><div class="attribution">…</div></div>` | ✅ |
| `Block::Media` (Image) | `image` | `<div class="imageblock"><div class="content"><img …></div></div>` | ✅ |
| `Block::Media` (Video/Audio) | `video`/`audio` | `<div class="videoblock"><div class="content"><video …>…</video></div></div>` (self-hosted, plus `youtube`/`vimeo` `<iframe>` embeds); `<div class="audioblock">…<audio …>…</audio>…</div>` | ✅ |
| `Block::Table` | `table` | `<table class="tableblock frame-all grid-all">…` | ✅ |
| `Block::Toc` (`toc::[]`) | `toc` | `<div id="toc" class="toc"><div id="toctitle" class="title">…</div>…</div>` | ✅ |
| `Block::Break` (Page) | `page_break` | `<div style="page-break-after: always;"></div>` | ✅ |
| `Block::DocumentAttribute` | `attribute` | *(no output; updates attribute state)* | ⬜ |

Every wrapper additionally carries the block's `id` and roles when present (see
below), and an optional leading `<div class="title">…</div>` caption.

### Sections

The HTML heading level is the AsciiDoc section level **+ 1** (the doctitle is
level 0 = `<h1>`, so `==` is level 1 = `<h2>`). Only level-1 sections wrap their
body in `<div class="sectionbody">`; deeper levels place children directly after
the heading. Discrete headings ([`SectionType::Discrete`]) render as a bare
`<hN>` with no wrapper. Section ids come from [`SectionBlock::id`] — note that
`Block::id()` does *not* surface the auto-generated section id, only the
`SectionBlock` override does (it falls back to the synthesized `_slug`).

### The document skeleton and header

`document()` branches on the output mode (see [Standalone vs. embedded
output](#standalone-vs-embedded-output)). In **standalone** mode it emits the
full shell: `<!DOCTYPE html>`, `<html lang>`, a `<head>` (charset,
`X-UA-Compatible`, viewport, generator, `<title>`, stylesheet), `<body
class="article">`, the header, `<div id="content">`, the footnotes block, and
the footer.

`header()` emits `<div id="header">` with the `<h1>` doctitle and, when present,
a `<div class="details">` block carrying `<span id="author">` / `<span
id="email">` (numbered for co-authors) and `<span id="revnumber/revdate/
revremark">`, matching the shapes asserted in
[`ref/asciidoctor/test/document_test.rb`](../ref/asciidoctor/test/document_test.rb).

The `<head>`'s `app-name`, `description`, `keywords`, `copyright`, and
`favicon` values are attribute *entries*, so the parser's
`specialcharacters` substitution has already escaped `&`, `<`, and `>` by the
time `convert_document` sees them — but, matching Asciidoctor, it never
escapes a plain `"`. Asciidoctor's own `html5.rb` interpolates these values
into their `content="…"`/`href="…"` attributes with no further escaping, so a
document with e.g. `:app-name: bar"baz` can break out of the attribute in
Asciidoctor's own output. This crate diverges deliberately: `convert_document`
runs each of these five values through `escape_quote` (a quote-only pass —
escaping `&`, `<` and `>` as well would double-escape the entities
`specialcharacters` already produced) before interpolating it. This is hardening, not a closed
security boundary — a document author who controls these attributes already
has strictly stronger injection tools (passthroughs) available in any safe
mode, since safe mode gates file/network access, not HTML output — but
escaping is free (these values are not expected to carry a literal `"`) and
closes an easy, easy-to-miss injection vector. See
[#318](https://github.com/asciidoc-rs/asciidoc-html5/issues/318). The author
names in `<meta name="author">` get the same quote-only pass. Before that they
are prepared as for the byline, and any live tags (from a `pass:` macro, say) are
removed, as Asciidoctor does.

### Footnotes

`footnotes()` emits the document-level `<div id="footnotes">` block — an `<hr>`
followed by one `<div class="footnote" id="_footnotedef_N">` per registered
footnote, each linking back to its inline reference — whenever the document has
footnotes and they are not suppressed by `nofootnotes`. It runs in *both* the
standalone (between `#content` and the footer) and embedded paths, matching
Asciidoctor's `convert_string_to_embedded`. The inline `<sup>` references
themselves are produced by the parser's inline HTML fold; the footnote
definitions come from `Document::catalog().footnotes()`, whose `text` is an
already-substituted (and, once references resolve, cross-reference-resolved)
inline fragment emitted verbatim.

### Standalone vs. embedded output

`render_document` takes a `standalone: bool`. When it is `false`, `document()`
delegates to `embedded_document()`, which emits **body-only** output: the block
walk with no `<!DOCTYPE>`/`<head>`/`<body>` shell, no stylesheet, and no
`#header`/`#content`/`#footer` frame — the converted body ready to drop into a
surrounding template. The doctitle appears as a bare `<h1>` (never the `#header`
`<div>`, and never the author/revision details) only when the `showtitle`
attribute is set. The block-walk methods (`blocks`/`block`/`paragraph`/…) are
shared unchanged between the two modes.

The mode follows Asciidoctor's `:standalone` option, threaded in through
`Options`. `Options` carries `standalone: Option<bool>` (`None` = defer to the
entry point): the **string** entry points (`convert`, `convert_with`,
`load` followed by `convert_document`) default to embedded, and the **file** entry points
(`convert_file*`, which pre-fill the default with `Options::default_standalone`)
default to standalone. `Options::standalone(bool)` sets it explicitly. The `adoc` CLI sets it explicitly too — standalone by default,
embedded under `-e`/`--embedded` — matching Asciidoctor's command, which is
standalone even when piping. Embedded output emits no stylesheet, so the
`copycss` file copy is suppressed in that mode.

The mode also decides which attributes a document starts with, so
`Options::apply` seeds them at parse time: `embedded` (locked) and `notitle` for
embedded output, and `copycss`, `iconfont-remote`, `stylesheet` and `webfonts` for
a standalone document. `HeaderState` puts the last four back when a document that
was loaded for embedded output is rendered as a standalone one.

`HeaderState::show_title` works out whether the title shows by replaying the
`showtitle` and `notitle` entries in the header over what the `Options` say. The
parser always treats the two as opposites, while Asciidoctor pairs those from the
API only for embedded output.

## Content models, ids, roles, titles

- **Content models.** [`ContentModel`] tells us *how* a block carries content:
  `Simple`/`Verbatim`/`Raw` blocks expose text via `rendered_content()`;
  `Compound` blocks expose children via `nested_blocks()`; `Empty` blocks
  (images, breaks) carry neither; `Table` is its own fixed structure. The
  renderer keys most leaf-vs-container decisions off the variant, but the content
  model is the fallback signal for generically handling unknown block styles.
- **Ids and roles.** [`IsBlock::id`] and [`IsBlock::roles`] are uniform across
  blocks. Roles map to extra HTML `class` tokens (Asciidoctor's convention), so
  `[.lead]` on a paragraph yields `<div class="paragraph lead">`. Assembled by
  `html::id_attribute` / `html::class_attribute`.
- **Titles and captions.** [`IsBlock::title`] returns the substituted title;
  captionable blocks also expose [`IsBlock::caption`] (a ready-made prefix like
  `"Example 1. "`) and [`IsBlock::number`]. Title placement differs by block:
  inside the wrapper before `<p>`/`<pre>` for paragraphs and verbatim blocks;
  after `<div class="content">` for images; first child for example/sidebar/open.
- **Source locations (opt-in).** With [`Options::source_locations`] enabled,
  every block's outermost container element additionally carries a
  `data-source-line="<n>"` attribute, taken from
  [`HasSpan::span`]`.line()`. This is off by default (Asciidoctor's own
  converters carry no such attribute), so it never affects output parity; it
  exists for tooling that maps rendered blocks back to their source line (see
  [#339](https://github.com/asciidoc-rs/asciidoc-html5/issues/339)). Assembled
  by `html::source_line_attribute` and threaded through `Renderer` (and, for a
  nested AsciiDoc table cell, `CellRenderConfig`) as `source_locations`.

## Escaping model

- Block **content** (`rendered_content()`) and **titles** (`title()`) are
  already HTML with substitutions applied — emitted verbatim.
- Values **this crate** injects into attributes, such as ids, roles and
  addresses, get only their `"` escaped, with `html::escape_quote`. The parser has
  already escaped the other special characters of a value that comes from an
  attribute entry.
- `asset-uri-scheme` and `eqnums` are limited to the values that work. `eqnums`
  goes into a script, where HTML escapes have no effect.
- Verbatim block bodies are emitted inside `<pre>` with their literal line breaks
  preserved and no added surrounding whitespace, so the rendered text is
  byte-faithful.

## Document attributes

Several skeleton decisions depend on document attributes — `lang`, `doctype`
(→ `<body class>`), `sectnums`, `icons`, `source-highlighter`, `nofooter`,
`notitle`/`noheader`, `docdatetime` (the footer's "Last updated" text). As of
`asciidoc-parser` 0.19 these are readable directly from a `Document` via
[`Document::attribute_value`] / [`Document::has_attribute`] /
[`Document::is_attribute_set`], so `convert_document(&Document)` is fully
self-contained. The baseline reads `lang` and `doctype` from those accessors
(defaulting to Asciidoctor's `en` / `article`) and gates the header, the doctitle
`<h1>`, and the footer on `noheader` / `notitle` / `nofooter` in standalone
output. In embedded output the doctitle `<h1>` is instead gated on `showtitle`
(see [Standalone vs. embedded output](#standalone-vs-embedded-output)). The
`<body class>` now carries the TOC
classes Asciidoctor appends for a side-column TOC (`toc2 toc-left` /
`toc2 toc-right`).

### Attributes that change in the body

Those accessors report each value as of the *end* of the document. Asciidoctor
converts with the values the header leaves, and replays each attribute entry in
the body as it reaches the block that follows it. `attributes.rs` reproduces
that:

- `HeaderState` holds the values as of the end of the header, which the
  `<head>`, the header, the `max-width` style and the leading TOC use. Only a
  document whose body changes an attribute needs more than the accessors: for
  that one, the header is parsed again on its own, because `asciidoc-parser` does
  not expose the values at that point.
- `Attributes` is a layer of values over a document or over another layer. The
  renderer reads block-level attributes (`imagesdir`, `icons`, `sectanchors`, …)
  from a layer that it updates at each `Block::DocumentAttribute`. The footer
  reads the same layer after the body. An AsciiDoc table cell adds a layer over
  its parent's, which copies no values.

Known limitations:

- `asciidoc-parser` refuses some attributes in the body that Asciidoctor accepts
  there, such as `version-label`, `last-update-label` and `toc-title`, and warns
  about them. Such an entry has no effect.
- An entry attached to a list item with a list continuation, outside of a
  delimited block, takes effect from the start of the list, because that is where
  `asciidoc-parser` puts it in the block tree.
- A document from a caller's own `Parser` (`Document::from`) comes without its
  `Options`. An attribute that has a default from the
  API, that the header does not set and that the body changes has no value until
  the body sets it. An AsciiDoc table cell that sets and then unsets an attribute
  that the API unsets does set it. An attribute that the API locks is recognized
  only if the last entry for it in the body assigns another value than the locked
  one. A document from the `load` functions has none of these limits.

### Syntax highlighting (`source-highlighter`)

The two *client-side* highlighters — `highlightjs` (aka `highlight.js`) and
`prettify` — are rendered. They do no server-side tokenizing, so honoring them is
purely a matter of CSS classes on each source block's `<pre>`/`<code>` (e.g.
`highlightjs highlight` / `prettyprint highlight`, and the `hljs` /
`linenums` classes) plus the CDN `<link>` in `<head>` and `<script>` before
`</body>` that load the highlighter — matching Asciidoctor's `HighlightJsAdapter`
/ `PrettifyAdapter`, and adding no new dependency. The `Highlighter` enum in
`renderer.rs` resolves the active highlighter once from `source-highlighter`, and
`Highlighter::from_attributes` / `highlighter_head` / `highlighter_footer` carry the
`highlightjsdir`/`highlightjs-theme`/`highlightjs-languages` and
`prettifydir`/`prettify-theme` attributes. The *server-side* highlighters
(`coderay`, `pygments`, `rouge`), which emit tokenized `<span>` markup, are **not
planned**: reproducing their per-language tokenizer output byte-for-byte would
mean either an in-process highlighter (a heavy dependency this library's
`asciidoc-parser`-only constraint forbids) or shelling out, so a source block
that requests one keeps its default unhighlighted shape. Nothing keys off the
`coderay`/`pygments`/`rouge` names — no highlighter stylesheet is linked,
embedded, or copied (a deliberate divergence from Asciidoctor, which links and
copies `coderay-asciidoctor.css` for the CodeRay spans it emits and this crate
does not).

Because a highlighter emits `<link>`/`<script>` tags whose origin a document
`highlightjsdir`/`prettifydir` can steer, enabling one is safe-mode gated: at
`Server` and above a *document-set* `:source-highlighter:` is locked to unset in
[`Options::apply`](Options) (mirroring Asciidoctor's `attr_overrides['source-
highlighter'] ||= nil`), so only a trusted API/CLI `-a source-highlighter=…`
opt-in can turn one on — which is still honored under `Secure`, matching
Asciidoctor 2.0.26. This is the document-lock half of
[#45](https://github.com/asciidoc-rs/asciidoc-html5/issues/45).

The `doctype` attribute is normally pinned to `article` — the only structural
doctype this renderer models — and locked against the document. The one value a
caller can select through [`Options::doctype`] is `inline`: `document()` then
takes the `inline_document` path, emitting only the *first* block's inline
content (a paragraph, verbatim, or raw block) with no block wrapper and no
document shell, matching Asciidoctor's inline doctype. `Options::apply` also
seeds two processor-version intrinsics documents use for `ifdef`-based toolchain
detection: `asciidoctor-version` (the Asciidoctor release this crate targets for
parity) and `asciidoc-html5-version` (this crate's own version, from Cargo build
metadata).

## Safe mode and the default stylesheet

The [safe mode](https://docs.asciidoctor.org/asciidoc/latest/safe-modes/) is a
conversion setting rather than a block construct, but it reaches the renderer
through document attributes, so it fits the same self-contained model. `Options`
carries the `SafeMode` (defaulting to `Secure`, Asciidoctor's API default) and,
in `Options::apply`, seeds it onto the parser with `Parser::with_safe_mode` —
which also populates the `safe-mode-level` / `safe-mode-name` / `safe-mode-<name>`
intrinsic attributes a document can reference. The `adoc` CLI overrides the
default to `Unsafe` (Asciidoctor's CLI default), exposed as `-S`/`--safe-mode`.

The safe mode's one rendered effect today is whether the default stylesheet is
*linked* (`<link href="./asciidoctor.css">`) or *embedded* (`<style>…`). Matching
Asciidoctor's `document.rb`, `Options::apply` force-sets `linkcss` (locked, via
`ModificationContext::ApiOnly`) under `Secure` unless the caller supplied
`linkcss` themselves — so a document `:linkcss!:` cannot re-enable embedding under
`Secure`, but an API-level `linkcss` unset can. The renderer's `links_stylesheet`
then decides from the resolved state: an explicit `linkcss` wins either way, and
otherwise a `safe-mode-level` of `Secure` (20) or greater links. Keying the
render-time default off `safe-mode-level` keeps `convert_document(&Document)`
consistent with `convert` even for a document parsed by a bare `Parser` (whose
built-in attributes already default to `Secure`).

A *linked* stylesheet has to exist next to the HTML, which Asciidoctor handles
with the `copycss` attribute — set by default under `unsafe` and `safe`, where a
header `:!copycss:` can turn it off. Under `server`, `Options::apply` locks it
unset unless the caller set it, so a document cannot trigger the copy. The `copycss` module turns the resolved state
into a *plan*: the destination path relative to the output directory, or outside
it under `unsafe` only and if the writer opts in (the
default stylesheet as `asciidoctor.css`, a custom one at its `stylesdir` web
path, honoring a `copycss=<path>` read-from override) plus the bytes to write
(the embedded default CSS, or a custom stylesheet read through the same
safe-mode jail as `include::`). Because the library converts text to text and
does not own the output directory, it never writes the file itself: the
`_with_writer` entry points hand the plan to a caller-supplied `AssetWriter`
(the file-writing seam, with `DirAssetWriter` as the on-disk implementation the
CLI roots at the output directory). `copycss` is a pure file side effect — the
returned HTML is byte-identical to the writer-less path.

## Cross references, footnotes, TOC (future)

- **Cross references** are resolved by `Parser::parse` for single documents; the
  rendered content already contains the resolved `<a href="#id">`. Multi-document
  pipelines use [`load_deferred_with`] + `Document::resolve_references` (with a
  caller-supplied `ReferenceResolver` backed by a combined index) before
  rendering with `convert_document`.
- **Footnotes** accumulate in the [`Catalog`]; the renderer will emit the
  `<div id="footnotes">` section from `catalog().footnotes()` after the body.
- **TOC** rendering is wired up for every placement, keyed off
  `Document::toc_mode`/`toc_levels`/`toc_title`/`toc_class` and the `outline`
  walk. The `auto`/`left`/`right` placements emit the `<div id="toc">` block in
  the header (before the content in embedded output) and `preamble` emits it
  below the preamble — both built by `renderer::render_toc`. The `macro`
  placement (`toc::[]`) renders at the block itself via `Renderer::toc_macro`
  (Asciidoctor's `convert_toc`), honoring the macro's per-TOC `id`/title/
  `levels`/`role` overrides and emitting `<!-- toc disabled -->` when the
  document does not actually defer to the macro.

## Testing and parity strategy

- **Unit tests** live next to the walker in `renderer.rs`, asserting the exact
  block shapes for each supported construct (skeleton, paragraph, nested
  sections, preamble, verbatim escaping, breaks, titles/roles, and the
  unsupported-marker fallback).
- **Parity tests** (next phase) will render fixtures and compare against
  Asciidoctor's expected HTML. The pinned Ruby suite in `ref/asciidoctor/test`
  encodes the exact tags/classes/ids we target; those become the oracle.
- **Fuzzing**: the `convert` target in [`fuzz/`](../fuzz/README.md) runs weekly
  and looks for input that panics, hangs or exhausts memory. The lints at the
  top of `lib.rs` reject the constructs that could panic in the first place.
- The three CI gates in [`CLAUDE.md`](../CLAUDE.md) (`fmt`, `clippy -D warnings`,
  `test`) all pass on the baseline.

## Roadmap

1. **Baseline (done):** skeleton, header, paragraphs, sections, preamble,
   verbatim blocks, thematic and page breaks, the dispatch/recursion machinery,
   and the attribute-driven skeleton (`lang`, `doctype`,
   `notitle`/`noheader`/`nofooter`).
2. **Block coverage:** the delimited example/sidebar/open blocks, admonitions,
   quotes/verses, lists (un/ordered/description/callout), and the media blocks
   (block images plus video/audio) are done; the advanced image modes
   (`data-uri` #51, interactive/inline SVG #52, icons #50) are still to come.
3. **Tables** (their own content model).
4. **Document chrome:** footer "Last updated" (`docdatetime`) is still to come;
   the `<body class>` TOC classes, the TOC (every placement —
   auto/left/right/preamble/macro), footnotes, and the default stylesheet are
   done.
5. **Parity hardening:** fixture-based diff tests against Asciidoctor output.

## Parser API history (resolved in 0.19)

Working through the baseline surfaced several places where the renderer reached
past what `asciidoc-parser` 0.18 exposed. These were filed as
[asciidoc-parser#620](https://github.com/asciidoc-rs/asciidoc-parser/issues/620)
(attribute access) and
[asciidoc-parser#621](https://github.com/asciidoc-rs/asciidoc-parser/issues/621)
(ergonomics), and **all landed in `asciidoc-parser` 0.19**, which this crate now
depends on:

1. **Document-level attribute access** — [`Document::attribute_value`] /
   [`Document::has_attribute`] / [`Document::is_attribute_set`] make
   `convert_document(&Document)` self-contained (`lang`, `doctype`,
   `notitle`/`noheader`/`nofooter`, `sectnums`, …). `Document::show_doctitle()`,
   which baked in the embedded default, was removed in favor of reading the raw
   `notitle`/`noheader` state.
2. **Built-in context vocabulary** — the [`BuiltInContext`] enum (with `ALL` /
   `from_str` / `as_str`) replaces string-matching against the private
   `is_built_in_context`.
3. **Section id on `Block`** — [`IsBlock::id`] now delegates to the `SectionBlock`
   (and `MediaBlock`) override, so `block.id()` returns a section's
   auto-generated id.
4. **Compound-block type accessor** — `CompoundDelimitedBlock::context_kind()`
   returns a typed `CompoundDelimitedContext` (Example / Open / Sidebar).
5. **Ordered-list start value** — `ListBlock::start() -> Option<i64>` for
   `<ol start="…">`.
6. **Catalog enumeration** — `Catalog::ids()` / `Catalog::entries()` expose
   read-only iterators for building a multi-document cross-reference index.

[`convert`]: crate::convert
[`convert_with`]: crate::convert_with
[`convert_document`]: crate::convert_document
[`load`]: crate::load
[`load_file`]: crate::load_file
[`load_deferred_with`]: crate::load_deferred_with
[`Options`]: crate::Options
[`Options::source_locations`]: crate::Options::source_locations
[`Document`]: crate::Document
[`Document::attribute_value`]: asciidoc_parser::Document::attribute_value
[`Document::has_attribute`]: asciidoc_parser::Document::has_attribute
[`Document::is_attribute_set`]: asciidoc_parser::Document::is_attribute_set
[`Document::resolve_references`]: crate::Document::resolve_references
[`Parser`]: asciidoc_parser::Parser
[`Block`]: asciidoc_parser::blocks::Block
[`BuiltInContext`]: asciidoc_parser::blocks::BuiltInContext
[`ContentModel`]: asciidoc_parser::blocks::ContentModel
[`IsBlock::id`]: asciidoc_parser::blocks::IsBlock::id
[`IsBlock::roles`]: asciidoc_parser::blocks::IsBlock::roles
[`IsBlock::title`]: asciidoc_parser::blocks::IsBlock::title
[`IsBlock::caption`]: asciidoc_parser::blocks::IsBlock::caption
[`IsBlock::number`]: asciidoc_parser::blocks::IsBlock::number
[`IsBlock::rendered_content`]: asciidoc_parser::blocks::IsBlock::rendered_content
[`IsBlock::resolved_context`]: asciidoc_parser::blocks::IsBlock::resolved_context
[`IsBlock::nested_blocks`]: asciidoc_parser::blocks::IsBlock::nested_blocks
[`SectionBlock::id`]: asciidoc_parser::blocks::SectionBlock
[`SectionType::Discrete`]: asciidoc_parser::blocks::SectionType
[`Content::rendered`]: asciidoc_parser::content::Content::rendered
[`Content::inlines`]: asciidoc_parser::content::Content::inlines
[`Catalog`]: asciidoc_parser::document::Catalog
[`HtmlInlineRenderer`]: asciidoc_parser::parser::HtmlInlineRenderer
[`InlineRenderer`]: asciidoc_parser::parser::InlineRenderer
[`HasSpan::span`]: asciidoc_parser::HasSpan::span
