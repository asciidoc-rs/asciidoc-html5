//! Coverage for how `adoc` parses its options where it has to go beyond clap's
//! defaults to match Asciidoctor: repeated options, abbreviated ones, empty
//! directories, and the syntax of an `-a` spec. The expected values are what
//! Asciidoctor 2.0.26 does.

use std::{io, path::PathBuf};

use asciidoc_html5::SafeMode;
use clap::{CommandFactory as _, FromArgMatches as _, Parser as _};

use crate::{
    build_options, check_backend, check_doctype, has_explicit_docdir, resolve_safe_mode,
    run_with_streams, Assignment, AttributeSpec, Cli, Diagnostics,
};

/// Converts `source` with the given `-a` specs.
fn convert(source: &str, specs: &[&str]) -> String {
    let specs: Vec<String> = specs.iter().map(|spec| spec.to_string()).collect();
    asciidoc_html5::convert_with(source, &build_options(&specs))
}

// clap's own consistency checks pass.
#[test]
fn the_command_is_well_formed() {
    Cli::command().debug_assert();
}

// Any option can be repeated, and the last one wins.
#[test]
fn a_repeated_option_overrides_itself() {
    let cli = Cli::parse_from([
        "adoc",
        "-e",
        "-s",
        "-n",
        "-n",
        "-t",
        "-t",
        "-w",
        "-w",
        "-q",
        "-q",
        "-o",
        "x",
        "--output",
        "y",
        "--out-file",
        "z",
        "-D",
        "d1",
        "-D",
        "d2",
        "-R",
        "r1",
        "-R",
        "r2",
        "-B",
        "b1",
        "-B",
        "b2",
        "-b",
        "docbook5",
        "-b",
        "html5",
        "-d",
        "book",
        "-d",
        "article",
        "--failure-level",
        "WARN",
        "--failure-level",
        "INFO",
        "-a",
        "one",
        "-a",
        "two",
    ]);
    assert!(cli.embedded && cli.section_numbers && cli.timings && cli.quiet);
    assert_eq!(cli.output, Some(PathBuf::from("z")));
    assert_eq!(cli.destination_dir, Some(PathBuf::from("d2")));
    assert_eq!(cli.source_dir, Some(PathBuf::from("r2")));
    assert_eq!(cli.base_dir, Some(PathBuf::from("b2")));
    assert_eq!(cli.failure_level, "INFO");
    assert_eq!(cli.attribute, ["one", "two"]);
    check_backend(&cli).expect("the last backend is supported");
    check_doctype(&cli).expect("the last doctype is supported");
}

// `--safe` and `-S` set the same thing, so the last one wins.
#[test]
fn safe_and_safe_mode_override_each_other() {
    let mode = |args: &[&str]| {
        let cli = Cli::parse_from([&["adoc"], args].concat());
        resolve_safe_mode(&cli).expect("a valid mode")
    };
    assert_eq!(mode(&["--safe", "-S", "unsafe"]), SafeMode::Unsafe);
    assert_eq!(mode(&["-S", "unsafe", "--safe"]), SafeMode::Safe);
    assert_eq!(mode(&["-S", "safe", "-S", "server"]), SafeMode::Server);
}

// A long option can be abbreviated as long as it is unambiguous.
#[test]
fn long_options_can_be_abbreviated() {
    let cli = Cli::parse_from(["adoc", "--emb", "--dest", "build", "--out", "x"]);
    assert!(cli.embedded);
    assert_eq!(cli.destination_dir, Some(PathBuf::from("build")));
    assert_eq!(cli.output, Some(PathBuf::from("x")));

    // `--safe` is an option of its own, not an abbreviation of `--safe-mode`.
    assert!(Cli::parse_from(["adoc", "--safe"]).safe);

    // `--source-dir` and `--section-numbers`, among others.
    Cli::try_parse_from(["adoc", "--s", "x"]).expect_err("an ambiguous option is rejected");
}

// An empty directory is the current one.
#[test]
fn an_empty_directory_is_the_current_directory() {
    let cli = Cli::parse_from(["adoc", "-D", "", "-R", "", "-B", ""]);
    for dir in [cli.destination_dir, cli.source_dir, cli.base_dir] {
        assert_eq!(dir, Some(PathBuf::from(".")));
    }
}

// `-b` and `-d` are shorthand for attributes, so the last of either spelling
// decides whether the selection is supported.
#[test]
fn backend_and_doctype_attributes_are_checked() {
    let ok = |args: &[&str]| {
        let cli = Cli::parse_from([&["adoc"], args].concat());
        check_backend(&cli)
            .and_then(|()| check_doctype(&cli))
            .is_ok()
    };

    for args in [
        &["-a", "backend=html5"][..],
        &["-b", "html"],
        &["-a", "backend!"],
        &["-a", "doctype=article@"],
        &["-d", "a"],
        &["-a", "doctype=book", "-d", "article"],
        &["-a", "doctype=book", "-a", "doctype!"],
        &["-d", "book", "-a", "x", "-a", "doctype=article"],
    ] {
        assert!(ok(args), "{args:?}");
    }

    for args in [
        &["-a", "backend=docbook5"][..],
        &["-a", "doctype=book"],
        &["-a", "DOCTYPE@=book"],
        &["-a", "doctype"],
        &["-d", "b"],
        &["-d", ""],
        &["-d", "article", "-a", "doctype=book"],
    ] {
        assert!(!ok(args), "{args:?}");
    }
}

