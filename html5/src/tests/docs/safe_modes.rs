use std::{fs, path::PathBuf};

use asciidoc_parser::parser::{
    IncludeContent, IncludeContext, IncludeFileHandler, IncludeResolution,
};

use crate::{tests::sdd::*, DirAssetWriter, Options, SafeMode};

// These tests assert the standalone document shell (its stylesheet linking), so
// they render in standalone mode explicitly. The string entry points default to
// embedded, body-only output.
fn convert(source: &str) -> String {
    crate::convert_with(source, &Options::new().standalone(true))
}

fn convert_with(source: &str, options: &Options) -> String {
    crate::convert_with(source, &options.clone().standalone(true))
}

track_file!("docs/modules/ROOT/pages/safe-modes.adoc");

// This crate's "Safe Modes" page. It documents the four safe modes and their
// levels, how the safe mode is set, its effect on the default stylesheet, and
// the `safe-mode-*` attributes a document can reference. Every concrete claim
// is verified against `asciidoc_html5`. Tracked from the library crate; the
// CLI's own default (`unsafe`) is verified on xref cli:set-safe-mode.

non_normative!(
    r#"
= Safe Modes
:navtitle: Safe Modes
:description: How asciidoc-html5's safe mode controls security-sensitive rendering and whether the default stylesheet is linked or embedded.
:url-api: https://docs.rs/asciidoc-html5/latest/asciidoc_html5

`asciidoc-html5` models Asciidoctor's _safe mode_: a security level that controls
how far a document may reach outside itself while it is processed. There are four
modes, in order of increasing safety -- `unsafe`, `safe`, `server`, and `secure`
-- and each includes the restrictions of the modes below it.

[NOTE]
====
The prose on this page is non-normative documentation. The `adoc` and API
invocations it shows are normative: they are verified against the
implementation, so the documented behavior is guaranteed.
====

"#
);

// The four modes and their numeric levels, and the API default (`secure`).
#[test]
fn the_four_modes_and_levels() {
    verifies!(
        r#"
== The four modes

Each mode has a name and a numeric level:

[cols="1,1,3"]
|===
|Mode |Level |Summary

|`unsafe` |0 |No safe-mode restrictions. The default for the `adoc` command.
|`safe` |1 |Keeps file access within the document's own directory tree.
|`server` |10 |A document may not change settings that affect its own conversion.
|`secure` |20 |The most restrictive mode; links the stylesheet. The API default.
|===

Set the safe mode xref:cli:set-safe-mode.adoc[from the CLI] with `-S`/`--safe-mode`,
or xref:api:set-safe-mode.adoc[from the API] with
{url-api}/struct.Options.html#method.safe_mode[`Options::safe_mode`]. The
defaults differ to match Asciidoctor: the API defaults to `secure`, while the
`adoc` command defaults to `unsafe`.

"#
    );

    assert_eq!(SafeMode::Unsafe as u8, 0);
    assert_eq!(SafeMode::Safe as u8, 1);
    assert_eq!(SafeMode::Server as u8, 10);
    assert_eq!(SafeMode::Secure as u8, 20);

    // The API default (no safe mode set) is `secure`, which links the
    // stylesheet.
    assert!(convert("= Doc\n\nBody.").contains("./asciidoctor.css"));
}

// The stylesheet link-versus-embed effect: the exact snippet the page shows.
#[test]
fn the_safe_mode_controls_stylesheet_linking() {
    verifies!(
        r#"
== Effect on the default stylesheet

The safe mode's most visible effect is whether the
xref:generate-html:default-stylesheet.adoc[default stylesheet] is _linked_ or
_embedded_. Under `secure`, the converter links to _asciidoctor.css_ (a secure
processor does not read the stylesheet file in order to embed it); under a lower
mode, it embeds the stylesheet inline:

[,rust]
----
use asciidoc_html5::{convert, convert_with, Options, SafeMode};

// Secure (the API default) links the stylesheet.
assert!(convert("= Doc\n\nBody.").contains("./asciidoctor.css"));

// A lower mode embeds it inline.
let html = convert_with("= Doc\n\nBody.", &Options::new().safe_mode(SafeMode::Server));
assert!(html.contains("<style>"));
----

"#
    );

    // Secure (the API default) links the stylesheet.
    assert!(convert("= Doc\n\nBody.").contains("./asciidoctor.css"));

    // A lower mode embeds it inline.
    let html = convert_with(
        "= Doc\n\nBody.",
        &Options::new().safe_mode(SafeMode::Server),
    );
    assert!(html.contains("<style>"));
}

