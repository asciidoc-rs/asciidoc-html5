//! Unit coverage for `main.rs`'s output-name helpers: `output_suffix`, which
//! resolves the effective `outfilesuffix` from the `-a` specs and the document
//! header, and `derive_output_path`, which swaps an input's extension for that
//! suffix. The page-driven and `invoker_test.rb` suites exercise the common
//! cases through `run`; these cover the precedence and parsing edges they do
//! not. The expected values are what Asciidoctor 2.0.26 does.

use std::path::{Path, PathBuf};

use clap::Parser as _;

use crate::{build_options, derive_output_path, output_suffix, Cli};

/// The suffix `adoc` would derive the output name of `source` with for the
/// given `-a` specs.
fn suffix_of(source: &str, specs: &[&str]) -> String {
    let mut argv = vec!["adoc"];
    for spec in specs {
        argv.push("-a");
        argv.push(spec);
    }
    argv.push("doc.adoc");
    let cli = Cli::parse_from(argv);
    let options = build_options(false, &cli.attribute).expect("valid attributes");
    output_suffix(&cli, &asciidoc_html5::load_with(source, &options))
}

/// The suffix for the given `-a` specs and a document that sets nothing.
fn suffix_for(specs: &[&str]) -> String {
    suffix_of("", specs)
}

/// The derived output path, for a suffix that is expected to be usable.
fn derive(input: &str, dir: Option<&str>, suffix: &str) -> PathBuf {
    derive_output_path(Path::new(input), dir.map(Path::new), suffix).expect("a usable suffix")
}

// With no `outfilesuffix` assignment, the derived suffix defaults to `.html`.
#[test]
fn suffix_defaults_to_html_without_an_outfilesuffix() {
    assert_eq!(suffix_for(&[]), ".html");
    assert_eq!(suffix_for(&["linkcss"]), ".html");
    assert_eq!(suffix_for(&["docname=other"]), ".html");
}

// An `outfilesuffix=value` assignment sets the suffix, matched
// case-insensitively (the library lowercases attribute names), and the last
// assignment wins. Without a value, the suffix is empty.
#[test]
fn outfilesuffix_value_sets_the_suffix() {
    assert_eq!(suffix_for(&["outfilesuffix=.htm"]), ".htm");
    assert_eq!(suffix_for(&["OUTFILESUFFIX=.HTM"]), ".HTM");
    assert_eq!(suffix_for(&["outfilesuffix=.a", "outfilesuffix=.b"]), ".b");
    assert_eq!(suffix_for(&["outfilesuffix=.soft@"]), ".soft");
    assert_eq!(suffix_for(&["outfilesuffix"]), "");
    assert_eq!(suffix_for(&["outfilesuffix="]), "");
}

