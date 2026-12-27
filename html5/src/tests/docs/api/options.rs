use std::sync::{Arc, Mutex};

use crate::{convert, convert_with, load_with, tests::sdd::*, Options, SafeMode};

track_file!("docs/modules/api/pages/options.adoc");

// This crate's "API Options" page. It documents the subset of Asciidoctor's API
// options that `asciidoc_html5` supports, mapped onto the `Options` builder:
// `attribute`/`attribute_default`, `standalone`/`embedded`, `safe_mode`,
// `base_dir`, `catalog_assets`, and `render_warning_handler`. Each shown Rust
// snippet is verified here; the surrounding prose, the summary table, and the
// closing "Options without a counterpart" list are non-normative.

non_normative!(
    r#"
= API Options
:navtitle: API Options
:description: The options the asciidoc_html5 conversion API accepts, and how they map to Asciidoctor's API options.
:url-api: https://docs.rs/asciidoc-html5/latest/asciidoc_html5

Asciidoctor's Ruby API accepts a large table of options. `asciidoc_html5` is a
focused HTML5 library, so it supports the subset of those options that apply to
converting AsciiDoc to HTML5. You supply them through the
{url-api}/struct.Options.html[`Options`] builder and
pass it to a `_with` entry point (`convert_with` or `convert_file_with`).

[NOTE]
====
The prose on this page is non-normative documentation. The API invocations it
shows are normative: they are verified against the implementation, so the
documented behavior is guaranteed.
====

== Supported options

[cols="1,2,2"]
|===
|Asciidoctor option |`Options` method |Summary

|`:attributes`
|`attribute` / `set_attribute` / `unset_attribute` (and the soft-set
`attribute_default` / `set_default` / `unset_default`)
|Supply document attributes from outside the document.

|`:base_dir`
|`base_dir`
|The directory relative `include::` targets and docinfo files resolve against.

|`:catalog_assets`
|`catalog_assets`
|Record referenced images and links in the document catalog.

|`:doctype`
|`doctype`
|The document type: {url-api}/enum.Doctype.html#variant.Article[`Doctype::Article`] (the
default) or {url-api}/enum.Doctype.html#variant.Inline[`Doctype::Inline`].

|`:logger`
|`render_warning_handler`
|A function to call with each problem found while rendering. (The problems found
while parsing are in {url-api}/struct.Document.html#method.warnings[`Document::warnings`].)

|`:safe`
|`safe_mode`
|The xref:ROOT:safe-modes.adoc[safe mode]; defaults to `secure`.

|`:standalone`
|`standalone`
|Whether to emit a full document or body-only output.
|===

== Set document attributes

`attribute` overrides an attribute, so the API value wins over the document:

"#
);

// `attribute` overrides an attribute so the API value wins over the document's.
#[test]
fn attribute_overrides_the_document() {
    verifies!(
        r#"
[,rust]
----
use asciidoc_html5::{convert_with, Options};

let opts = Options::new().attribute("myattr", "from-api");
let html = convert_with("= Doc\n:myattr: from-doc\n\nval={myattr}", &opts);
assert!(html.contains("val=from-api"));
----

"#
    );

    let opts = Options::new().attribute("myattr", "from-api");
    let html = convert_with("= Doc\n:myattr: from-doc\n\nval={myattr}", &opts);
    assert!(html.contains("val=from-api"));
}

non_normative!(
    r#"
Use `attribute_default` for a soft value that a document assignment may override:

"#
);

// `attribute_default` is a soft value the document may override.
#[test]
fn attribute_default_yields_to_the_document() {
    verifies!(
        r#"
[,rust]
----
let opts = Options::new().attribute_default("myattr", "from-api");
let html = convert_with("= Doc\n:myattr: from-doc\n\nval={myattr}", &opts);
assert!(html.contains("val=from-doc"));
----

"#
    );

    let opts = Options::new().attribute_default("myattr", "from-api");
    let html = convert_with("= Doc\n:myattr: from-doc\n\nval={myattr}", &opts);
    assert!(html.contains("val=from-doc"));
}

non_normative!(
    r#"
The `set_attribute` / `unset_attribute` methods (and `set_default` /
`unset_default`) turn an attribute on or off without giving it a value.

All of these methods take a plain attribute name. The markers that Asciidoctor
allows in a name, as in `name!` or `name@`, have no meaning here.

== Choose standalone or embedded output

`standalone(true)` emits the full `<!DOCTYPE html>` document, whereas a string
conversion is body-only by default:

"#
);

// `standalone(true)` emits the full document; a string conversion is embedded
// (body-only) by default.
#[test]
fn standalone_and_the_default_string_output() {
    verifies!(
        r#"
[,rust]
----
let opts = Options::new().standalone(true);
let html = convert_with("= Doc\n\nBody.", &opts);
assert!(html.starts_with("<!DOCTYPE html>"));

// A plain string conversion is embedded (body-only) by default.
let embedded = asciidoc_html5::convert("= Doc\n\nBody.");
assert!(!embedded.starts_with("<!DOCTYPE html>"));
----

"#
    );

    let opts = Options::new().standalone(true);
    let html = convert_with("= Doc\n\nBody.", &opts);
    assert!(html.starts_with("<!DOCTYPE html>"));

    // A plain string conversion is embedded (body-only) by default.
    let embedded = convert("= Doc\n\nBody.");
    assert!(!embedded.starts_with("<!DOCTYPE html>"));
}

non_normative!(
    r#"
Converting a file is standalone by default; `standalone(false)` selects body-only
output.

== Set the base directory

`base_dir` anchors relative `include::` targets and docinfo lookups; the safe
mode governs whether those reads are allowed:

"#
);

