//! Coverage of this crate's *Differences from Asciidoctor* documentation page:
//! each difference it lists is one that the output shows.

use std::path::{Path, PathBuf};

use crate::{
    convert, convert_file_with, convert_with, convert_with_writer, load_with,
    tests::{assert_html::assert_css, sdd::*},
    Asset, AssetWriter, Options, SafeMode,
};

track_file!("docs/modules/ROOT/pages/differences.adoc");

/// A directory for the files of one test, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("adoc-differences-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, content).expect("write scratch file");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

non_normative!(
    r#"
= Differences from Asciidoctor
:navtitle: Differences from Asciidoctor
:description: Where the output of asciidoc-html5 deliberately differs from that of Asciidoctor's html5 backend.

`asciidoc-html5` aims to produce the same output as Asciidoctor 2.0.26. This page
lists the places where it deliberately does not. The pages about each feature list
what is not supported.

[NOTE]
====
The prose on this page is non-normative documentation. The differences it lists
are normative: they are verified against the implementation, so the documented
behavior is guaranteed.
====

"#
);

#[test]
fn links_and_macros() {
    verifies!(
        r#"
== Links and macros

* A link to a `javascript:` or `data:` address stays text, with a warning.
Asciidoctor makes it a link.
* A `btn:`, `kbd:` or `menu:` macro whose content has formatting or a passthrough
in it stays source text: `btn:[*Save*]` is not shown as a button.
* `link=self` on an inline image links to the image. Asciidoctor links to an
address named `self`.
* `window=_blank` works on a cross reference to the same document. Asciidoctor
ignores it there.

"#
    );

    let html = convert("link:javascript:x[a] link:data:x[b]");
    assert!(html.contains("<p>link:javascript:x[a] link:data:x[b]</p>"));

    let html = convert(":experimental:\n\nbtn:[*Save*]");
    assert!(html.contains("<p>btn:[<strong>Save</strong>]</p>"));

    let html = convert("image:a.png[A,link=self]");
    assert!(html.contains("<a class=\"image\" href=\"a.png\">"));

    let html = convert("[#a]\nT xref:a[T,window=_blank]");
    assert!(html.contains("<a href=\"#a\" target=\"_blank\" rel=\"noopener\">T</a>"));
}

#[test]
fn formatted_text() {
    verifies!(
        r#"
== Formatted text

* An attribute list in front of formatted text is read in full, so that
`[role=foo]\*x*` has the role `foo`. Asciidoctor takes `role=foo` as the role.
* Formatting marks that cross each other stay source text in part. Asciidoctor
writes overlapping HTML elements.

"#
    );

    assert!(convert("[role=foo]*x*").contains("<strong class=\"foo\">x</strong>"));
    assert!(convert("_a `b_ and` c d").contains("<p>_a <code>b_ and</code> c d</p>"));
}

