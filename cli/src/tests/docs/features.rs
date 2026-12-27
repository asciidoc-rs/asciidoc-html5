use crate::tests::{messages::Scratch, sdd::*};

track_file!("docs/modules/ROOT/pages/features.adoc");

// This project's "Features" page, tracked from the CLI crate, which verifies
// what the page says about the command and its limits. The `asciidoc-html5`
// crate verifies the rest, and the sdd tool merges the two.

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

== A command and an API

The xref:cli:index.adoc[`adoc` command] has the same options as `asciidoctor`, as far
as they apply. The xref:api:index.adoc[Rust API] converts a string or a file. It can
also load a document without converting it, so that a program can look at its
structure first. Both can leave out the frame of the page, to put the result into
another page.

== Security

The xref:safe-modes.adoc[safe modes] limit the files that a document can read and
write. Neither the library nor the command reads over the network. The HTML is not
sanitized, so do that yourself if you do not trust the document.

[#out-of-scope]
== Out of scope

"#
);

#[test]
fn unsupported_backends_and_doctypes() {
    verifies!(
        r#"
These features of Asciidoctor are not supported:

* Other output formats: XHTML, DocBook, man pages, PDF and EPUB. The `adoc` command
rejects any backend other than `html5`.
* The `book` and `manpage` doctypes. A document that asks for one is converted as an
article, and the `adoc` command gives a warning.
* Extensions, custom converters and converter templates.
"#
    );

    let dir = Scratch::new("docs-features");
    for backend in ["xhtml5", "docbook5", "manpage", "pdf", "epub3"] {
        dir.assert_message(&["-b", backend], "a\n", "unsupported backend");
    }
    for doctype in ["book", "manpage"] {
        dir.assert_message(
            &[],
            &format!("= Doc\n:doctype: {doctype}\n"),
            "WARNING: <stdin>: line 2: unsupported doctype",
        );
    }
    dir.assert_message(&["-T", "templates"], "a\n", "unsupported option -T");
}

non_normative!(
    r#"
* Reading a file from a web address, such as an include or an image to embed.
* Two-line titles, which have a row of characters such as `=` or `-` below the text.
Such a row can start a block instead, so write `== Title`.
* The `compat-mode` attribute, which turns on the older markup of AsciiDoc.py. It has
no effect.
* Setting an attribute within text, as in `+{set:name:value}+`. It stays source text.
This includes `+{set:cellbgcolor:red}+`, which colors a table cell.
* The short form of a menu, `"File > Save"`. It stays source text, so use the `menu:`
macro.

The places where the output deliberately differs are in
xref:differences.adoc[Differences from Asciidoctor].
"#
);
