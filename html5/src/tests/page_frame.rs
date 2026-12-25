//! Tests for what surrounds the body of a page: the `<head>`, the header, the
//! footer, and the attributes that a document starts with. The expected values
//! are what Asciidoctor 2.0.26 writes.

use std::path::PathBuf;

use crate::{
    convert_document, convert_document_with, convert_file_with, convert_outline, convert_with,
    load, load_with, Options, ReferenceTime, SafeMode,
};

/// A standalone page without a stylesheet.
fn page(source: &str) -> String {
    page_with(source, Options::new())
}

fn page_with(source: &str, options: Options) -> String {
    convert_with(
        source,
        &options.standalone(true).unset_attribute("stylesheet"),
    )
}

fn embed_with(source: &str, options: Options) -> String {
    convert_with(source, &options.standalone(false))
}

#[track_caller]
fn assert_has(html: &str, expected: &str) {
    assert!(html.contains(expected), "no {expected:?} in:\n{html}");
}

#[track_caller]
fn assert_lacks(html: &str, unexpected: &str) {
    assert!(!html.contains(unexpected), "{unexpected:?} in:\n{html}");
}

/// Creates a directory named after `tag` that holds `files`.
fn scratch(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("adoc-page-frame-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    for (name, content) in files {
        std::fs::write(dir.join(name), content).expect("write scratch file");
    }
    dir
}

/// Names each of the attributes that depend on the output mode, if it is set.
const MODE_ATTRIBUTES: &str = "= T\n\n\
    ifdef::embedded[embedded]\n\
    ifdef::notitle[notitle]\n\
    ifdef::stylesheet[stylesheet]\n\
    ifdef::webfonts[webfonts]\n\
    ifdef::iconfont-remote[iconfont-remote]\n\
    ifdef::copycss[copycss]\n";

#[test]
fn the_output_mode_decides_the_initial_attributes() {
    let safe = || Options::new().safe_mode(SafeMode::Safe);

    let html = embed_with(MODE_ATTRIBUTES, safe());
    assert_has(&html, "<p>embedded\nnotitle</p>");

    let standalone = "<p>stylesheet\nwebfonts\niconfont-remote\ncopycss</p>";
    let html = convert_with(MODE_ATTRIBUTES, &safe().standalone(true));
    assert_has(&html, standalone);

    // Neither the caller nor the document can change `embedded`.
    let html = convert_with(
        &MODE_ATTRIBUTES.replace("= T\n", "= T\n:embedded:\n"),
        &safe().standalone(true).set_attribute("embedded"),
    );
    assert_has(&html, standalone);
    let html = embed_with(MODE_ATTRIBUTES, safe().unset_attribute("embedded"));
    assert_has(&html, "<p>embedded\n");

    // Both can still set the others in embedded output.
    let html = embed_with(
        &MODE_ATTRIBUTES.replace("= T\n", "= T\n:webfonts:\n"),
        safe().attribute("stylesheet", "x.css"),
    );
    assert_has(&html, "<p>embedded\nnotitle\nstylesheet\nwebfonts</p>");
}

#[test]
fn a_document_loaded_as_embedded_renders_as_a_whole_page() {
    // Fix the time in the footer, which could otherwise differ between the two
    // conversions.
    let fixed_time = Options::new().reference_time(ReferenceTime::from_unix_timestamp(0));
    let standalone = fixed_time.clone().standalone(true);

    let document = load_with("= T\n\ntext", &fixed_time);
    let html = convert_document_with(&document, &standalone);
    assert_eq!(html, convert_with("= T\n\ntext", &standalone));
    assert_has(&html, "href=\"./asciidoctor.css\"");
    assert_has(&html, "<h1>T</h1>");

    // The caller and the header still decide.
    let unset = load_with("= T\n\ntext", &fixed_time.unset_attribute("stylesheet"));
    let html = convert_document_with(&unset, &standalone);
    assert_lacks(&html, "asciidoctor.css");
    let html = convert_document_with(&load("= T\n:!stylesheet:\n\ntext"), &standalone);
    assert_lacks(&html, "asciidoctor.css");
}