#[test]
fn blocks_and_sections() {
    verifies!(
        r#"
== Blocks and sections

* A line `---` indented by one to three spaces is a literal paragraph. Asciidoctor
makes it a thematic break.
* A footnote in a section title does not add its number to the id of the section,
and every footnote has its own number. Asciidoctor can give two footnotes the same
number and id.
* A cross reference in a section title to a later section always shows the title of
that section. Asciidoctor shows its id in brackets if the id of the section with the
reference is generated from the title.
* A column width of 0 in `cols` counts as 1, so that `cols="0,1"` makes two columns of
the same width. Asciidoctor gives the first one no width.
* An empty `table-caption` or `appendix-caption` turns the numbered label off, like
an unset one. Asciidoctor drops the word but keeps the number.
* A block with the style `partintro` is in the output. Asciidoctor leaves it out of a
document whose doctype is not `book`, with an error.
* An `include` directive for a file that is already being included with the same
attributes stays text, with an error. This is so even if a condition in the file
would end the repetition. A document that includes itself is therefore repeated
once. Asciidoctor follows such an `include` until the condition or the maximum
include depth stops it.

"#
    );

    assert_css(&convert("a\n\n  ---"), ".literalblock pre", 1);

    let html = convert("== See <<b>>\n\n[#b]\n== Later");
    assert!(
        html.contains("<h2 id=\"_see_b\">See <a href=\"#b\">Later</a></h2>"),
        "{html}"
    );

    // With an id of its own, the section looks the same in Asciidoctor.
    let html = convert("[#a]\n== See <<b>>\n\n[#b]\n== Later");
    assert!(
        html.contains("<h2 id=\"a\">See <a href=\"#b\">Later</a></h2>"),
        "{html}"
    );

    let html = convert("[cols=\"0,1\"]\n|===\n|a |b\n|===");
    assert_eq!(html.matches("<col style=\"width: 50%;\">").count(), 2);

    assert!(convert("[partintro]\na").contains("<p>a</p>"));

    let html = convert("== A footnote:[x]\n\nb footnote:[y]");
    assert!(html.contains("<h2 id=\"_a\">"));
    assert_css(&html, "#_footnotedef_1", 1);
    assert_css(&html, "#_footnotedef_2", 1);

    let captions = Options::new()
        .attribute("table-caption", "")
        .attribute("appendix-caption", "");
    let html = convert_with(".T\n|===\n|a\n|===\n\n[appendix]\n== App", &captions);
    assert!(html.contains("<caption class=\"title\">T</caption>"));
    assert!(html.contains("<h2 id=\"_app\">A. App</h2>"));

    let scratch = Scratch::new("includes");
    let options = Options::new().safe_mode(SafeMode::Safe).standalone(false);
    let doc = scratch.write("doc.adoc", "x\n\ninclude::doc.adoc[]\n");
    let html = convert_file_with(&doc, &options).expect("a readable file");
    assert_eq!(html.matches("<p>x</p>").count(), 2);
    assert!(html.contains("<p>include::doc.adoc[]</p>"));

    scratch.write(
        "guarded.adoc",
        "x\n\nifndef::done[]\n:done:\ninclude::guarded.adoc[]\nendif::[]\n",
    );
    let doc = scratch.write("main.adoc", "include::guarded.adoc[]\n");
    let html = convert_file_with(&doc, &options).expect("a readable file");
    assert_eq!(html.matches("<p>x</p>").count(), 1);
    assert!(html.contains("<p>include::guarded.adoc[]</p>"));

    // Other attributes make it another include.
    scratch.write(
        "tagged.adoc",
        "include::tagged.adoc[tag=a]\n\n// tag::a[]\nx\n// end::a[]\n",
    );
    let doc = scratch.write("main.adoc", "include::tagged.adoc[]\n");
    let html = convert_file_with(&doc, &options).expect("a readable file");
    assert_eq!(html.matches("<p>x</p>").count(), 2);
    assert!(!html.contains("include::"));
}

#[test]
fn safe_modes() {
    verifies!(
        r#"
== Safe modes

The xref:safe-modes.adoc[safe modes] are stricter than in Asciidoctor in these
places:

* In `server` mode, a document that sets `docinfo` does not get its docinfo files.
Set the attribute from the CLI or the API instead.
Asciidoctor documents the same rule but does not apply it.
* In `safe` and `server` mode, the value of an attribute is cut off after 4,096
bytes, without a warning. Asciidoctor does this only in `secure` mode. To change
the limit, set `max-attribute-value-size` from the CLI or the API.
* A document cannot set the `safe-mode-<name>` attribute of another mode. In
Asciidoctor, `:safe-mode-unsafe:` works in every mode.
* In `safe` and `server` mode, a symbolic link in the base directory that leads out
of it is not followed. This applies to every file that a document can name: an
include, a docinfo file, a stylesheet, and an image or icon to embed. Asciidoctor
checks only the path of the link, and reads the file.

"#
    );

    let scratch = Scratch::new("safe-modes");
    scratch.write("docinfo.html", "<!-- docinfo -->");

    // The document's own `docinfo` counts in `safe` mode but not in `server`
    // mode, where the caller's still does.
    let options = |mode| {
        Options::new()
            .safe_mode(mode)
            .standalone(true)
            .base_dir(scratch.0.clone())
    };
    let source = "= T\n:docinfo: shared\n\nx";
    let has_docinfo = |html: String| html.contains("<!-- docinfo -->");
    assert!(has_docinfo(convert_with(source, &options(SafeMode::Safe))));
    assert!(!has_docinfo(convert_with(
        source,
        &options(SafeMode::Server)
    )));
    assert!(has_docinfo(convert_with(
        "= T\n\nx",
        &options(SafeMode::Server).attribute("docinfo", "shared")
    )));

    let source = format!(":big: {}\n\n{{big}}", "x".repeat(5000));
    for (mode, length) in [
        (SafeMode::Unsafe, 5000),
        (SafeMode::Safe, 4096),
        (SafeMode::Server, 4096),
        (SafeMode::Secure, 4096),
    ] {
        let options = Options::new().safe_mode(mode);
        let html = convert_with(&source, &options);
        assert_eq!(html.matches('x').count(), length, "{mode:?}");
        assert_eq!(load_with(&source, &options).warnings().count(), 0);

        let raised = options.attribute("max-attribute-value-size", "4500");
        let html = convert_with(&source, &raised);
        assert_eq!(html.matches('x').count(), 4500, "{mode:?}");
    }

    let html = convert_with(
        ":safe-mode-unsafe:\n\nx\n\nifdef::safe-mode-unsafe[y]",
        &Options::new().safe_mode(SafeMode::Server),
    );
    assert!(html.contains("<p>x</p>"));
    assert!(!html.contains("<p>y</p>"));
}

