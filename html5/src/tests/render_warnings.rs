//! Tests for [`Options::render_warning_handler`]. The expected messages are
//! what Asciidoctor 2.0.26 logs, without the name of the document that some
//! start with.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use crate::{
    asciidoc_parser::parser::{CatalogResolver, HtmlInlineRenderer},
    asset_writer::RecordingAssetWriter,
    convert_document, convert_document_with, convert_with, convert_with_writer, load_deferred_with,
    load_with, Options, RenderFileKind, RenderWarning, SafeMode,
};

/// A directory that is removed when dropped, with a `base` directory in it.
struct Scratch(PathBuf);

impl Scratch {
    fn new(files: &[(&str, &[u8])]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "asciidoc-html5-render-warnings-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("base")).expect("create dir");
        for (name, content) in files {
            std::fs::write(root.join(name), content).expect("write file");
        }
        Self(root)
    }

    fn base(&self) -> PathBuf {
        self.0.join("base")
    }

    /// Options with this base directory that collect the warnings.
    fn options(&self, safe: SafeMode) -> (Options, Collected) {
        let (options, collected) = collecting();
        (options.safe_mode(safe).base_dir(self.base()), collected)
    }

    /// The message for `name` in the base directory.
    fn message(&self, text: &str, name: &str) -> String {
        format!("{text}: {}", self.base().join(name).display())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The warnings a handler has been given.
#[derive(Clone, Default)]
struct Collected(Arc<Mutex<Vec<RenderWarning>>>);

impl Collected {
    /// Removes and returns the warnings so far.
    fn take(&self) -> Vec<RenderWarning> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    fn messages(&self) -> Vec<String> {
        self.take().iter().map(ToString::to_string).collect()
    }
}

fn collecting() -> (Options, Collected) {
    let collected = Collected::default();
    let sink = collected.clone();
    let options = Options::new()
        .render_warning_handler(move |warning| sink.0.lock().unwrap().push(warning.clone()));
    (options, collected)
}

const NO_IMAGE: &str = "image to embed not found or not readable";
const NO_SVG: &str = "SVG does not exist or cannot be read";
const NO_STYLESHEET: &str = "stylesheet does not exist or cannot be read";

#[test]
fn each_unreadable_file_is_reported() {
    let scratch = Scratch::new(&[
        ("base/empty.svg", b"\n"),
        ("base/latin1.css", b"/* \xe9 */"),
    ]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let options = options.standalone(true).set_attribute("data-uri");
    let messages = |source: &str| {
        let _html = convert_with(source, &options);
        warnings.messages()
    };

    for (source, text, name) in [
        ("image::a.png[]", NO_IMAGE, "a.png"),
        ("image:a.png[]", NO_IMAGE, "a.png"),
        ("image::a.svg[opts=interactive]", NO_IMAGE, "a.svg"),
        ("image::a.svg[opts=inline]", NO_SVG, "a.svg"),
        ("image:a.svg[opts=inline]", NO_SVG, "a.svg"),
        (":imagesdir: img\n\nimage::a.png[]", NO_IMAGE, "img/a.png"),
        ("|===\na|image::a.png[]\n|===", NO_IMAGE, "a.png"),
        ("= D\n:stylesheet: a.css", NO_STYLESHEET, "a.css"),
        ("= D\n:stylesheet: latin1.css", NO_STYLESHEET, "latin1.css"),
        // The parser gives the path of an inline image with the space encoded.
        ("image:a b.png[]", NO_IMAGE, "a b.png"),
        ("image:a b.svg[opts=inline]", NO_SVG, "a b.svg"),
        (
            "image::empty.svg[opts=inline]",
            "contents of SVG is empty",
            "empty.svg",
        ),
        ("= D\n:icons:\n\nNOTE: x", NO_IMAGE, "images/icons/note.png"),
    ] {
        // Put the path together as the reader does, for its separators.
        let name: PathBuf = name.split('/').collect();
        let expected = scratch.message(text, name.to_str().unwrap());
        assert_eq!(messages(source), [expected], "{source}");
    }
}

#[test]
fn files_that_are_read_or_not_needed_are_not_reported() {
    let scratch = Scratch::new(&[
        ("base/a.png", b"GIF"),
        ("base/a b.svg", b"<svg>ok</svg>"),
        ("base/c%20d.png", b"GIF"),
        ("base/a.css", b"p {}"),
    ]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let page = options.clone().standalone(true).set_attribute("data-uri");

    let html = convert_with(
        "= D\n:stylesheet: a.css\n:docinfo: shared\n\n\
         image::a.png[]\n\nimage::a b.svg[opts=inline]\n\n\
         image:a.png[] image:a b.svg[opts=inline] image:c%20d.png[]",
        &page,
    );
    assert_eq!(html.matches("<svg>ok</svg>").count(), 2, "{html}");
    assert_eq!(html.matches("base64,R0lG\"").count(), 3, "{html}");

    // Embedded output has no stylesheet, and none is read if the caller gives
    // its contents. Images are linked without `data-uri`, or if they are
    // remote.
    let _ = convert_with("= D\n:stylesheet: no.css\n\nimage::no.png[]", &options);
    let _ = convert_with(
        "= D\n:stylesheet: no.css\n\nimage::https://example.org/a.png[]",
        &page.stylesheet_content("p {}"),
    );

    // Under `secure` everything is linked.
    let _ = convert_with(
        "= D\n:data-uri:\n:stylesheet: no.css\n\nimage::a.svg[opts=inline]",
        &options.standalone(true).safe_mode(SafeMode::Secure),
    );
    assert_eq!(warnings.messages(), [""; 0]);
}

// The path of an inline image has each space written `%20`, so a file whose
// name has one of the two can be taken for the other.
#[test]
fn a_file_name_with_a_space_comes_before_an_encoded_one() {
    let scratch = Scratch::new(&[
        ("base/a b.png", b"GIF"),
        ("base/a%20b.png", b"PNG"),
        ("base/a b.svg", b"<svg>space</svg>"),
        ("base/a%20b.svg", b"<svg>encoded</svg>"),
        ("base/c%20d.svg", b"<svg>only</svg>"),
    ]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let options = options.set_attribute("data-uri");

    let html = convert_with(
        "image:a b.png[] image:a b.svg[opts=inline] image:c%20d.svg[opts=inline]",
        &options,
    );
    assert!(html.contains("base64,R0lG\""), "{html}");
    assert!(html.contains("<svg>space</svg>"), "{html}");
    assert!(html.contains("<svg>only</svg>"), "{html}");
    assert_eq!(warnings.messages(), [""; 0]);
}

#[test]
fn a_refused_path_is_reported() {
    let scratch = Scratch::new(&[
        ("secret.png", b"x"),
        ("secret.svg", b"<svg/>"),
        ("secret.css", b"x"),
    ]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let options = options.standalone(true).set_attribute("data-uri");
    let messages = |source: &str, options: &Options| {
        let _html = convert_with(source, options);
        warnings.messages()
    };
    let climbs = |name: &str| {
        format!("{name} has illegal reference to ancestor of jail; recovering automatically")
    };
    let outside = |name: &str| format!("{name} is outside of jail; recovering automatically");

    for (source, refused, text, name) in [
        (
            "image::../secret.png[]",
            climbs("image"),
            NO_IMAGE,
            "secret.png",
        ),
        (
            "image:../secret.png[]",
            climbs("image"),
            NO_IMAGE,
            "secret.png",
        ),
        (
            "image::../secret.svg[opts=inline]",
            climbs("SVG"),
            NO_SVG,
            "secret.svg",
        ),
        (
            "image:../secret.svg[opts=inline]",
            climbs("SVG"),
            NO_SVG,
            "secret.svg",
        ),
        (
            "= D\n:stylesheet: ../secret.css",
            climbs("stylesheet"),
            NO_STYLESHEET,
            "secret.css",
        ),
        (
            "image::/no-dir.png[]",
            outside("image"),
            NO_IMAGE,
            "no-dir.png",
        ),
        (
            ":imagesdir: /no-dir\n\nimage::a.png[]",
            outside("image"),
            NO_IMAGE,
            "a.png",
        ),
    ] {
        assert_eq!(
            messages(source, &options),
            [refused, scratch.message(text, name)],
            "{source}"
        );
    }

    // Each docinfo file is looked for, but its absence is not a problem.
    let docinfo = "= D\n:docinfo: shared\n:docinfodir: ..";
    assert_eq!(
        messages(docinfo, &options),
        [climbs("path"), climbs("path"), climbs("path")]
    );
    assert_eq!(
        messages(docinfo, &options.clone().standalone(false)),
        [""; 0]
    );

    // A `..` that stays inside is fine, as is any path under `unsafe`.
    assert_eq!(
        messages("image::a/../b.png[]", &options),
        [scratch.message(NO_IMAGE, "b.png")]
    );
    let free = options.safe_mode(SafeMode::Unsafe);
    assert_eq!(messages("image::../secret.png[]", &free), [""; 0]);
}

#[test]
fn a_remote_file_is_reported() {
    let scratch = Scratch::new(&[]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let options = options.standalone(true);

    for (source, name) in [
        (
            "image::https://example.org/a[opts=inline,format=svg]",
            "SVG",
        ),
        ("image:https://example.org/a[opts=inline,format=svg]", "SVG"),
        ("= D\n:stylesheet: https://example.org/a", "stylesheet"),
        (
            "= D\n:stylesdir: https://example.org\n:stylesheet: a",
            "stylesheet",
        ),
    ] {
        let text = format!("cannot retrieve contents of {name} at URI: https://example.org/a");
        let _ = convert_with(source, &options);
        assert_eq!(
            warnings.messages(),
            [format!("{text} (allow-uri-read attribute not enabled)")]
        );

        let _ = convert_with(source, &options.clone().set_attribute("allow-uri-read"));
        assert_eq!(
            warnings.messages(),
            [format!("{text} (allow-uri-read attribute not supported)")]
        );
    }
}

// Without a base directory nothing can be read, and the path is as written.
#[test]
fn a_file_is_reported_without_a_base_directory() {
    let (options, warnings) = collecting();
    let options = options.safe_mode(SafeMode::Safe).standalone(true);
    for (source, path) in [
        ("image::../a.svg[opts=inline]", "../a.svg"),
        ("image:../a.svg[opts=inline]", "../a.svg"),
        ("= D\n:stylesdir: css\n:stylesheet: a.css", "css/a.css"),
        (
            "= D\n:data-uri:\n:imagesdir: img\n\nimage::a.png[]",
            "img/a.png",
        ),
    ] {
        let _ = convert_with(source, &options);
        let warnings = warnings.take();
        assert!(
            matches!(&warnings[..], [RenderWarning::NotReadable { path: p, .. }] if p == Path::new(path)),
            "{source}: {warnings:?}"
        );
    }
}

// The parser renders text with a cross-reference twice, and a title for the
// table of contents again.
#[test]
fn a_warning_is_given_once_per_conversion() {
    let scratch = Scratch::new(&[]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let options = options.set_attribute("data-uri");
    let source = "= D\n:toc:\n\n[#s]\n== T image:t.png[]\n\n\
                  <<s>> image:a.png[] image:a.png[]\n\nimage::a.png[]";
    let expected = ["t.png", "a.png"].map(|name| scratch.message(NO_IMAGE, name));

    let document = load_with(source, &options);
    assert_eq!(warnings.messages(), [""; 0]);
    for _ in 0..2 {
        let _html = convert_document(&document);
        assert_eq!(warnings.messages(), expected);
    }

    let mut document = load_deferred_with(source, &options);
    let catalog = document.catalog().clone();
    document.resolve_references(&CatalogResolver::new(&catalog), &HtmlInlineRenderer::new());
    let _html = convert_document(&document);
    assert_eq!(warnings.messages(), expected);
}

// The handler is a setting that concerns only rendering, so it may be given
// after the document is loaded.
#[test]
fn a_handler_can_be_given_when_rendering() {
    let scratch = Scratch::new(&[]);
    let (at_load, load_warnings) = scratch.options(SafeMode::Safe);
    let document = load_with("image:a.png[]", &at_load.set_attribute("data-uri"));

    let (at_render, render_warnings) = collecting();
    let _html = convert_document_with(&document, &at_render);
    assert_eq!(
        render_warnings.messages(),
        [scratch.message(NO_IMAGE, "a.png")]
    );
    assert_eq!(load_warnings.messages(), [""; 0]);

    let _html = convert_document_with(&document, &Options::new());
    assert_eq!(load_warnings.messages().len(), 1);
}

#[test]
fn a_stylesheet_that_cannot_be_copied_is_reported() {
    let scratch = Scratch::new(&[]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let options = options.standalone(true).set_attribute("linkcss");
    let mut writer = RecordingAssetWriter::default();

    let source = "= D\n:stylesdir: css\n:stylesheet: a.css";
    let _html = convert_with_writer(source, &options, &mut writer).expect("convert");
    let given = warnings.take();
    assert_eq!(given.len(), 1);
    assert_eq!(
        given[0].to_string(),
        scratch.message(NO_STYLESHEET, "a.css")
    );
    assert_eq!(given[0].file_kind(), RenderFileKind::StylesheetCopy);
    assert!(
        matches!(&given[0], RenderWarning::StylesheetNotCopied { dest, .. } if dest == Path::new("css/a.css")),
        "{given:?}"
    );

    let source = "= D\n:copycss: ../b.css\n:stylesheet: a.css";
    let _html = convert_with_writer(source, &options, &mut writer).expect("convert");
    assert_eq!(
        warnings.messages(),
        [
            "path has illegal reference to ancestor of jail; recovering automatically".to_string(),
            scratch.message(NO_STYLESHEET, "b.css"),
        ]
    );
    assert!(writer.written.is_empty());
}

#[test]
fn an_include_target_that_leaves_the_base_directory_is_reported() {
    let scratch = Scratch::new(&[
        ("inc.adoc", b"secret"),
        ("base/inc.adoc", b"in base"),
        ("base/nested.adoc", b"include::sub.adoc[]"),
        ("base/sub.adoc", b"in sub"),
        ("base/up.adoc", b"include::../inc.adoc[]"),
    ]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let climbs = "include file has illegal reference to ancestor of jail; recovering automatically";
    let outside = "include file is outside of jail; recovering automatically";

    for (source, expected, text) in [
        ("include::../inc.adoc[]", &[climbs][..], "in base"),
        ("include::/inc.adoc[]", &[outside], "in base"),
        ("include::up.adoc[]", &[climbs], "in base"),
        // The nested target is fine where the file was found.
        ("include::../nested.adoc[]", &[climbs], "in sub"),
        ("include::/nested.adoc[]", &[outside], "in sub"),
        // Asciidoctor gives this one twice.
        (
            "include::../inc.adoc[]\n\ninclude::../inc.adoc[]",
            &[climbs],
            "in base",
        ),
        ("include::../no.adoc[]", &[climbs], "Unresolved directive"),
        ("include::../no.adoc[opts=optional]", &[climbs], ""),
        ("include::x/../inc.adoc[]", &[], "in base"),
        (
            "include::https://example.org/../../../../a[]",
            &[],
            "example.org",
        ),
    ] {
        let html = convert_with(source, &options);
        assert!(html.contains(text), "{source}: {html}");
        assert_eq!(warnings.messages(), expected, "{source}");
    }

    // An absolute path inside the base directory is fine.
    let inside = format!("include::{}[]", scratch.base().join("inc.adoc").display());
    assert!(convert_with(&inside, &options).contains("in base"));
    assert_eq!(warnings.messages(), [""; 0]);

    let _html = convert_with("include::up.adoc[]\n\ninclude::../inc.adoc[]", &options);
    let given = warnings.take();
    assert_eq!(given.len(), 1);
    assert_eq!(given[0].file_kind(), RenderFileKind::Include);
    assert!(
        matches!(&given[0], RenderWarning::ClimbsOutOfBaseDir { target, .. } if target == "../inc.adoc"),
        "{given:?}"
    );

    // Any path is fine under `unsafe`, and `secure` includes nothing.
    for (safe, text) in [(SafeMode::Unsafe, "secret"), (SafeMode::Secure, "href")] {
        let html = convert_with("include::../inc.adoc[]", &options.clone().safe_mode(safe));
        assert!(html.contains(text), "{html}");
        assert_eq!(warnings.messages(), [""; 0]);
    }
}

#[test]
fn a_stylesheet_destination_outside_the_output_directory_is_reported() {
    let scratch = Scratch::new(&[("base/a.css", b"p {}")]);
    let (options, warnings) = scratch.options(SafeMode::Safe);
    let options = options
        .standalone(true)
        .set_attribute("linkcss")
        .attribute("copycss", "a.css");
    let messages = |source: &str, options: &Options| {
        let mut writer = RecordingAssetWriter::default();
        let _html = convert_with_writer(source, options, &mut writer).expect("convert");
        (warnings.messages(), writer.written.len())
    };
    let refused = |dest: &str| {
        format!(
            "stylesheet not copied to {dest}: the safe mode only allows a relative path within \
             the output directory"
        )
    };

    for (source, dest) in [
        ("= D\n:stylesdir: ../css", "../css/asciidoctor.css"),
        ("= D\n:stylesdir: /css", "/css/asciidoctor.css"),
        (
            "= D\n:stylesdir: ../css\n:stylesheet: a.css",
            "../css/a.css",
        ),
        ("= D\n:stylesdir: css\n:stylesheet: ../../a.css", "../a.css"),
        // The source does not matter if there is nowhere to copy it to.
        (
            "= D\n:stylesdir: ../css\n:stylesheet: no.css",
            "../css/no.css",
        ),
    ] {
        for safe in [SafeMode::Safe, SafeMode::Server] {
            assert_eq!(
                messages(source, &options.clone().safe_mode(safe)),
                (vec![refused(dest)], 0),
                "{source}"
            );
        }
    }

    // The path stays inside, or there is no copy to make.
    let source = "= D\n:stylesdir: css\n:stylesheet: ../a.css";
    assert_eq!(messages(source, &options), (vec![], 1));
    let source = "= D\n:stylesdir: ../css";
    for options in [
        options.clone().safe_mode(SafeMode::Secure),
        options.clone().unset_attribute("copycss"),
        options.clone().unset_attribute("linkcss"),
        options.clone().standalone(false),
    ] {
        assert_eq!(messages(source, &options), (vec![], 0));
    }
    let _html = convert_with(source, &options);
    assert_eq!(warnings.messages(), [""; 0]);
}
