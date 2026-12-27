//! Coverage of this crate's *Localization Support* documentation page: every
//! attribute that it lists is used for the label that it says, and the ones
//! under *Known limitations* are not used.

use asciidoc_parser::document::InterpretedValue;

use crate::{
    convert_with, load_with,
    tests::{
        labels::{check_labels, check_listing_caption, ADMONITIONS, PAGE, TITLES_AND_REFERENCES},
        sdd::*,
    },
    Options, SafeMode,
};

track_file!("docs/modules/ROOT/pages/localization-support.adoc");

non_normative!(
    r#"
= Localization Support
:navtitle: Localization Support
:description: How to write a document in another language and translate the built-in labels.

A document can be in any language, as long as the file is encoded in UTF-8. The
labels that `asciidoc-html5` adds to the page, such as "`Table of Contents`", are in
English. This page shows how to translate them.

[NOTE]
====
The prose on this page is non-normative documentation. The attributes and the
example it shows are normative: they are verified against the implementation, so
the documented behavior is guaranteed.
====

"#
);

#[test]
fn set_the_language() {
    verifies!(
        r#"
== Set the language

Set `lang` in the document header to a language code. It becomes the `lang` attribute
of the `<html>` element, which tells browsers and screen readers what the language is:

[,asciidoc]
----
= Handbuch
:lang: de
----

It does not translate the labels.

"#
    );

    let html = convert_with(
        "= Handbuch\n:lang: de\n:toc:\n\n== Übersicht",
        &Options::new().standalone(true),
    );
    assert!(html.contains("<html lang=\"de\">"));
    assert!(html.contains("<div id=\"toctitle\">Table of Contents</div>"));
}

#[test]
fn translate_the_labels() {
    verifies!(
        r#"
== Translate the labels

Each label is the value of an attribute. Set the ones you need in the document
header, with `-a` or with the API:

[,asciidoc]
----
= Handbuch
:lang: de
:toc:
:toc-title: Inhalt
:note-caption: Hinweis

== Start

NOTE: Bitte lesen.
----

"#
    );

    let html = convert_with(
        "= Handbuch\n:lang: de\n:toc:\n:toc-title: Inhalt\n:note-caption: Hinweis\n\n\
         == Start\n\nNOTE: Bitte lesen.",
        &Options::new().standalone(true),
    );
    assert!(html.contains("<div id=\"toctitle\">Inhalt</div>"));
    assert!(html.contains("<div class=\"title\">Hinweis</div>"));

    // The API can set a label too.
    let html = convert_with(
        "NOTE: Bitte lesen.",
        &Options::new().attribute("note-caption", "Hinweis"),
    );
    assert!(html.contains("<div class=\"title\">Hinweis</div>"));
}

#[test]
fn every_label() {
    verifies!(
        r#"
These attributes have an effect:

[cols="2,2,3"]
|===
|Attribute |Default value |Where it is used

|`appendix-caption`
|Appendix
|In front of the title of an appendix

|`appendix-refsig`
|Appendix
|In a cross reference to an appendix

|`caution-caption`
|Caution
|Admonition

|`example-caption`
|Example
|In front of the title of an example block

|`figure-caption`
|Figure
|In front of the title of an image

|`important-caption`
|Important
|Admonition

|`last-update-label`
|Last updated
|Footer of the page

|`listing-caption`
|_not set_
|In front of the title of a listing block, if set

|`note-caption`
|Note
|Admonition

|`section-refsig`
|Section
|In a cross reference to a numbered section

|`table-caption`
|Table
|In front of the title of a table

|`tip-caption`
|Tip
|Admonition

|`toc-title`
|Table of Contents
|Above the table of contents

|`untitled-label`
|Untitled
|Title of a page without a title or a section

|`version-label`
|Version
|In front of the revision number, in the header and the footer

|`warning-caption`
|Warning
|Admonition
|===

The `appendix-refsig` and `section-refsig` attributes only have an effect if
`xrefstyle` is `full` or `short`.

"#
    );

    check_labels(&ADMONITIONS);
    check_labels(&TITLES_AND_REFERENCES);
    check_labels(&PAGE);
    check_listing_caption();

    // The version label is in the header of the page as well.
    let html = convert_with(
        "= a\nb\nv2",
        &Options::new()
            .standalone(true)
            .attribute("version-label", "Fassung"),
    );
    assert!(html.contains("<span id=\"revnumber\">fassung 2</span>"));

    // Without `xrefstyle`, a cross reference only has the title.
    let html = convert_with(":sectnums:\n\n<<a>>\n\n[#a]\n== b", &Options::new());
    assert!(html.contains("<a href=\"#a\">b</a>"));
}