// The part of the list above that needs a symbolic link.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_base_directory_is_not_followed() {
    let scratch = Scratch::new("links");
    let base = scratch.0.join("base");
    std::fs::create_dir_all(&base).expect("create base dir");

    // Each file holds a marker, in a form that its use keeps in the page.
    for (name, content) in [
        ("part.adoc", "MARKER include"),
        ("docinfo.html", "<!-- MARKER docinfo -->"),
        ("style.css", "/*! MARKER stylesheet */"),
        ("image.svg", "<svg><text>MARKER image</text></svg>"),
        ("icon.png", "icon"),
    ] {
        scratch.write(name, content);
        std::os::unix::fs::symlink(Path::new("..").join(name), base.join(name))
            .expect("create symlink");
    }

    let source = "= T\n:docinfo: shared\n:data-uri:\n:icons: image\n:iconsdir: .\n\n\
                  include::part.adoc[]\n\nimage::image.svg[opts=inline]\n\nicon:icon[]";
    let convert = |mode| {
        convert_with(
            source,
            &Options::new()
                .safe_mode(mode)
                .standalone(true)
                .attribute("stylesheet", "style.css")
                .attribute("docinfo", "shared")
                .base_dir(base.clone()),
        )
    };

    // "icon" in base64.
    let icon = "data:image/png;base64,aWNvbg==";

    let html = convert(SafeMode::Unsafe);
    for marker in ["include", "docinfo", "stylesheet", "image"] {
        assert!(html.contains(&format!("MARKER {marker}")), "{marker}");
    }
    assert!(html.contains(icon));

    for mode in [SafeMode::Safe, SafeMode::Server] {
        let html = convert(mode);
        assert!(!html.contains("MARKER"), "{mode:?}: {html}");
        assert!(!html.contains(icon), "{mode:?}: {html}");
    }
}