// Unsetting the attribute from the command line restores the default, for links
// as well as for the output name, and the `=value` is ignored.
#[test]
fn unsetting_outfilesuffix_restores_the_default() {
    for spec in [
        "outfilesuffix!",
        "!outfilesuffix",
        "outfilesuffix!@",
        "outfilesuffix!=.htm",
        "!outfilesuffix=.htm",
    ] {
        assert_eq!(suffix_for(&[spec]), ".html", "{spec}");

        let options = build_options(false, &[spec.to_string()]).expect("valid attribute");
        let html = asciidoc_html5::convert_with("xref:other.adoc[other]", &options);
        assert!(html.contains(r#"href="other.html""#), "{spec}: {html}");
    }
}

// The document header sets the suffix unless `-a` locks it; an entry in the
// body does not count.
#[test]
fn the_document_header_sets_the_suffix() {
    let doc = "= T\n:outfilesuffix: .htm\n\ntext\n\n:outfilesuffix: .body\n";
    assert_eq!(suffix_of(doc, &[]), ".htm");
    assert_eq!(suffix_of(doc, &["outfilesuffix=.soft@"]), ".htm");
    assert_eq!(suffix_of(doc, &["outfilesuffix!@"]), ".htm");
    assert_eq!(suffix_of(doc, &["outfilesuffix=.cli"]), ".cli");
    assert_eq!(suffix_of(doc, &["outfilesuffix!"]), ".html");

    assert_eq!(suffix_of("= T\n:outfilesuffix:\n", &[]), "");
    assert_eq!(suffix_of("= T\n:outfilesuffix!:\n", &[]), "");
    assert_eq!(suffix_of("text\n\n:outfilesuffix: .body\n", &[]), ".html");
}

// `derive_output_path` replaces the input's last extension with the suffix
// exactly as given, writing beside the input when no destination directory is
// given.
#[test]
fn derive_output_path_replaces_the_extension() {
    assert_eq!(
        derive("sub/doc.adoc", None, ".html"),
        PathBuf::from("sub/doc.html")
    );
    assert_eq!(
        derive("doc.tar.adoc", None, ".htm"),
        PathBuf::from("doc.tar.htm")
    );
    assert_eq!(derive("doc", None, ".html"), PathBuf::from("doc.html"));

    // The suffix is not given a dot it does not have.
    assert_eq!(derive("doc.adoc", None, "htm"), PathBuf::from("dochtm"));
    assert_eq!(derive("doc.adoc", None, ""), PathBuf::from("doc"));
}

// With a destination directory, the derived base name is placed inside it,
// dropping the input's own directory.
#[test]
fn derive_output_path_honors_the_destination_directory() {
    assert_eq!(
        derive("sub/doc.adoc", Some("build"), ".html"),
        PathBuf::from("build/doc.html")
    );
}

// A suffix that would lead to another directory is an error, not a panic.
#[test]
fn derive_output_path_rejects_a_path_separator() {
    for suffix in ["/x", ".a/b", "/../../x"] {
        let err = derive_output_path(Path::new("doc.adoc"), None, suffix)
            .expect_err("a path separator is rejected");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("doc.adoc"), "{err}");
    }
}

// An attribute spec with no name is rejected. `build_options` surfaces the
// `validate_name` error in process (the end-to-end path spawns the binary, so
// it otherwise leaves this branch unexercised in the library's own coverage).
#[test]
fn build_options_rejects_a_nameless_attribute() {
    let err = build_options(false, &["=value".to_string()])
        .expect_err("a nameless attribute is rejected");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert!(err.to_string().contains("attribute name"));

    // A bare `!` is likewise nameless once the unset marker is stripped.
    let err = build_options(false, &["!".to_string()]).expect_err("a bare bang is rejected");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

    // An empty spec is a nameless bare key (no value, no unset marker).
    let err = build_options(false, &[String::new()]).expect_err("an empty spec is rejected");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

// The document can refer to the output file, whatever decides its name. As in
// Asciidoctor, `-a` does not change these attributes.
#[test]
fn outfile_and_outdir_name_the_output() {
    let dir = std::env::temp_dir().join(format!("adoc-outfile-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let input = dir.join("doc.adoc");

    let convert = |header: &str, args: &[&str], output: &str| {
        let source = format!("= T\n{header}\n{{outfile}}\n\n{{outdir}}\n");
        std::fs::write(&input, source).expect("write scratch file");
        let argv = [&["adoc", "-e", "-a", "outfile=x"], args].concat();
        let mut argv: Vec<_> = argv.into_iter().map(std::ffi::OsString::from).collect();
        argv.push(input.clone().into());

        let mut stdout = Vec::new();
        crate::run(&Cli::parse_from(argv), &mut stdout).expect("the conversion succeeds");
        let html = std::fs::read_to_string(dir.join(output)).expect("an output file");
        let expected =
            [dir.join(output), dir.clone()].map(|path| format!("<p>{}</p>", path.display()));
        for line in expected {
            assert!(html.contains(&line), "no {line} in:\n{html}");
        }
    };

    convert("", &[], "doc.html");
    convert(":outfilesuffix: .htm\n", &[], "doc.htm");

    let sub = dir.join("sub").join("..").join("named.html");
    convert("", &["-o", sub.to_str().expect("UTF-8")], "named.html");

    let _ = std::fs::remove_dir_all(&dir);
}