#[test]
fn notitle_and_showtitle() {
    type Set = fn(Options) -> Options;

    // The caller's attributes, the entries in the header, and whether embedded
    // and standalone output show the title.
    let cases: &[(Set, &str, bool, bool)] = &[
        (|o| o, "", false, true),
        (|o| o, ":showtitle:\n", true, true),
        (|o| o, ":!showtitle:\n", false, false),
        (|o| o, ":notitle:\n:showtitle:\n", true, true),
        (|o| o, ":showtitle:\n:notitle:\n", false, false),
        (|o| o.unset_attribute("showtitle"), "", false, true),
        (
            |o| o.unset_attribute("showtitle"),
            ":!notitle:\n",
            false,
            true,
        ),
        (|o| o.unset_default("showtitle"), ":!notitle:\n", true, true),
        (|o| o.set_attribute("showtitle"), ":notitle:\n", true, false),
        (|o| o.set_attribute("notitle"), "", false, false),
        (
            |o| o.set_attribute("notitle"),
            ":showtitle:\n",
            false,
            false,
        ),
        (|o| o.attribute("notitle", "@"), ":showtitle:\n", true, true),
        (|o| o.unset_attribute("notitle"), ":notitle:\n", true, true),
        (
            |o| o.set_attribute("notitle").set_attribute("showtitle"),
            "",
            true,
            false,
        ),
        (
            |o| o.set_attribute("showtitle").set_attribute("notitle"),
            "",
            false,
            false,
        ),
    ];

    for (index, (set, entries, embedded, standalone)) in cases.iter().enumerate() {
        let source = format!("= T\n{entries}\ntext");
        let html = embed_with(&source, set(Options::new()));
        assert_eq!(html.contains("<h1>T</h1>"), *embedded, "embedded {index}");
        let html = page_with(&source, set(Options::new()));
        assert_eq!(html.contains("<h1>T</h1>"), *standalone, "page {index}");
        assert_has(&html, "<div id=\"header\">");
    }

    // Without the options, the document's own attributes decide.
    let document = load_with("= T\n\ntext", &Options::new().set_attribute("showtitle"));
    assert_has(&convert_document(&document), "<h1>T</h1>");
    assert_lacks(&convert_document(&load("= T\n\ntext")), "<h1>");
}

#[test]
fn an_embedded_title_is_that_of_the_document() {
    let show = || Options::new().set_attribute("showtitle");
    let html = embed_with("= T\n:title: Other\n\ntext", show());
    assert_has(&html, "<h1>T</h1>");
    assert_lacks(&embed_with(":title: Other\n\ntext", show()), "<h1>");
}

#[test]
fn a_page_always_has_a_title_element() {
    for (source, title) in [
        ("text", "Untitled"),
        ("= T\n\n== S", "T"),
        (":title: Other\n\n== S", "Other"),
        ("text\n\n== S", "S"),
        ("[discrete]\n== D\n\n== S", "S"),
        ("== *A* & image:x.png[]  `B`", "A &amp; B"),
        (":untitled-label: None\n\ntext", "None"),
        (":!untitled-label:\n\ntext", ""),
    ] {
        assert_has(&page(source), &format!("<title>{title}</title>\n</head>"));
    }
}