#[test]
fn warnings() {
    verifies!(
        r#"
== Warnings

The wording of a warning is not meant to match Asciidoctor's, so a program that
reads the messages has to know both. These are the most common ones that differ:

[cols="1,1"]
|===
|Asciidoctor |`asciidoc-html5`

|`unterminated listing block`
|`closing marker for delimited block not found`

|`section title out of sequence`
|`section heading level skipped`

|`id assigned to block already in use: a`
|`duplicate ID: "a" is already registered`

|`multiple ids detected in style attribute`
|`multiple IDs were found in a shorthand element attribute; only the last one is used`

|`level 0 sections can only be used when doctype is book`
|`level 0 section headings not supported`

|`dropping cell because it exceeds specified number of columns`
|`dropping table cell because it exceeds the specified number of columns`

|`dropping cells from incomplete row detected end of table`
|`dropping cells from incomplete row; detected end of table`

|`table missing leading separator; recovering automatically`
|`table is missing a leading separator; recovering automatically`

|`invalid substitution type for paragraph: a`
|`invalid substitution type for block: a`

|`unknown style for paragraph: a`
|`unknown style for paragraph block: a`
|===

Some warnings also differ in what they report:

* A missing include file is named as the document writes it. Asciidoctor gives the
full path.
* A warning about the tags of an include file names the tag, but not the file or the
line in it.
* A warning about an `endif` that does not match does not say which one was expected.
* A duplicate id is reported at the line that sets the id. Asciidoctor gives the
line of the block or section title below it.
* An `ifdef`, `ifndef` or `ifeval` without an `endif` is reported at its own line.
Asciidoctor gives the last line of the file.
* An undefined cross reference, a reference to a missing attribute and an unknown
footnote are reported with their line. Asciidoctor gives none.
* There are warnings for things that Asciidoctor passes over in silence: a block
title or attribute list with no block after it, a block anchor whose name is empty
or not valid, and a section title below the deepest level.

"#
    );

    let scratch = Scratch::new("warnings");
    scratch.write("tags.txt", "tag::a[]\nx\n");

    // The line and message of each warning for `source`.
    let warnings = |source: &str| -> Vec<(usize, String)> {
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .base_dir(scratch.0.clone());
        let document = load_with(source, &options);
        let warnings = document
            .warnings()
            .map(|warning| {
                let line = match &warning.origin {
                    Some(origin) => origin.line,
                    None => document.origin_of(warning.location).line,
                };
                (line, warning.kind.to_string())
            })
            .collect();
        warnings
    };

    // The messages in the table.
    for (source, line, message) in [
        ("----\nx", 1, "closing marker for delimited block not found"),
        (
            "[#a]\nx\n\n[#a]\ny",
            4,
            "duplicate ID: \"a\" is already registered",
        ),
        (
            "[#a#b]\nx",
            1,
            "multiple IDs were found in a shorthand element attribute; only the last one is used",
        ),
        (
            "= T\n\nx\n\n= U",
            5,
            "level 0 section headings not supported",
        ),
        (
            "[cols=1]\n|===\n2+|a\n|===",
            3,
            "dropping table cell because it exceeds the specified number of columns",
        ),
        (
            "|===\n|a |b\n\n|c\n|===",
            4,
            "dropping cells from incomplete row; detected end of table",
        ),
        (
            "|===\na | b\n|===",
            2,
            "table is missing a leading separator; recovering automatically",
        ),
        ("[subs=a]\nx", 1, "invalid substitution type for block: a"),
        ("[a]\nx", 2, "unknown style for paragraph block: a"),
    ] {
        assert_eq!(warnings(source), [(line, message.to_string())]);
    }

    let skipped = warnings("== A\n\n==== B");
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].1.starts_with("section heading level skipped"));

    // What the warnings in the list report.
    for (source, line, message) in [
        (
            "include::nope.adoc[]",
            1,
            "include file not found: nope.adoc",
        ),
        (
            "include::tags.txt[tag=b]",
            1,
            "tag 'b' not found in include file",
        ),
        (
            "include::tags.txt[tag=a]",
            1,
            "detected unclosed tag in include file: 'a'",
        ),
        (
            "== A\n\n[#a]\n== B\n\n[#a]\n== C",
            6,
            "duplicate ID: \"a\" is already registered",
        ),
        (
            "x\n\nifndef::a[]\ny\n\nz",
            3,
            "detected unterminated preprocessor conditional directive: ifndef::a[]",
        ),
        ("x\n\n<<a>>", 3, "possible invalid reference: a"),
        (
            ":attribute-missing: warn\n\n{a}",
            3,
            "skipping reference to missing attribute: a",
        ),
        ("x\n\nfootnote:a[]", 3, "invalid footnote reference: a"),
        (
            "x\n\n.T",
            3,
            "a block title or attribute list was found without a subsequent block",
        ),
        ("[[]]\nx", 1, "block anchor name is empty"),
        (
            "[[1a]]\nx",
            1,
            "block anchor name contains invalid name characters",
        ),
        (
            "======= A",
            1,
            "section heading level exceeds maximum (maximum 5, found 6)",
        ),
    ] {
        assert_eq!(warnings(source), [(line, message.to_string())]);
    }

    assert_eq!(
        warnings("ifdef::backend[]\nx\nendif::a[]"),
        [
            (
                1,
                "detected unterminated preprocessor conditional directive: ifdef::backend[]"
                    .to_string()
            ),
            (
                3,
                "mismatched preprocessor directive: endif::a[]".to_string()
            ),
        ]
    );
}