// `base_dir` anchors relative include targets. The shown snippet uses a
// placeholder path; the test proves the anchoring against a real directory.
#[test]
fn base_dir_anchors_relative_includes() {
    verifies!(
        r#"
[,rust]
----
use asciidoc_html5::{convert_with, Options, SafeMode};

let opts = Options::new()
    .safe_mode(SafeMode::Safe)
    .base_dir("/path/to/docs");
let html = convert_with("= Doc\n\ninclude::part.adoc[]\n", &opts);
----

"#
    );

    // The documented builder call compiles and constructs the options.
    let _shown = Options::new()
        .safe_mode(SafeMode::Safe)
        .base_dir("/path/to/docs");

    // Point `base_dir` at a real directory to show it anchors the include.
    let dir = std::env::temp_dir().join(format!(
        "asciidoc-html5-docs-options-basedir-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create base dir");
    std::fs::write(dir.join("part.adoc"), "Included body text.\n").expect("write include");

    let opts = Options::new()
        .safe_mode(SafeMode::Safe)
        .base_dir(dir.clone());
    let html = convert_with("= Doc\n\ninclude::part.adoc[]\n", &opts);
    assert!(html.contains("Included body text."), "{html}");

    let _ = std::fs::remove_dir_all(&dir);
}

non_normative!(
    r#"
See xref:ROOT:safe-modes.adoc[Safe Modes] for how the safe mode restricts those
reads.

== Catalog referenced images and links

`catalog_assets(true)` records every referenced image and link in the document
catalog, alongside the IDs and footnotes it always tracks:

"#
);

// `catalog_assets(true)` records images and links in the document catalog.
#[test]
fn catalog_assets_records_images_and_links() {
    verifies!(
        r#"
[,rust]
----
use asciidoc_html5::{load_with, Options};

let opts = Options::new().catalog_assets(true);
let doc = load_with(
    "image::screenshot.png[]\n\nSee https://example.org for details.",
    &opts,
);
assert_eq!(doc.catalog().images()[0].target, "screenshot.png");
assert_eq!(doc.catalog().links(), ["https://example.org"]);
----

"#
    );

    let opts = Options::new().catalog_assets(true);
    let doc = load_with(
        "image::screenshot.png[]\n\nSee https://example.org for details.",
        &opts,
    );
    assert_eq!(doc.catalog().images()[0].target, "screenshot.png");
    assert_eq!(doc.catalog().links(), ["https://example.org"]);
}

non_normative!(
    r#"
See xref:catalog-assets.adoc[Catalog Assets] for the full picture, including how
an image entry's `imagesdir` field is populated.

== Report files that cannot be read

A conversion does not fail if it cannot read a file that it needs, such as a custom
stylesheet, or an image to embed under the `data-uri` attribute. To find out, give
`render_warning_handler` a function to call with each such problem:

"#
);

// `render_warning_handler` is called with each file that can't be read.
#[test]
fn render_warning_handler_reports_unreadable_files() {
    verifies!(
        r#"
[,rust]
----
use asciidoc_html5::{convert_with, Options, SafeMode};

let opts = Options::new()
    .safe_mode(SafeMode::Safe)
    .base_dir("docs")
    .set_attribute("data-uri")
    .render_warning_handler(|warning| eprintln!("warning: {warning}"));
let html = convert_with("image::missing.png[]", &opts);
----

"#
    );

    let warnings = Arc::new(Mutex::new(vec![]));
    let sink = warnings.clone();
    let opts = Options::new()
        .safe_mode(SafeMode::Safe)
        .base_dir("docs")
        .set_attribute("data-uri")
        .render_warning_handler(move |warning| sink.lock().unwrap().push(warning.to_string()));
    let _html = convert_with("image::missing.png[]", &opts);

    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with("image to embed not found or not readable: "));
}

non_normative!(
    r#"
The function is called while the document is rendered. It gets a
{url-api}/enum.RenderWarning.html[`RenderWarning`],
whose text is that of the warning Asciidoctor logs, except where the library does
something else than Asciidoctor. Problems found while parsing, such as a missing
include file, are in `Document::warnings` instead, but an include target that leaves
the base directory is reported here.

== Options without a counterpart

Many Asciidoctor API options do not apply to this library:

* *Backend.* `asciidoc_html5` always renders the `html5` backend, so `:backend` is
  fixed. Of the doctypes, it does not support `book` and `manpage`.
* *Source mapping.* `:sourcemap` has no toggle because source locations are
  always tracked; an opt-in `source_locations` additionally embeds them into
  the rendered HTML. See xref:sourcemap.adoc[Source Locations].
* *Ruby and template machinery.* `:converter`, `:eruby`, `:extensions`,
  `:extension_registry`, the `:template_*` options, and `:timings`
  are specific to Asciidoctor's Ruby runtime and template engines.
* *Output writing.* `:to_file`, `:to_dir`, and `:mkdirs` do not apply because
  the library returns a `String`; the xref:cli:options.adoc[`adoc` CLI] handles
  output paths.
* *Deferred parsing.* `:parse` has no counterpart. In Asciidoctor `:parse =>
  false` returns an unparsed document to configure before an explicit `parse`
  call; here all parse-time configuration is supplied up front through
  `Options`, and `load`/`load_file` return a fully parsed, owned
  {url-api}/struct.Document.html[`Document`].
* *Permanent non-goal.* `:parse_header_only` (stopping the parser after the
  header) would require a change to the pinned `asciidoc-parser` dependency,
  not just this library, so this crate does not plan to support it.
"#
);