// Every form of an `-a` spec.
#[test]
fn attribute_specs_are_parsed_like_asciidoctor() {
    use Assignment::{Set, Unset, Value};

    for (spec, name, assignment, soft) in [
        ("x", "x", Set, false),
        ("x  ", "x", Set, false),
        ("x@", "x", Set, true),
        ("x=", "x", Value(""), false),
        ("x=a", "x", Value("a"), false),
        ("x=a  ", "x", Value("a"), false),
        ("x=  a", "x", Value("  a"), false),
        ("x=a=b", "x", Value("a=b"), false),
        ("x=a@", "x", Value("a"), true),
        ("x=a@@", "x", Value("a@"), true),
        ("x=@", "x", Value(""), true),
        ("x@=a", "x", Value("a"), true),
        ("x@=a@", "x", Value("a@"), true),
        ("x@=", "x", Value(""), true),
        ("x!", "x", Unset, false),
        ("!x", "x", Unset, false),
        ("x!@", "x", Unset, true),
        ("!x@", "x", Unset, true),
        ("x!=@", "x", Unset, true),
        ("x!=a", "x", Unset, false),
        ("!x=a@", "x", Unset, false),
        ("x!@=a", "x", Unset, true),
    ] {
        let expected = AttributeSpec {
            name,
            assignment,
            soft,
        };
        assert_eq!(AttributeSpec::parse(spec), Some(expected), "{spec:?}");
    }

    for spec in ["", "  ", "=", "=a", "!", "@", "!@", "!=a"] {
        assert_eq!(AttributeSpec::parse(spec), None, "{spec:?}");
    }
}

// The value reaches the document intact, and only a soft one can be overridden.
#[test]
fn attribute_specs_take_effect() {
    for (spec, value) in [
        ("x@=a", "a"),
        ("x=a@", "a"),
        ("x=a@@", "a@"),
        ("x@=a@", "a@"),
        ("x@=a@@", "a@@"),
    ] {
        assert!(
            convert("is [{x}]", &[spec]).contains(&format!("[{value}]")),
            "{spec}"
        );
        assert!(
            convert(":x: doc\n\nis [{x}]", &[spec]).contains("[doc]"),
            "{spec}"
        );
    }
    assert!(convert(":x: doc\n\nis [{x}]", &["x=a"]).contains("[a]"));
}

// Only a `docdir` that ends up with a value counts as explicit.
#[test]
fn explicit_docdir_follows_the_last_spec() {
    let explicit = |specs: &[&str]| {
        let args = specs.iter().flat_map(|spec| ["-a", *spec]);
        has_explicit_docdir(&Cli::parse_from(std::iter::once("adoc").chain(args)))
    };
    assert!(explicit(&["docdir=x"]));
    assert!(explicit(&["docdir@=x"]));
    assert!(!explicit(&["docdir"]));
    assert!(!explicit(&["docdir=x", "docdir!"]));
    assert!(!explicit(&[]));
}

// The order of the options is also tracked when a `Cli` is updated in place.
#[test]
fn updating_a_cli_updates_the_option_order() {
    let mut cli = Cli::parse_from(["adoc", "-n", "-a", "sectnums!"]);
    assert_eq!(cli.attribute_specs(), ["sectnums", "sectnums!"]);
    cli.update_from(["adoc", "-a", "sectnums!", "-n"]);
    assert_eq!(cli.attribute_specs(), ["sectnums!", "sectnums"]);

    let matches = Cli::command().get_matches_from(["adoc", "-n"]);
    let cli = Cli::from_arg_matches(&matches).expect("valid matches");
    assert_eq!(cli.attribute_specs(), ["sectnums"]);
}

// `-v` with nothing to convert prints the version, unless input is piped in.
#[test]
fn verbose_alone_prints_the_version() {
    let run = |stdin_is_terminal| {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let failed = run_with_streams(
            &Cli::parse_from(["adoc", "-v"]),
            stdin_is_terminal,
            &mut &b"text"[..],
            &mut stdout,
            &mut stderr,
        )
        .expect("the run succeeds");
        assert!(!failed);
        assert!(stderr.is_empty());
        String::from_utf8(stdout).expect("stdout is UTF-8")
    };
    assert_eq!(run(true), format!("adoc {}\n", env!("CARGO_PKG_VERSION")));
    assert!(run(false).starts_with("<!DOCTYPE html>"));
}

// The diagnostics stream hides the errors of the stream that it wraps.
#[test]
fn diagnostics_are_best_effort() {
    struct Failing;

    impl io::Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::StorageFull.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::StorageFull.into())
        }
    }

    let mut stream = Diagnostics(Failing);
    io::Write::write_all(&mut stream, b"text").expect("the write error is hidden");
    io::Write::flush(&mut stream).expect("the flush error is hidden");
}