// A document can reference the current safe mode through the built-in
// attributes.
#[test]
fn a_document_can_reference_the_safe_mode() {
    verifies!(
        r#"
== Reference the safe mode from a document

The current safe mode is available to a document through three built-in
attributes, so content can adapt to it:

* `safe-mode-name` -- the mode name (`unsafe`, `safe`, `server`, or `secure`).
* `safe-mode-level` -- the numeric level (`0`, `1`, `10`, or `20`).
* `safe-mode-<name>` -- set only for the active mode, so `ifdef::safe-mode-secure[]` gates content on it.

For example, this document reports its level and shows a line only under `secure`:

[,asciidoc]
----
The current level is {safe-mode-level}.

ifdef::safe-mode-secure[]
Running securely.
endif::safe-mode-secure[]
----

"#
    );

    // `safe-mode-name` and `safe-mode-level` resolve to the current mode.
    let secure = convert("= Doc\n\nlevel={safe-mode-level} name={safe-mode-name}");
    assert!(secure.contains("level=20"));
    assert!(secure.contains("name=secure"));

    // `safe-mode-<name>` is set only for the active mode, so `ifdef` gates on
    // it.
    let gated =
        "= Doc\n\nifdef::safe-mode-secure[]\nRunning securely.\nendif::safe-mode-secure[]\n";
    assert!(convert(gated).contains("Running securely."));
    assert!(
        !convert_with(gated, &Options::new().safe_mode(SafeMode::Unsafe))
            .contains("Running securely.")
    );
}

non_normative!(
    r#"
These attributes can only be established when the document is processed; a
document cannot change them itself.

"#
);

