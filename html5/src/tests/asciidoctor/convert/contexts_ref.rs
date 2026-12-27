use crate::{
    convert_with,
    tests::{assert_html::assert_css, sdd::*},
    Options,
};

track_file!("ref/asciidoctor/docs/modules/convert/pages/contexts-ref.adoc");

// Asciidoctor's list of the nodes that a converter handles. This crate has no
// converter methods, but its renderer handles the same nodes (see "Mapping the
// parse tree to HTML" in `html5/ARCHITECTURE.md`), so each row of the table is
// verified by a document with such a node. The rest of the page is about the
// interface of a Ruby converter.

non_normative!(
    r#"
= Convertible Contexts

When Asciidoctor converts a document, it delegates to the converter to convert each node (block or inline element) in the document as it visits each node in document order (though it's the `#content` method on a block that continues the traversal of its child nodes).
Asciidoctor then combines the result of all those calls to produce the output document.

To convert a node, Asciidoctor calls the `convert` method on the converter and passes in the node.
In some cases, it also passes in an extra transform value (e.g., `embedded`) to differentiate between different uses cases for a node of the same context.
When Asciidoctor is using a converter that extends `Asciidoctor::Converter::Base`, the converter will delegate the call to a method whose name starts with `convert_` and is followed by the context of the node (e.g., `convert_paragraph`).

The following table lists the contexts for all the built-in nodes that Asciidoctor converts, along when the name of the method the base converter will look for.
Extensions can introduce additional contexts.

.The built-in contexts of nodes that are converted by the converter
|===
|Context |Convert method on base converter

"#
);

/// Checks that `source` converts to HTML with one element for `selector`.
fn check(cases: &[(&str, &str, &str)]) {
    for (context, source, selector) in cases {
        let options = Options::new().standalone(*context == "document");
        let html = convert_with(source, &options.set_attribute("experimental"));
        assert_css(&html, selector, 1);
    }
}

#[test]
fn every_context_is_rendered() {
    verifies!(
        r#"
|:admonition
|convert_admonition

|:audio
|convert_audio

|:colist
|convert_colist

|:dlist
|convert_dlist

|:document
|convert_document

|:embedded
|convert_embedded

|:example
|convert_example

|:floating_title
|convert_floating_title

|:image
|convert_image

|:inline_anchor
|convert_inline_anchor

|:inline_break
|convert_inline_break

|:inline_button
|convert_inline_button

|:inline_callout
|convert_inline_callout

|:inline_footnote
|convert_inline_footnote

|:inline_image
|convert_inline_image

|:inline_indexterm
|convert_inline_indexterm

|:inline_kbd
|convert_inline_kbd

|:inline_menu
|convert_inline_menu

|:inline_quoted
|convert_inline_quoted

|:listing
|convert_listing

|:literal
|convert_literal

|:olist
|convert_olist

|:open
|convert_open

|:outline
|convert_outline

|:page_break
|convert_page_break

|:paragraph
|convert_paragraph

|:preamble
|convert_preamble

|:quote
|convert_quote

|:section
|convert_section

|:sidebar
|convert_sidebar

|:stem
|convert_stem

|:table
|convert_table

|:thematic_break
|convert_thematic_break

|:toc
|convert_toc

|:ulist
|convert_ulist

|:verse
|convert_verse

|:video
|convert_video
|===

"#
    );

    check(&[
        ("admonition", "NOTE: a", ".admonitionblock.note"),
        ("audio", "audio::a.mp3[]", ".audioblock audio"),
        ("colist", "----\na <1>\n----\n<1> b", ".colist.arabic ol"),
        ("dlist", "a:: b", ".dlist dl"),
        ("document", "a", "html > body #content"),
        ("embedded", "a", ".paragraph:first-child"),
        ("example", "====\na\n====", ".exampleblock"),
        ("floating_title", "[discrete]\n== a", "h2.discrete"),
        ("image", "image::a.png[]", ".imageblock img"),
        ("inline_anchor", "https://example.com[a]", "p > a"),
        ("inline_break", "a +\nb", "p > br"),
        ("inline_button", "btn:[a]", "p > b.button"),
        (
            "inline_callout",
            "----\na <1>\n----\n<1> b",
            "pre > b.conum",
        ),
        ("inline_footnote", "a footnote:[b]", "p > sup.footnote"),
        ("inline_image", "a image:b.png[]", "p > span.image > img"),
        ("inline_kbd", "kbd:[a]", "p > kbd"),
        ("inline_menu", "menu:a[b]", "p > span.menuseq"),
        ("inline_quoted", "*a*", "p > strong"),
        ("listing", "----\na\n----", ".listingblock pre"),
        ("literal", "....\na\n....", ".literalblock pre"),
        ("olist", ". a", ".olist.arabic > ol.arabic"),
        ("open", "--\na\n--", ".openblock"),
        ("outline", ":toc:\n\n== a", "#toc > ul.sectlevel1"),
        (
            "page_break",
            "a\n\n<<<",
            "div[style=\"page-break-after: always;\"]",
        ),
        ("paragraph", "a", ".paragraph > p"),
        ("preamble", "= a\n\nb\n\n== c", "#preamble"),
        ("quote", "____\na\n____", ".quoteblock > blockquote"),
        ("section", "== a", ".sect1 > h2"),
        ("sidebar", "****\na\n****", ".sidebarblock"),
        ("stem", "[stem]\n++++\na\n++++", ".stemblock"),
        ("table", "|===\n|a\n|===", "table.tableblock"),
        ("thematic_break", "a\n\n'''", "hr"),
        ("toc", ":toc: macro\n\ntoc::[]\n\n== a", "#toc.toc"),
        ("ulist", "* a", ".ulist > ul"),
        ("verse", "[verse]\na", ".verseblock > pre"),
        ("video", "video::a.mp4[]", ".videoblock video"),
    ]);

    // An index term has no element of its own. A visible one leaves its text,
    // and a hidden one nothing.
    let html = convert_with("((a)) b(((c)))", &Options::new());
    assert!(html.contains("<p>a b</p>"), "{html}");
}

non_normative!(
    r#"
IMPORTANT: The converter is not called to handle nodes with the `:list_item` or `:table_cell` contexts.
Instead, it's up to the converter to access these nodes from the parent node and convert them directly.
The reason for this is because list items and table cells are not true blocks, they have a compound structure, and information or markup from the parent is often required in order to convert them properly.
Refer to the built-in converters to learn how to handle them.

When a method to convert a block is called, the inline markup has not yet been parsed.
That parsing and subsequent conversion happens when the `#content` method is called on the node.
This is also what triggers the processor to visit the child nodes of that block.

"#
);

#[test]
fn styles_of_a_context() {
    verifies!(
        r#"
Some methods for converting blocks have to handle the specialized behavior as indicated by the style.
For example, the `convert_listing` method also handles source blocks (listing blocks with the source style).
And `convert_dlist` handles qanda lists (dlist blocks with the qanda style).

"#
    );

    check(&[
        (
            "listing",
            "[source,ruby]\n----\na\n----",
            ".listingblock pre.highlight > code.language-ruby",
        ),
        ("dlist", "[qanda]\na:: b", ".qlist.qanda > ol"),
    ]);
}

#[test]
fn embedded_is_a_transform_of_the_document() {
    verifies!(
        r#"
`:embedded` is not a true context, but rather a transform of the `:document` context.
It's convert method is called instead of the one for `:document` when the document is loaded in embedded mode (i.e., the `:standalone` option on the processor is `false`).
"#
    );

    let options = Options::new();
    let embedded = convert_with("a", &options.clone().standalone(false));
    let document = convert_with("a", &options.standalone(true));
    assert!(document.contains(&embedded));
    assert!(document.starts_with("<!DOCTYPE html>"));
    assert!(embedded.starts_with("<div class=\"paragraph\">"));
}
