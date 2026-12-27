//! Coverage of this crate's *Features* documentation page: what the page says
//! is supported, and what it says is not. The `adoc` crate covers what the page
//! says about the command.

use crate::{
    convert, convert_document, convert_file, convert_with, load,
    tests::{assert_html::assert_css, sdd::*},
    Options, SafeMode,
};

track_file!("docs/modules/ROOT/pages/features.adoc");

/// Options for a complete page, in a safe mode that embeds the stylesheet.
fn page() -> Options {
    Options::new().standalone(true).safe_mode(SafeMode::Safe)
}

non_normative!(
    r#"
= Features
:navtitle: Features
:description: What asciidoc-html5 supports, and what is out of scope.

`asciidoc-html5` converts AsciiDoc articles to HTML5, with output meant to match that
of Asciidoctor 2.0.26. This page lists what it supports and what is out of scope.

[NOTE]
====
The prose on this page is non-normative documentation. The features it lists, and
the ones it says are missing, are normative: they are verified against the
implementation, so the documented behavior is guaranteed.
====

== No runtime to install

The library and the `adoc` command are written in Rust. They need no Ruby, Java or
JavaScript. See xref:install.adoc[].

== HTML that is ready to publish

"#
);

#[test]
fn ready_to_publish() {
    verifies!(
        r#"
* All blocks and inline markup of an AsciiDoc article are supported: sections, lists,
tables, admonitions, source blocks, images, video, footnotes, a table of contents
and so on. The exceptions are a few older forms, listed under
<<out-of-scope,Out of scope>>.
* A page is styled with Asciidoctor's default stylesheet. You can
xref:generate-html:custom-stylesheet.adoc[use your own], and
xref:generate-html:stylesheet-modes.adoc[embed or link it].
* With `icons=font`, icons come from Font Awesome.
* With `stem`, MathJax shows formulas.
* Docinfo files add your own HTML to the head, the header and the footer of the page.
* The xref:localization-support.adoc[labels] can be in any language.

"#
    );

    let html = convert_with(
        "= Doc\n:toc:\n\n== A\n\n* b\n\n|===\n|c\n|===\n\nNOTE: d footnote:[e]\n\n\
         [source]\n----\nf\n----\n\nimage::g.png[]\n\nvideo::h.mp4[]",
        &page(),
    );
    for selector in [
        "#toc",
        ".sect1",
        ".ulist",
        "table.tableblock",
        ".admonitionblock",
        "#footnotes",
        ".listingblock",
        ".imageblock img",
        ".videoblock video",
        "head > style",
    ] {
        assert_css(&html, selector, 1);
    }

    let html = convert_with(
        "= Doc\n\na",
        &page()
            .attribute("stylesheet", "own.css")
            .stylesheet_content("p { color: red }"),
    );
    assert!(html.contains("p { color: red }"));
    let html = convert_with("= Doc\n\na", &page().set_attribute("linkcss"));
    assert_css(&html, "head > style", 0);
    assert!(html.contains("<link rel=\"stylesheet\" href=\"./asciidoctor.css\">"));

    let html = convert_with("a", &page().attribute("icons", "font"));
    assert!(html.contains("font-awesome"));
    let html = convert_with("a", &page().set_attribute("stem"));
    assert!(html.contains("MathJax.js"));

    let html = convert_with("NOTE: a", &page().attribute("note-caption", "Hinweis"));
    assert!(html.contains("<div class=\"title\">Hinweis</div>"));

    // Docinfo files for the head, the header and the footer.
    let dir = std::env::temp_dir().join(format!("adoc-docs-features-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    for (name, content) in [
        ("docinfo.html", "<meta name=\"in-head\">"),
        ("docinfo-header.html", "<p id=\"in-header\">a</p>"),
        ("docinfo-footer.html", "<p id=\"in-footer\">b</p>"),
    ] {
        std::fs::write(dir.join(name), content).expect("write scratch file");
    }
    let options = page().base_dir(&dir).attribute("docinfo", "shared");
    let html = convert_with("a", &options);
    let _ = std::fs::remove_dir_all(&dir);
    for selector in ["head > meta[name=in-head]", "#in-header", "#in-footer"] {
        assert_css(&html, selector, 1);
    }
}

#[test]
fn syntax_highlighting() {
    verifies!(
        r#"
== Syntax highlighting

Set `source-highlighter` to `highlight.js` or `prettify` to color source code. Both
do that in the browser:

[,asciidoc]
----
:source-highlighter: highlight.js
----

The highlighters that Asciidoctor runs during the conversion are not supported:
CodeRay, Pygments and Rouge. If a document asks for one of them, its source code is
shown without colors.

"#
    );

    let highlighted = |name: &str| {
        let source = format!("= Doc\n:source-highlighter: {name}\n\n[,ruby]\n----\nputs 1\n----");
        convert_with(&source, &page())
    };

    assert!(highlighted("highlight.js").contains("highlight.min.js"));
    assert!(highlighted("prettify").contains("prettify"));
    for name in ["coderay", "pygments", "rouge"] {
        let html = highlighted(name);
        assert!(html.contains(">puts 1</code>"), "{name}");
        assert_css(&html, "script", 0);
    }
}

non_normative!(
    r#"
== A command and an API

The xref:cli:index.adoc[`adoc` command] has the same options as `asciidoctor`, as far
"#
);

#[test]
fn api() {
    verifies!(
        r#"
as they apply. The xref:api:index.adoc[Rust API] converts a string or a file. It can
also load a document without converting it, so that a program can look at its
structure first. Both can leave out the frame of the page, to put the result into
another page.

"#
    );

    let path = std::env::temp_dir().join(format!("adoc-docs-api-{}.adoc", std::process::id()));
    std::fs::write(&path, "Text.").expect("write scratch file");
    let html = convert_file(&path);
    let _ = std::fs::remove_file(&path);
    assert!(html.expect("converts").starts_with("<!DOCTYPE html>"));

    // The frame of the page is left out.
    assert!(convert("Text.").starts_with("<div class=\"paragraph\">"));

    let document = load("== A");
    assert!(document.catalog().contains_id("_a"));
    assert!(convert_document(&document).contains("<h2 id=\"_a\">A</h2>"));
}

#[test]
fn security() {
    verifies!(
        r#"
== Security

The xref:safe-modes.adoc[safe modes] limit the files that a document can read and
write. Neither the library nor the command reads over the network. The HTML is not
sanitized, so do that yourself if you do not trust the document.

"#
    );

    // Neither a safe mode nor a sanitizer touches the HTML of a document.
    let html = convert_with(
        "+++<script>a</script>+++",
        &Options::new().safe_mode(SafeMode::Secure),
    );
    assert!(html.contains("<script>a</script>"));

    let options = Options::new().base_dir(env!("CARGO_MANIFEST_DIR"));
    let html = convert_with("include::Cargo.toml[]", &options);
    assert!(html.contains("<a href=\"Cargo.toml\""));

    // A file on the web is linked, even if the caller allows reading it.
    let html = convert_with(
        "image::https://example.com/a.png[]",
        &page()
            .standalone(false)
            .set_attribute("data-uri")
            .set_attribute("allow-uri-read"),
    );
    assert!(html.contains("src=\"https://example.com/a.png\""));
}

non_normative!(
    r#"
[#out-of-scope]
== Out of scope

These features of Asciidoctor are not supported:

* Other output formats: XHTML, DocBook, man pages, PDF and EPUB. The `adoc` command
rejects any backend other than `html5`.
"#
);

#[test]
fn out_of_scope() {
    verifies!(
        r#"
* The `book` and `manpage` doctypes. A document that asks for one is converted as an
article, and the `adoc` command gives a warning.
* Extensions, custom converters and converter templates.
* Reading a file from a web address, such as an include or an image to embed.
* Two-line titles, which have a row of characters such as `=` or `-` below the text.
Such a row can start a block instead, so write `== Title`.
* The `compat-mode` attribute, which turns on the older markup of AsciiDoc.py. It has
no effect.
* Setting an attribute within text, as in `+{set:name:value}+`. It stays source text.
This includes `+{set:cellbgcolor:red}+`, which colors a table cell.
* The short form of a menu, `"File > Save"`. It stays source text, so use the `menu:`
macro.

"#
    );

    for doctype in ["book", "manpage"] {
        let html = convert_with(&format!("= Doc\n:doctype: {doctype}\n\na"), &page());
        assert!(html.contains("<body class=\"article\">"), "{doctype}");
    }

    // A block macro or a block style of an extension stays as it is.
    assert!(convert("chart::a[]").contains("<p>chart::a[]</p>"));

    let options = page().standalone(false).set_attribute("allow-uri-read");
    let html = convert_with("include::https://example.com/a.adoc[]", &options);
    assert!(html.contains("Unresolved directive"), "{html}");

    // The row below the text starts a block if it is long enough to delimit
    // one.
    let html = convert("Doc\n===\n\na");
    assert!(html.contains("<p>Doc\n===</p>"), "{html}");
    for (row, block) in [("=====", ".exampleblock"), ("-----", ".listingblock")] {
        let html = convert(&format!("Title\n{row}\n\na\n{row}"));
        assert_css(&html, "h1, h2", 0);
        assert_css(&html, block, 1);
    }
    assert_css(&convert("== Title\n\na"), "h2", 1);

    // The older markup makes single quotes emphasis, and plus signs monospace.
    let html = convert(":compat-mode:\n\n'a' +b+");
    assert!(html.contains("<p>'a' b</p>"), "{html}");

    let html = convert("a {set:name:value}b {name}\n\n|===\n|{set:cellbgcolor:red}c\n|===");
    assert!(html.contains("<p>a {set:name:value}b {name}</p>"), "{html}");
    assert!(html.contains(">{set:cellbgcolor:red}c</p>"), "{html}");
    assert!(!html.contains("background-color"), "{html}");

    let html = convert(":experimental:\n\n\"File > Save\"\n\nmenu:File[Save]");
    assert!(html.contains("<p>\"File &gt; Save\"</p>"), "{html}");
    assert_css(&html, ".menuseq", 1);
}

non_normative!(
    r#"
The places where the output deliberately differs are in
xref:differences.adoc[Differences from Asciidoctor].
"#
);