// The features that the safe mode turns off.
#[test]
fn the_safe_mode_governs_features() {
    verifies!(
        r#"
== What else the safe mode governs

* Under `secure`, `include::` directives become links, docinfo is dropped, a
document cannot turn on `icons`, images are not embedded under `data-uri`, and an
SVG image with `opts=interactive` or `opts=inline` is a plain `<img>`.
* Under `server` and `secure`, a document cannot turn on `docinfo`,
`source-highlighter` or `copycss`, and `docdir` and `docfile` do not reveal where
the document is.
* In every mode, a document cannot change `backend` or `doctype`.

"#
    );

    let dir = scratch("governs");
    let source = "= Doc\n:icons:\n:docinfo: shared\n:source-highlighter: highlight.js\n\
        :linkcss:\n:doctype: book\n:backend: docbook5\n\n\
        include::part.adoc[]\n\n\
        image::pic.svg[opts=inline]\n\n\
        image::pic.svg[opts=interactive]\n\n\
        [source,rust]\n----\nfn f() {}\n----\n\n\
        NOTE: a note\n\n\
        docdir=[{docdir}] docfile=[{docfile}] {doctype} {backend}\n";
    let html = |mode| {
        convert_with(
            source,
            &Options::new()
                .safe_mode(mode)
                .input_file(dir.join("doc.adoc"))
                .set_attribute("data-uri"),
        )
    };
    let dir_name = dir.file_name().unwrap().to_str().unwrap();

    let secure = html(SafeMode::Secure);
    assert!(secure.contains(r#"<a href="part.adoc""#), "{secure}");
    assert!(!secure.contains("included text"));
    assert!(secure.contains(r#"<div class="title">Note</div>"#));
    assert!(!secure.contains("data:"));
    assert!(!secure.contains("<object"));
    assert!(!secure.contains("<svg"));
    assert_eq!(secure.matches(r#"<img src="pic.svg""#).count(), 2);

    let server = html(SafeMode::Server);
    assert!(server.contains("included text"));
    assert!(server.contains("<object"));
    assert!(server.contains("<svg"));
    assert!(server.contains("data:"));

    for html in [&server, &secure] {
        assert!(!html.contains("docinfo-marker"));
        assert!(!html.contains("highlightjs"));
        assert!(html.contains("docdir=[]"));
        assert!(html.contains("docfile=[doc.adoc]"));
    }

    let safe = html(SafeMode::Safe);
    assert!(safe.contains("docinfo-marker"));
    assert!(safe.contains("highlightjs"));
    assert!(safe.contains(dir_name));

    for html in [&safe, &server, &secure] {
        assert!(html.contains("article html5"), "{html}");
    }

    let _ = fs::remove_dir_all(dir);
}

// What each mode may read and write.
#[test]
fn the_safe_mode_limits_files() {
    verifies!(
        r#"
== The files that a document can read and write

These are the files that a conversion reads for a document, apart from the document
itself:

* the targets of `include::` directives
* docinfo files
* a custom stylesheet, to embed or to copy it
* an SVG image with `opts=inline`
* with `data-uri`, the images and the image-mode icons

The safe mode decides which of them it may read:

`unsafe`:: Any file that the process can read. An `include::` directive can show the
contents of any text file.
`safe` and `server`:: Files in the base directory. A symbolic link that leads out of
it is not followed.
`secure`:: None. The exception is a custom stylesheet in the base directory, and only
if the caller unsets `linkcss`.

The base directory is the one that contains the document, unless you set another.
The API has none for a string, unless you set
{url-api}/struct.Options.html#method.base_dir[`Options::base_dir`],
{url-api}/struct.Options.html#method.input_file[`Options::input_file`] or the `docdir` attribute. Without one, a conversion reads no
files, whatever the safe mode.

All of this is about the files that `asciidoc-html5` reads itself. If you supply a
handler, such as
{url-api}/struct.Options.html#method.include_file_handler[`Options::include_file_handler`], it decides what to read for the
files that it is asked for. It is not asked for any under `secure`.

The library writes one file at most, and only if you call a `_with_writer` entry
point: the linked stylesheet, copied under `copycss`. The `adoc` command writes it
as well, beside the HTML file. Under `unsafe`, a document can make `adoc` write the
copy anywhere; with the API, the writer decides whether to allow that. Under `safe`,
the copy stays in the output directory, but it can replace a file there. Under `server`, there is a copy only if the caller sets
`copycss`. Under `secure`, there is none.

The name of the HTML file is not up to the safe mode. The `outfilesuffix` of a
document replaces its `.html` extension, but cannot move the file to another
directory. Use `-o` to choose the name yourself.

A conversion does not read over the network in any mode, even with
`allow-uri-read`.

"#
    );

    let dir = scratch("files");
    let base = dir.join("base");
    let options = |mode| Options::new().safe_mode(mode).base_dir(&base);

    // Reads outside of the base directory, for each kind of file.
    let source = "= Doc\n:stylesheet: ../outside.css\n:docinfo: shared\n:docinfodir: ..\n\n\
        include::../outside.adoc[]\n\n\
        image::../outside.svg[opts=inline]\n\n\
        image::../outside.png[]\n";
    let markers = [
        "outside-css",
        "docinfo-marker",
        "outside text",
        "outside-svg",
        // "outside-png" in Base64.
        "b3V0c2lkZS1wbmc=",
    ];
    for mode in [
        SafeMode::Unsafe,
        SafeMode::Safe,
        SafeMode::Server,
        SafeMode::Secure,
    ] {
        let html = convert_with(source, &options(mode).set_attribute("data-uri"));
        for marker in markers {
            assert_eq!(
                html.contains(marker),
                mode == SafeMode::Unsafe,
                "{marker}: {html}"
            );
        }
    }

    // A symbolic link out of the base directory.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.join("outside.adoc"), base.join("link.adoc")).unwrap();
        let source = "include::link.adoc[]";
        for mode in [SafeMode::Safe, SafeMode::Server] {
            assert!(!convert_with(source, &options(mode)).contains("outside text"));
        }
        assert!(convert_with(source, &options(SafeMode::Unsafe)).contains("outside text"));
    }

    // Under `secure`, only the caller can have a stylesheet embedded, and only
    // from the base directory.
    let secure = options(SafeMode::Secure);
    let own = "= Doc\n:stylesheet: own.css\n:!linkcss:\n\nBody.";
    assert!(!convert_with(own, &secure).contains("own-css"));
    let embedding = secure.unset_attribute("linkcss");
    assert!(convert_with(own, &embedding).contains("own-css"));
    let outside = "= Doc\n:stylesheet: ../outside.css\n\nBody.";
    assert!(!convert_with(outside, &embedding).contains("outside-css"));

    // Without a base directory, nothing is read.
    let source = format!("include::{}[]", base.join("part.adoc").display());
    let html = convert_with(&source, &Options::new().safe_mode(SafeMode::Unsafe));
    assert!(!html.contains("included text"));

    // The `docdir` attribute gives one, but not if the document sets it.
    let docdir = base.display().to_string();
    let options_with_docdir = Options::new()
        .safe_mode(SafeMode::Safe)
        .attribute("docdir", &docdir);
    let html = convert_with("include::part.adoc[]", &options_with_docdir);
    assert!(html.contains("included text"));
    let source = format!(":docdir: {docdir}\n\ninclude::part.adoc[]");
    let html = convert_with(&source, &Options::new().safe_mode(SafeMode::Unsafe));
    assert!(!html.contains("included text"));

    // A handler from the caller is not confined, and not used under `secure`.
    #[derive(Debug)]
    struct Handler;

    impl IncludeFileHandler for Handler {
        fn resolve_target(&self, _context: &IncludeContext<'_>) -> IncludeResolution {
            IncludeResolution::Found(IncludeContent::new("handler text"))
        }
    }

    for (mode, used) in [(SafeMode::Server, true), (SafeMode::Secure, false)] {
        let options = options(mode).include_file_handler(Handler);
        let html = convert_with("include::../outside.adoc[]", &options);
        assert_eq!(html.contains("handler text"), used);
    }

    // The copy of the stylesheet, which replaces a file in the output
    // directory.
    let out = dir.join("out");
    let source = "= Doc\n:linkcss:\n:stylesheet: own.css\n\nBody.";
    let copied = |options: &Options| {
        fs::write(out.join("own.css"), "original").unwrap();
        crate::convert_with_writer(source, options, &mut DirAssetWriter::new(&out)).unwrap();
        fs::read_to_string(out.join("own.css"))
            .unwrap()
            .contains("own-css")
    };
    let standalone = |mode| options(mode).standalone(true);
    assert!(copied(&standalone(SafeMode::Safe)));
    assert!(!copied(&standalone(SafeMode::Server)));
    assert!(copied(
        &standalone(SafeMode::Server).set_attribute("copycss")
    ));
    assert!(!copied(
        &standalone(SafeMode::Secure).set_attribute("copycss")
    ));

    let source = "= Doc\n:linkcss:\n:stylesheet: own.css\n:stylesdir: ../elsewhere\n\nBody.";
    for (mode, written) in [(SafeMode::Safe, false), (SafeMode::Unsafe, true)] {
        let mut writer = DirAssetWriter::unconfined(&out);
        crate::convert_with_writer(source, &standalone(mode), &mut writer).unwrap();
        assert_eq!(dir.join("elsewhere/own.css").exists(), written);
    }

    let _ = fs::remove_dir_all(dir);
}

// Every kind of file that a conversion reads, given by an address of a server
// that notices if anything connects.
#[test]
fn no_mode_reads_over_the_network() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let source = format!(
        "= Doc\n:stylesheet: {url}/a.css\n:docinfo: shared\n:docinfodir: {url}\n:icons:\n\
         :iconsdir: {url}\n\n\
         include::{url}/a.adoc[]\n\n\
         image::{url}/a.png[]\n\n\
         image::{url}/a.svg[opts=inline]\n\n\
         An image:{url}/b.png[] and image:{url}/b.svg[opts=inline] and icon:heart[].\n\n\
         NOTE: a note\n"
    );

    let dir = scratch("network");
    for mode in [
        SafeMode::Unsafe,
        SafeMode::Safe,
        SafeMode::Server,
        SafeMode::Secure,
    ] {
        for linkcss in [true, false] {
            let options = Options::new()
                .safe_mode(mode)
                .base_dir(&dir)
                .standalone(true)
                .set_attribute("data-uri")
                .set_attribute("copycss")
                .set_attribute("allow-uri-read");
            let options = if linkcss {
                options.set_attribute("linkcss")
            } else {
                options.unset_attribute("linkcss")
            };
            crate::convert_with_writer(&source, &options, &mut DirAssetWriter::new(&dir)).unwrap();
        }
    }

    let error = listener.accept().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn untrusted_input() {
    verifies!(
        r#"
[#untrusted-input]
== Untrusted input

*The output is not sanitized, whatever the safe mode.* A passthrough puts raw HTML
into the output. So does a reference to an attribute, if the caller set the attribute
to HTML or the document did so with a `pass:[]` macro. An inline SVG keeps its scripts.
This is how AsciiDoc works, and Asciidoctor does the same. Before you serve the HTML of a document that you do not trust, run it through an
HTML sanitizer, such as https://crates.io/crates/ammonia[`ammonia`].

In addition:

* Use `secure`. It is the default of the API, but the `adoc` command needs
`-S secure`.
* Do not use `unsafe`. It also removes the limit of 4096 bytes on the value of an
attribute, without which a short document can use up all memory.
* Limit the size of the input, and the time and memory that a conversion may take. A
short document can have a long output: each `toc::[]` macro repeats the whole table of
contents, for example.
* Lower the limits of the parser if you need to. They are attributes, such as
`max-attribute-value-size` and `max-attribute-expansion-size`, that only the caller
can set. There is no limit on the size of an image, stylesheet, SVG or docinfo file
that a conversion reads.
* Do not let anyone change the files in the base directory during a conversion. A file
that is replaced by a symbolic link at the right moment can still lead out of it.

To report a vulnerability, see the
https://github.com/asciidoc-rs/asciidoc-html5/blob/main/SECURITY.md[security policy].
"#
    );

    // Raw HTML in every mode.
    for mode in [
        SafeMode::Unsafe,
        SafeMode::Safe,
        SafeMode::Server,
        SafeMode::Secure,
    ] {
        let html = convert_with(
            ":x: pass:[<script>one()</script>]\n\n{x} {y} +++<script>two()</script>+++",
            &Options::new()
                .safe_mode(mode)
                .attribute("y", "<script>three()</script>"),
        );
        assert!(html.contains("<script>three()</script>"));
        assert!(html.contains("<script>one()</script>"));
        assert!(html.contains("<script>two()</script>"));
    }

    // The limit on the value of an attribute, which a document can't raise.
    let long = "a".repeat(10_000);
    let source = format!(
        ":max-attribute-value-size: 1000000\n:max-attribute-expansion-size: 1000000\n:x: {long}\n\n{{x}}"
    );
    let count = |options: &Options| {
        crate::convert_with(&source, options)
            .matches("aaaa")
            .count()
            * 4
    };
    for mode in [SafeMode::Safe, SafeMode::Server, SafeMode::Secure] {
        assert_eq!(count(&Options::new().safe_mode(mode)), 4096);
    }
    let options = Options::new().safe_mode(SafeMode::Unsafe);
    assert_eq!(count(&options), 10_000);
    assert_eq!(
        count(&options.clone().attribute("max-attribute-value-size", "100")),
        100
    );
    assert_eq!(
        count(&options.attribute("max-attribute-expansion-size", "100")),
        0
    );

    // Each `toc::[]` macro repeats the table of contents.
    let html = crate::convert("= Doc\n:toc: macro\n\ntoc::[]\n\ntoc::[]\n\n== Section");
    assert_eq!(html.matches(r##"<a href="#_section">"##).count(), 2);
}

/// Creates a directory with the files that the tests above refer to.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("safe-modes-page-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for sub in ["base", "out"] {
        fs::create_dir_all(dir.join(sub)).unwrap();
    }

    for (path, content) in [
        ("part.adoc", "included text"),
        ("pic.svg", "<svg></svg>"),
        ("docinfo.html", "<!-- docinfo-marker -->"),
        ("outside.adoc", "outside text"),
        ("outside.css", ".outside-css {}"),
        ("outside.svg", "<svg id=\"outside-svg\"></svg>"),
        ("outside.png", "outside-png"),
        ("base/part.adoc", "included text"),
        ("base/own.css", ".own-css {}"),
    ] {
        fs::write(dir.join(path), content).unwrap();
    }

    dir
}