#[test]
fn the_header_element_is_there_without_a_title() {
    let empty = "<div id=\"header\">\n</div>\n<div id=\"content\">";
    assert_has(&page("text"), empty);
    assert_has(&page("= T\n:notitle:\n\ntext"), empty);

    // The details belong to a document with a title.
    let entries = ":author: A B\n:email: a@b.org\n:revnumber: 1\n";
    assert_has(&page(&format!("{entries}\ntext")), empty);
    assert_has(
        &page(&format!("= T\n{entries}\ntext")),
        "<div class=\"details\">",
    );
    let html = page(&format!("= T\n{entries}:notitle:\n\ntext"));
    assert_has(&html, "<div id=\"header\">\n<div class=\"details\">");

    assert_lacks(&page("= T\n:noheader:\n\ntext"), "<div id=\"header\"");
    assert_has(
        &page(":max-width: 10em\n\ntext"),
        "<div id=\"header\" style=\"max-width: 10em;\">\n</div>",
    );
}

#[test]
fn a_preamble_of_comments_is_not_one() {
    for comment in [
        "////\nx\n////\n",
        "[comment]\nx\n",
        "[comment]\n--\nx\n--\n",
        "////\nx\n////\n\n////\ny\n////\n",
    ] {
        let source = format!("= T\n:toc: preamble\n\n{comment}\n== S\n\ntext");
        let html = convert_with(&source, &Options::new());
        assert!(html.starts_with("<div class=\"sect1\">"), "{html}");
    }

    // An attribute entry between them still applies.
    let source =
        "= T\n\n////\nx\n////\n\n:imagesdir: img\n\n////\ny\n////\n\n== S\n\nimage::a.png[]";
    let html = convert_with(source, &Options::new());
    assert_lacks(&html, "preamble");
    assert_has(&html, "src=\"img/a.png\"");

    let html = convert_with("= T\n\n////\nx\n////\n\ntext\n\n== S", &Options::new());
    assert_has(&html, "<div id=\"preamble\">");
}

#[test]
fn attributes_without_a_value_are_set() {
    let options = || Options::new().reference_time(ReferenceTime::from_unix_timestamp(0));
    let expected = [
        ("lang", "<html lang=\"\">"),
        ("app-name", "<meta name=\"application-name\" content=\"\">"),
        ("description", "<meta name=\"description\" content=\"\">"),
        ("keywords", "<meta name=\"keywords\" content=\"\">"),
        ("copyright", "<meta name=\"copyright\" content=\"\">"),
        ("revnumber", "<span id=\"revnumber\">version </span>"),
        ("revnumber", "<div id=\"footer-text\">\nVersion <br>"),
        ("revdate", "<span id=\"revdate\"></span>"),
        ("revremark", "<br><span id=\"revremark\"></span>"),
        ("last-update-label", "\n 1970-01-01 00:00:00 UTC\n"),
        ("css-signature", "<body id=\"\" class=\"article\">"),
    ];

    for (name, element) in expected {
        let by_document = format!("= T\n:{name}:\n\ntext");
        assert_has(&page_with(&by_document, options()), element);
        assert_has(
            &page_with("= T\n\ntext", options().set_attribute(name)),
            element,
        );
        let by_value = options().attribute(name, "");
        assert_has(&page_with("= T\n\ntext", by_value), element);
        assert_lacks(&page_with("= T\n\ntext", options()), element);
    }

    let html = page("= T\n:revnumber: 2\n:revdate:\n\ntext");
    assert_has(&html, "<span id=\"revnumber\">version 2,</span>");

    // A value in the body does not change the head.
    let html = page("= T\n:lang:\n\na\n\n:lang: de\n\nb");
    assert_has(&html, "<html lang=\"\">");

    // The caller's value wins over an empty one in the header.
    let html = page_with("= T\n:lang:\n\ntext", options().attribute("lang", "de"));
    assert_has(&html, "<html lang=\"de\">");
    let html = page_with("= T\n:lang: de\n\ntext", options().attribute("lang", "@"));
    assert_has(&html, "<html lang=\"de\">");
}