non_normative!(
    r#"
== Use the translations of Asciidoctor

Asciidoctor has
https://github.com/asciidoctor/asciidoctor/tree/v2.0.26/data/locale[translations]
of these labels into many languages, with one file for each. To use Spanish, for
example:

"#
);

// The translations are not part of this repository, so a file of the same form
// stands in for them.
#[test]
fn include_a_translation() {
    verifies!(
        r#"
. Save `attributes-es.adoc` in the directory `locale`, next to your document.
. Set `lang` and include the file in the document header:
+
[,asciidoc]
----
= Manual
:lang: es
\include::locale/attributes-es.adoc[]
----

With the API, choose a xref:safe-modes.adoc[safe mode] other than `secure`, which
does not include files.

"#
    );

    let dir = std::env::temp_dir().join(format!("adoc-docs-locale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("locale")).expect("create scratch dir");
    std::fs::write(
        dir.join("locale/attributes-es.adoc"),
        "// Spanish translation\n:appendix-caption: Apéndice\n\
         :appendix-refsig: {appendix-caption}\n\
         ifdef::listing-caption[:listing-caption: Lista]\n:note-caption: Nota\n",
    )
    .expect("write scratch file");

    let source = "= Manual\n:lang: es\ninclude::locale/attributes-es.adoc[]\n\nNOTE: a\n\n\
                  [appendix]\n== b";
    let options = Options::new().base_dir(&dir);
    let html = convert_with(source, &options.clone().safe_mode(SafeMode::Safe));
    let secure = convert_with(source, &options);
    let _ = std::fs::remove_dir_all(&dir);

    assert!(html.contains("<div class=\"title\">Nota</div>"));
    assert!(html.contains(">Apéndice A: b</h2>"));

    // Under `secure`, the default of the API, the file is not included.
    assert!(secure.contains("<div class=\"title\">Note</div>"));
}

#[test]
fn known_limitations() {
    verifies!(
        r#"
== Known limitations

* The attributes for books and man pages have no effect, since only articles are
supported: `chapter-signifier`, `chapter-refsig`, `part-signifier`, `part-refsig`,
`preface-title` and `manname-title`.
"#
    );

    // Nothing in the output changes if these are set.
    let source = "= a\n:sectnums:\n:xrefstyle: full\n\nb <<c>>\n\n[#c]\n== d";
    let default = convert_with(source, &Options::new());
    for name in [
        "chapter-signifier",
        "chapter-refsig",
        "part-signifier",
        "part-refsig",
        "preface-title",
        "manname-title",
    ] {
        let html = convert_with(source, &Options::new().attribute(name, "Größe"));
        assert_eq!(html, default, "{name}");
    }
}

non_normative!(
    r#"
* The default stylesheet is made for text that runs from left to right.
"#
);

#[test]
fn dates_do_not_follow_the_language() {
    verifies!(
        r#"
* Dates and times always look like `2019-01-04 19:26:06 -0600`.
"#
    );

    let document = load_with(":lang: de\n\na", &Options::new());
    let value = document.attribute_value("docdatetime").into_owned();
    let InterpretedValue::Value(value) = value else {
        panic!("docdatetime has a value");
    };

    // For example `2019-01-04 19:26:06 -0600`, or `UTC` for that time zone.
    let shape: String = value
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    assert!(shape.starts_with("0000-00-00 00:00:00 "), "{value}");
}

non_normative!(
    r#"
* The xref:errors-and-warnings.adoc[messages] of `adoc` are always in English.
"#
);