#[test]
fn the_page() {
    verifies!(
        r#"
== The page

* The page is always UTF-8 and says so, whatever the value of `encoding`.
* The `generator` element names `asciidoc-html5` and its version.
* A double quote is escaped in the values of HTML attributes,
such as the ones of the `<meta>` elements, `css-signature`, and the target of a
video. Asciidoctor writes most of them as they are.
* An `asset-uri-scheme` other than `http`, `https` or empty counts as `https`.
* An `eqnums` other than `none` or `all` is written as `AMS`, which is how MathJax
treats it.
* `stem`, `docinfo` and `icons` have a default value if the document sets them
without one, so that `\{stem}` gives `asciimath`. In Asciidoctor they are empty.
* An empty `toc-class` counts as unset.
* `version-label`, `last-update-label`, `toc-title` and `untitled-label` count only in
the document header. In Asciidoctor, the body of a document can change them too.
* An email address in an `:author:` entry, as in `:author: Jane <jane@example.org>`, is
the email of the author. Asciidoctor makes it part of the name.
* With `copycss`, a `stylesdir` that a document sets with a `&`, `<` or `>` in it
names the directory of the copied stylesheet as it is, so that the link works.
Asciidoctor writes `+&amp;+` into the name of the directory.

"#
    );

    let page = |source: &str| convert_with(source, &Options::new().standalone(true));

    let html = page("= T\n:encoding: ISO-8859-1\n:css-signature: a\"b\n:description: c\"d");
    assert!(html.contains("<meta charset=\"UTF-8\">"));
    assert!(html.contains(concat!(
        "<meta name=\"generator\" content=\"asciidoc-html5 ",
        env!("CARGO_PKG_VERSION"),
        "\">"
    )));
    assert!(html.contains("<body id=\"a&quot;b\" class=\"article\">"));
    assert!(html.contains("<meta name=\"description\" content=\"c&quot;d\">"));

    assert!(convert("video::a\"b.mp4[]").contains("<video src=\"a&quot;b.mp4\" controls>"));

    let html = page("= T\n:stem:\n:asset-uri-scheme: ftp\n:eqnums: yes");
    assert!(html.contains("autoNumber: \"AMS\""));
    assert!(html.contains("<script src=\"https://cdnjs.cloudflare.com/"));

    let html = convert_with(
        "= T\n:stem:\n:docinfo:\n:icons:\n\n{stem} {docinfo} {icons}",
        &Options::new().safe_mode(SafeMode::Safe),
    );
    assert!(html.contains("<p>asciimath private image</p>"));

    let html = page("= T\n:toc:\n:toc-class:\n\n== S");
    assert!(html.contains("<div id=\"toc\" class=\"toc\">"));

    let labels = ":version-label: V\n:last-update-label: L\n:toc-title: C\n:untitled-label: U\n";
    let uses = "{version-label} {last-update-label} {toc-title} {untitled-label}";
    assert!(convert(&format!("= T\n{labels}\n{uses}")).contains("<p>V L C U</p>"));
    assert!(convert(&format!("= T\n\na\n\n{labels}\n{uses}"))
        .contains("<p>Version Last updated Table of Contents Untitled</p>"));

    let html = page("= T\n:author: Jane <jane@example.org>\n\n{email}");
    assert!(html.contains("<meta name=\"author\" content=\"Jane\">"));
    assert!(html.contains("<span id=\"author\" class=\"author\">Jane</span>"));
    assert!(html.contains("<p><a href=\"mailto:jane@example.org\">jane@example.org</a></p>"));

    // The path of each asset that a conversion writes.
    #[derive(Default)]
    struct Paths(Vec<PathBuf>);

    impl AssetWriter for Paths {
        fn write_asset(&mut self, asset: &Asset<'_>) -> std::io::Result<()> {
            self.0.push(asset.path().to_path_buf());
            Ok(())
        }
    }

    let mut paths = Paths::default();
    let html = convert_with_writer(
        "= T\n:linkcss:\n:copycss:\n:stylesdir: a&b",
        &Options::new().standalone(true).safe_mode(SafeMode::Safe),
        &mut paths,
    )
    .expect("a conversion");
    assert!(html.contains("href=\"a&amp;b/asciidoctor.css\""));
    assert_eq!(paths.0, [Path::new("a&b/asciidoctor.css")]);
}

non_normative!(
    r#"
== The command line

The xref:cli:options.adoc#differences[differences between the `adoc` and `asciidoctor`
commands] are on the page about the CLI options.
"#
);