#[test]
fn an_attribute_that_the_caller_sets_without_a_value_is_empty() {
    let options = Options::new()
        .set_attribute("stem")
        .set_attribute("docinfo")
        .set_attribute("icons");
    let source = "x [{stem}] [{docinfo}] [{icons}]";
    for mode in [SafeMode::Safe, SafeMode::Server, SafeMode::Secure] {
        let html = convert_with(source, &options.clone().safe_mode(mode));
        assert_has(&html, "<p>x [] [] []</p>");
    }

    let html = page_with("stem:[x]\n\nNOTE: y", options);
    assert_has(&html, "<p>\\$x\\$</p>");
    assert_has(&html, "<img src=\"./images/icons/note.png\"");
    assert_has(&html, "MathJax.js");
}

#[test]
fn nolang_removes_the_lang_attribute() {
    assert_has(&page("= T\n:nolang:\n:lang: de\n\ntext"), "\n<html>\n");
}

#[test]
fn css_signature_is_the_id_of_the_document() {
    let show = || Options::new().set_attribute("showtitle");

    let source = "= T\n:css-signature: sig\n\ntext";
    assert_has(&page(source), "<body id=\"sig\" class=\"article\">");
    assert_has(&embed_with(source, show()), "<h1 id=\"sig\">T</h1>");

    // An explicit id wins, and only the header counts.
    let source = "[[top]]\n= T\n:css-signature: sig\n\ntext";
    assert_has(&page(source), "<body id=\"top\" class=\"article\">");
    assert_has(&embed_with(source, show()), "<h1 id=\"top\">T</h1>");
    let source = "= T\n\n:css-signature: sig\n\ntext";
    assert_has(&page(source), "<body class=\"article\">");
}

#[test]
fn asset_uri_scheme_applies_to_the_web_fonts() {
    let page = |source: &str, options: Options| convert_with(source, &options.standalone(true));

    for (value, url) in [
        ("http", "\"http://fonts.googleapis.com/css"),
        ("", "\"//fonts.googleapis.com/css"),
    ] {
        let source = format!("= T\n:asset-uri-scheme: {value}\n:icons: font\n\ntext");
        let html = page(&source, Options::new().safe_mode(SafeMode::Safe));
        assert_has(&html, url);
        assert_has(
            &html,
            &url.replace("fonts.googleapis.com/css", "cdnjs.cloudflare.com"),
        );
        let html = page("text", Options::new().attribute("asset-uri-scheme", value));
        assert_has(&html, url);
    }
    let html = page("text", Options::new());
    assert_has(&html, "\"https://fonts.googleapis.com/css");
}

#[test]
fn an_author_can_have_a_url() {
    for (address, html) in [
        (
            "https://example.org/~doc",
            "<a href=\"https://example.org/~doc\" class=\"bare\">https://example.org/~doc</a>",
        ),
        (
            "https://example.org/?a&b[Site]",
            "<a href=\"https://example.org/?a&amp;b\">Site</a>",
        ),
        (
            "a&b@c.org",
            "<a href=\"mailto:a&amp;b@c.org\">a&amp;b@c.org</a>",
        ),
        ("a@b.c", "a@b.c"),
        ("javascript:x", "javascript:x"),
    ] {
        let expected = format!("<span id=\"email\" class=\"email\">{html}</span><br>");
        assert_has(&page(&format!("= T\nA B <{address}>\n\ntext")), &expected);
        let entries = format!("= T\n:author: A B\n:email: {address}\n\ntext");
        assert_has(&page(&entries), &expected);
    }
}

#[test]
fn the_first_section_gives_the_level_of_an_outline() {
    let document = load("= T\n\n=== Three\n\n== Two\n\n==== Four");
    assert_eq!(
        convert_outline(&document),
        "<ul class=\"sectlevel2\">\n\
         <li><a href=\"#_three\">Three</a></li>\n\
         <li><a href=\"#_two\">Two</a>\n\
         <ul class=\"sectlevel3\">\n\
         <li><a href=\"#_four\">Four</a></li>\n\
         </ul>\n\
         </li>\n\
         </ul>"
    );
}

