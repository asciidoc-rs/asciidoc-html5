//! Coverage of this crate's *Differences from Asciidoctor* documentation page:
//! each difference it lists is one that the output shows.

use std::path::{Path, PathBuf};

use crate::{
    convert, convert_file_with, convert_with, convert_with_writer,
    tests::{assert_html::assert_css, sdd::*},
    Asset, AssetWriter, Options, SafeMode,
};

track_file!("docs/modules/ROOT/pages/differences.adoc");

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
* An empty `table-caption` or `appendix-caption` turns the numbered label off, like
an unset one. Asciidoctor drops the word but keeps the number.
* A file that includes itself is repeated once. Asciidoctor repeats it up to the
maximum include depth.

"#
    );

    assert_css(&convert("a\n\n  ---"), ".literalblock pre", 1);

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

    let dir = std::env::temp_dir().join(format!("adoc-differences-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let file = dir.join("doc.adoc");
    std::fs::write(&file, "x\n\ninclude::doc.adoc[]\n").expect("write scratch file");
    let options = Options::new().safe_mode(SafeMode::Safe).standalone(false);
    let html = convert_file_with(&file, &options).expect("a readable file");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(html.matches("<p>x</p>").count(), 2);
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