#[test]
fn docdate_does_not_change_docdatetime() {
    let options = || Options::new().reference_time(ReferenceTime::from_unix_timestamp(0));
    let source = "= T\n:docdate: x\n:localdate: y\n\n\
        {docdatetime} {docyear} {docdate} {localdatetime} {localyear}";
    let html = page_with(source, options());
    assert_has(
        &html,
        "<p>1970-01-01 00:00:00 UTC 1970 x 1970-01-01 00:00:00 UTC 1970</p>",
    );
    assert_has(&html, "Last updated 1970-01-01 00:00:00 UTC\n");

    // The caller's does, and the document can still set the whole.
    let html = page_with("text", options().attribute("docdate", "2020-01-02"));
    assert_has(&html, "Last updated 2020-01-02 00:00:00 UTC\n");
    let html = page_with("= T\n:docdatetime: z\n\ntext", options());
    assert_has(&html, "Last updated z\n");
    let html = page_with(
        "= T\n:docdatetime: z\n\ntext",
        options().attribute("docdatetime", "w"),
    );
    assert_has(&html, "Last updated w\n");
}

#[test]
fn the_input_file_decides_its_attributes() {
    let dir = scratch(
        "names",
        &[("test.adoc", "{docname}{docfilesuffix} {docfile} {docdir}")],
    );
    let given = |options: Options| {
        options
            .safe_mode(SafeMode::Safe)
            .attribute("docname", "other")
            .attribute("docfilesuffix", ".txt")
            .attribute("docfile", "/x/other.txt")
            .attribute("docdir", "/x")
    };

    let file = dir.join("test.adoc");
    let html = convert_file_with(&file, &given(Options::new()).standalone(false))
        .expect("a readable file");
    let expected = format!("<p>test.adoc {} {}</p>", file.display(), dir.display());
    let _ = std::fs::remove_dir_all(&dir);
    assert_has(&html, &expected);

    // Without a file, the caller does.
    let html = convert_with("{docname}{docfilesuffix}", &given(Options::new()));
    assert_has(&html, "<p>other.txt</p>");
}

#[test]
fn docinfo_files_are_normalized() {
    let dir = scratch("docinfo", &[("docinfo.html", "\u{feff}<a>  \r\n<b>\r\n")]);
    let options = Options::new()
        .safe_mode(SafeMode::Safe)
        .base_dir(&dir)
        .attribute("docinfo", "shared");
    let html = page_with("text", options);
    let _ = std::fs::remove_dir_all(&dir);
    assert_has(&html, "</title>\n<a>\n<b>\n</head>");
}

#[test]
fn docinfo_drops_a_line_with_an_attribute_that_only_the_body_sets() {
    let files = [
        ("docinfo.html", "<!--{late}-->"),
        ("docinfo-footer.html", "<!--{late} footer-->"),
    ];
    let dir = scratch("drop-line", &files);
    let options = Options::new()
        .safe_mode(SafeMode::Safe)
        .base_dir(&dir)
        .attribute("attribute-missing", "drop-line")
        .attribute("docinfo", "shared");
    let html = page_with("= T\n\na\n\n:late: x\n\nb", options.clone());
    let discarded = page_with("= T\n\na\n\n:late: x\n", options);
    let _ = std::fs::remove_dir_all(&dir);

    assert_lacks(&html, "<!--x-->");
    assert_has(&html, "<!--x footer-->");
    assert_lacks(&discarded, "footer-->");
}

#[test]
fn max_width_applies_only_to_a_whole_page() {
    let footnotes = "<div id=\"footnotes\" style=\"max-width: 70em;\">";
    let options = || Options::new().attribute("max-width", "70em");
    assert_has(&page_with("x.footnote:[y]", options()), footnotes);
    let html = embed_with("x.footnote:[y]", options());
    assert_has(&html, "<div id=\"footnotes\">");
    assert_lacks(&html, "max-width");
}
