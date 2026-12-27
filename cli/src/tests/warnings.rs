//! Coverage for the warning-reporting internals of `main.rs`: the severity
//! labels, the `--failure-level` parser's error path, the `writeln!` error edge
//! when the warning stream fails (and the matching edge when the
//! bare-invocation usage summary cannot be written), and the include-origin
//! branch that attributes a warning to the file a nested directive actually
//! lives in. The happy paths are exercised by the `invoker_test.rb` and docs
//! "Control Warnings" suites; these drive the edges those never reach.

use std::io::{self, Read, Write};

use clap::Parser as _;

use crate::{parse_failure_level, run_with_streams, Cli, LogLevel, TEST_STDIN_NOT_A_TERMINAL};

// Each severity renders the label Asciidoctor's basic formatter prints for it —
// `WARN` as `WARNING` and `FATAL` as `FAILED`. No parser diagnostic reaches the
// `Fatal` level, so its label is covered only here.
#[test]
fn each_severity_has_its_asciidoctor_label() {
    assert_eq!(LogLevel::Debug.label(), "DEBUG");
    assert_eq!(LogLevel::Info.label(), "INFO");
    assert_eq!(LogLevel::Warn.label(), "WARNING");
    assert_eq!(LogLevel::Error.label(), "ERROR");
    assert_eq!(LogLevel::Fatal.label(), "FAILED");
}

// A `--failure-level` value that names no known level is rejected, so the flag
// surfaces a clear error rather than silently defaulting.
#[test]
fn an_unknown_failure_level_is_rejected() {
    let err = parse_failure_level("bogus").expect_err("an unknown level is rejected");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(err.to_string().contains("invalid failure level 'bogus'"));

    // Every documented level parses, in either the `warn`/`warning` spelling
    // and regardless of case.
    for level in ["info", "WARN", "Warning", "error", "FATAL"] {
        assert!(parse_failure_level(level).is_ok(), "{level} should parse");
    }
}

/// A [`Write`] that fails every write, used to drive the error edge where
/// emitting a warning to the standard-error stream fails.
struct FailingWriter;

impl Write for FailingWriter {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "stderr is closed",
        ))
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "stderr is closed",
        ))
    }
}

// When a warning must be printed but the warning stream fails, the write error
// propagates out of the run rather than being swallowed.
#[test]
fn a_failing_warning_stream_propagates_the_error() {
    // A piped document with an out-of-sequence list item raises a warning that
    // the default (non-quiet) reporter tries to print.
    let cli = Cli::parse_from(["adoc", "-o", "-", "-"]);
    let mut stdin: &[u8] = b"1. first\n3. third\n";
    let mut stdout = Vec::new();
    let mut stderr = FailingWriter;

    let err = run_with_streams(
        &cli,
        TEST_STDIN_NOT_A_TERMINAL,
        &mut stdin,
        &mut stdout,
        &mut stderr,
    )
    .expect_err("a failing warning stream fails the run");
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
}

// The usage summary printed for a bare invocation at a terminal goes to the
// same stream; when that write fails, the error propagates rather than being
// dropped.
#[test]
fn a_failing_usage_stream_propagates_the_error() {
    // No input argument with `stdin_is_terminal` set diverts to printing usage
    // on stderr, which here refuses every write.
    let cli = Cli::parse_from(["adoc"]);
    let mut stdin = io::empty();
    let mut stdout = Vec::new();
    let mut stderr = FailingWriter;

    let err = run_with_streams(&cli, true, &mut stdin, &mut stdout, &mut stderr)
        .expect_err("a failing usage stream fails the run");
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
}

/// Captures a run's `(stdout, stderr)` from a file input, reading no standard
/// input (the file-based invocations here never touch it).
fn run_file(args: &[&str]) -> (bool, String) {
    let cli = Cli::parse_from(std::iter::once("adoc").chain(args.iter().copied()));
    let mut stdin = io::empty();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let failed = run_with_streams(
        &cli,
        TEST_STDIN_NOT_A_TERMINAL,
        &mut stdin as &mut dyn Read,
        &mut stdout,
        &mut stderr,
    )
    .expect("adoc converts");
    (failed, String::from_utf8(stderr).expect("stderr is UTF-8"))
}

// Both the diagnostic and the text that replaces an unresolved include name the
// input by its base name, or `<stdin>`, whatever directory it is in (#402).
#[test]
fn an_unresolved_include_names_the_input_by_its_base_name() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-unresolved-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("inc.adoc");
    let source = "include::nope.adoc[]\n";
    std::fs::write(&path, source).expect("write source");

    let run = |input: &str| {
        let cli = Cli::parse_from(["adoc", "-e", "-o", "-", input]);
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        run_with_streams(
            &cli,
            TEST_STDIN_NOT_A_TERMINAL,
            &mut source.as_bytes(),
            &mut stdout,
            &mut stderr,
        )
        .expect("adoc converts");
        (
            String::from_utf8(stdout).expect("stdout is UTF-8"),
            String::from_utf8(stderr).expect("stderr is UTF-8"),
        )
    };
    let from_file = run(path.to_str().expect("UTF-8 path"));
    let from_stdin = run("-");
    let _ = std::fs::remove_dir_all(&dir);

    for ((html, stderr), name, escaped) in [
        (from_file, "inc.adoc", "inc.adoc"),
        (from_stdin, "<stdin>", "&lt;stdin&gt;"),
    ] {
        assert!(
            html.contains(&format!(
                "<p>Unresolved directive in {escaped} - include::nope.adoc[]</p>"
            )),
            "{html}"
        );
        assert_eq!(
            stderr,
            format!("adoc: ERROR: {name}: line 1: include file not found: nope.adoc\n")
        );
    }
}

// A directive buried in an include-expanded AsciiDoc table cell carries its own
// pre-resolved origin, so its warning is attributed to the file and line the
// directive actually lives in — not the cell's line in the primary document.
// Here an owned cell (its first line an `include::`) pulls in a file whose
// unterminated conditional raises the warning, which is reported against that
// included file.
#[test]
fn a_warning_from_an_included_directive_names_its_origin_file() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-warn-origin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    std::fs::write(
        dir.join("main.adoc"),
        "|===\na|include::cond.adoc[]\n|===\n",
    )
    .expect("write main");
    std::fs::write(dir.join("cond.adoc"), "ifdef::never[]\nbody\n").expect("write include");
    let main = dir.join("main.adoc");

    let (_failed, stderr) = run_file(&[main.to_str().unwrap(), "-o", "-"]);
    let _ = std::fs::remove_dir_all(&dir);

    // The warning names `cond.adoc` (the included file), line 1 — the origin
    // the parser pre-resolved for the buried directive — rather than the
    // cell's line in `main.adoc`.
    assert!(
        stderr.contains("cond.adoc: line 1:"),
        "expected the warning to name the included file's origin, got: {stderr}"
    );
    assert!(stderr.contains("unterminated preprocessor conditional directive"));
}

// An include that can't be found, in a file that a table cell includes, is
// reported at the directive in that file, not at the cell.
#[test]
fn a_missing_include_below_a_table_cell_names_its_own_file() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-warn-nested-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let main = dir.join("main.adoc");
    std::fs::write(&main, "|===\na|include::cell.adoc[]\n|===\n").expect("write main");
    std::fs::write(
        dir.join("cell.adoc"),
        "one\n\ntwo\n\ninclude::missing.adoc[]\n",
    )
    .expect("write include");

    let (_failed, stderr) = run_file(&[main.to_str().unwrap(), "-o", "-"]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        stderr,
        "adoc: ERROR: cell.adoc: line 5: include file not found: missing.adoc\n"
    );
}

// With `-B`, an included file can have the same name as the input. The line of
// a warning in it is still a line of the included file, not an offset from the
// table cell that includes it.
#[test]
fn a_warning_from_an_include_named_like_the_input_has_its_own_line() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-warn-same-name-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (input_dir, base_dir) = (dir.join("input"), dir.join("base"));
    std::fs::create_dir_all(&input_dir).expect("create input dir");
    std::fs::create_dir_all(&base_dir).expect("create base dir");
    let input = input_dir.join("doc.adoc");
    std::fs::write(
        &input,
        "= Title\n\ntext\n\n|===\na|include::doc.adoc[]\n|===\n",
    )
    .expect("write input");
    std::fs::write(
        base_dir.join("doc.adoc"),
        "one\n\ntwo\n\nifdef::never[]\nbody\n",
    )
    .expect("write include");

    let (_failed, stderr) = run_file(&[
        input.to_str().unwrap(),
        "-B",
        base_dir.to_str().unwrap(),
        "-o",
        "-",
    ]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        stderr,
        "adoc: ERROR: doc.adoc: line 5: detected unterminated preprocessor conditional \
         directive: ifdef::never[]\n"
    );
}

/// Pipes `source` through `adoc` with `args`, returning whether the run reached
/// its failure level and what it wrote to standard error.
fn run_piped(args: &[&str], source: &str) -> (bool, String) {
    let cli = Cli::parse_from(["adoc", "-o", "-"].iter().chain(args).copied());
    let mut stdin = source.as_bytes();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let failed = run_with_streams(
        &cli,
        TEST_STDIN_NOT_A_TERMINAL,
        &mut stdin,
        &mut stdout,
        &mut stderr,
    )
    .expect("adoc converts");
    (failed, String::from_utf8(stderr).expect("stderr is UTF-8"))
}

/// Asserts that every diagnostic `source` raises is reported with `label`, and
/// that the run fails at exactly the `--failure-level` values up to that level.
fn assert_level(source: &str, label: &str) {
    let (_failed, stderr) = run_piped(&["-v"], source);
    assert!(!stderr.is_empty(), "no diagnostic for {source:?}");
    for line in stderr.lines() {
        assert!(
            line.starts_with(&format!("adoc: {label}: ")),
            "expected {label} for {source:?}, got: {line}"
        );
    }

    let reached = ["INFO", "WARNING", "ERROR"]
        .iter()
        .position(|level| *level == label)
        .map_or(0, |index| index + 1);
    for (index, level) in ["INFO", "WARN", "ERROR"].iter().enumerate() {
        let (failed, _stderr) = run_piped(&["--failure-level", level], source);
        assert_eq!(failed, index < reached, "{level} for {source:?}");
    }
}

// Conditions Asciidoctor 2.0.26 logs with `logger.error` are errors here too,
// so `--failure-level ERROR` can fail a run (#399).
#[test]
fn asciidoctor_errors_are_reported_as_errors() {
    for source in [
        // Includes.
        "include::no-such-file.adoc[]\n",
        // Conditional directives: mismatched, unmatched, unterminated,
        // malformed.
        "ifndef::foo[]\nx\nendif::bar[]\nendif::foo[]\n",
        "x\n\nendif::bar[]\n",
        "ifdef::foo[]\nx\n",
        "ifdef::[]\nx\n",
        // Sections: level 0 in an article (authored, or through
        // `leveloffset`), and nesting where it is not allowed.
        "= T\n\n== A\n\nx\n\n= B\n\ny\n",
        "= T\n\n:leveloffset: -1\n\n== A\n\nx\n",
        "[glossary]\n== G\n\n=== Sub\n\nx\n",
        // Tables: incomplete last row, surplus cell, missing leading separator,
        // unclosed CSV quote, unknown format.
        "|===\n|a |b\n\n|c\n|===\n",
        "[cols=1]\n|===\n|a\n2+|b\n|===\n",
        "|===\nA | here| a\n|===\n",
        ",===\na,b\nc,\"\n,===\n",
        "[format=xyz]\n|===\n|a |b\n|===\n",
    ] {
        assert_level(source, "ERROR");
    }
}

// The include errors that need files on disk: exceeding the maximum depth, a
// file that includes itself, and one that cannot be decoded.
#[test]
fn nested_and_undecodable_includes_are_errors() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-include-errors-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    for (name, content) in [
        ("depth.adoc", b"include::one.adoc[]\n".as_slice()),
        ("one.adoc", b"include::two.adoc[]\n"),
        ("two.adoc", b"x\n"),
        ("recursive.adoc", b"a\n\ninclude::recursive.adoc[]\n"),
        ("undecodable.adoc", b"include::latin1.adoc[]\n"),
        ("latin1.adoc", b"caf\xe9\n"),
    ] {
        std::fs::write(dir.join(name), content).expect("write source");
    }

    let outcomes = ["depth.adoc", "recursive.adoc", "undecodable.adoc"].map(|name| {
        let path = dir.join(name);
        run_file(&[
            "-a",
            "max-include-depth=1",
            "--failure-level=ERROR",
            path.to_str().unwrap(),
            "-o",
            "-",
        ])
    });
    let _ = std::fs::remove_dir_all(&dir);

    for (failed, stderr) in outcomes {
        assert!(failed, "{stderr}");
        assert!(stderr.starts_with("adoc: ERROR: "), "{stderr}");
    }
}

// A condition Asciidoctor logs with `logger.warn` stays a warning.
#[test]
fn asciidoctor_warnings_are_reported_as_warnings() {
    for source in [
        "----\nabc\n",
        "1. first\n3. third\n",
        "[#a]\nOne.\n\n[#a]\nTwo.\n",
    ] {
        assert_level(source, "WARNING");
    }
}

// An unknown block style is a debug-level message: shown only under `-v`, and
// below every `--failure-level` (#400).
#[test]
fn an_unknown_block_style_is_a_debug_message() {
    let source = "[plantuml]\n----\na -> b\n----\n\n[foo]\npara\n";
    assert_level(source, "DEBUG");

    let (_failed, stderr) = run_piped(&[], source);
    assert!(stderr.is_empty(), "{stderr}");
}

// `attribute-missing` decides both the level and the wording of the message for
// a missing attribute: a warning under `warn`, an info message under
// `drop-line` (#401).
#[test]
fn attribute_missing_mode_sets_the_level() {
    let warn = ":attribute-missing: warn\n\nValue: {nope}.\n";
    assert_level(warn, "WARNING");
    let (_failed, stderr) = run_piped(&[], warn);
    assert_eq!(
        stderr,
        "adoc: WARNING: <stdin>: line 3: skipping reference to missing attribute: nope\n"
    );

    let drop_line = ":attribute-missing: drop-line\n\nkeep\nValue: {nope}.\n";
    assert_level(drop_line, "INFO");
    let (_failed, stderr) = run_piped(&["-v"], drop_line);
    assert!(
        stderr.contains("dropping line containing reference to missing attribute: nope"),
        "{stderr}"
    );

    // An include whose target names a missing attribute follows the same mode.
    assert_level(
        ":attribute-missing: warn\n\ninclude::{nope}.adoc[]\n",
        "WARNING",
    );
    assert_level(
        ":attribute-missing: drop-line\n\ninclude::{nope}.adoc[]\n",
        "INFO",
    );
}

// A document's assignment to an attribute it cannot change is dropped without a
// message, whatever locked it: the command line, the safe mode, or the
// attribute's position in the body (#398).
#[test]
fn assigning_a_locked_attribute_is_silent() {
    for (args, source) in [
        (
            ["-a", "toc=right", "-n"].as_slice(),
            "= Guide\n:toc: left\n:sectnums:\n\n== One\n\ntext\n",
        ),
        (
            &["-a", "sectnums!"],
            "= Guide\n:sectnums:\n\n== One\n\ntext\n",
        ),
        (
            &["-S", "secure"],
            "= T\n:linkcss:\n:max-include-depth: 3\n:allow-uri-read:\n:safe-mode-unsafe:\n\nx\n",
        ),
        (
            &[],
            "= T\n\npara\n\n:toc: left\n:toc-title: Contents\n:stylesdir: css\n",
        ),
    ] {
        let args = [&["-v", "--failure-level=INFO"], args].concat();
        let (failed, stderr) = run_piped(&args, source);
        assert!(stderr.is_empty(), "{stderr}");
        assert!(!failed);
    }
}

// Files that rendering can't read are reported as Asciidoctor does, by the path
// of the document for a stylesheet but always by `<stdin>` for an SVG, and
// count towards `--failure-level` (#389).
#[test]
fn unreadable_files_are_warnings() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-unreadable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("doc.adoc");
    std::fs::write(
        &path,
        "= Doc\n:data-uri:\n:stylesheet: no.css\n\n\
         image::no.png[]\n\nimage::no.svg[opts=inline]\n",
    )
    .expect("write source");

    // Loading the document again for its `outfilesuffix` repeats nothing.
    let suffixed = dir.join("suffixed.adoc");
    std::fs::write(
        &suffixed,
        "= Doc\n:data-uri:\n:outfilesuffix: .htm\n\nimage:no.png[]\n",
    )
    .expect("write source");

    let input = path.to_str().unwrap();
    let (failed, stderr) = run_file(&["--failure-level=WARN", input]);
    let (tolerated, _) = run_file(&["--failure-level=ERROR", input]);
    let (quiet_failed, quiet) = run_file(&["-q", "--failure-level=WARN", input, "-o", "-"]);
    let (_, server) = run_file(&["-S", "server", input]);
    let (_, reloaded) = run_file(&[suffixed.to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&dir);

    let file = |name: &str| dir.join(name).display().to_string();
    let expected = |docfile: &str| {
        format!(
            "adoc: WARNING: {docfile}: stylesheet does not exist or cannot be read: {}\n\
             adoc: WARNING: image to embed not found or not readable: {}\n\
             adoc: WARNING: <stdin>: SVG does not exist or cannot be read: {}\n",
            file("no.css"),
            file("no.png"),
            file("no.svg"),
        )
    };
    assert_eq!(stderr, expected(&file("doc.adoc")));
    assert_eq!(server, expected("doc.adoc"));
    assert!(failed && !tolerated);
    assert!(quiet_failed && quiet.is_empty(), "{quiet}");
    assert_eq!(
        reloaded,
        format!(
            "adoc: WARNING: image to embed not found or not readable: {}\n",
            file("no.png")
        )
    );
}

// A linked stylesheet that can't be read is reported only if it is not already
// where the page looks for it, and only for a page written to a file.
#[test]
fn a_missing_stylesheet_to_copy_is_a_warning() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-copycss-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("css")).expect("create temp dir");
    std::fs::write(dir.join("css/there.css"), "p {}").expect("write stylesheet");
    let path = dir.join("doc.adoc");
    std::fs::write(&path, "= Doc\n").expect("write source");
    let input = path.to_str().unwrap();

    let run = |args: &[&str]| run_file(&[&["-a", "linkcss", input], args].concat());
    let missing = run(&["-a", "stylesheet=no.css", "-a", "stylesdir=css"]);
    let to_stdout = run(&["-a", "stylesheet=no.css", "-a", "stylesdir=css", "-o", "-"]);
    let in_place = run(&["-a", "stylesheet=there.css", "-a", "stylesdir=css"]);
    let same_path = run(&["-a", "stylesheet=no.css"]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        missing.1,
        format!(
            "adoc: WARNING: {input}: stylesheet does not exist or cannot be read: {}\n",
            dir.join("no.css").display()
        )
    );
    for (_, stderr) in [to_stdout, in_place, same_path] {
        assert_eq!(stderr, "");
    }
}

// A page may link to a stylesheet outside its directory, but `safe` does not
// copy it there. As in Asciidoctor, an existing file at an absolute path makes
// the copy unnecessary only if it is in the output directory.
#[test]
fn a_stylesheet_not_copied_outside_the_output_directory_is_a_warning() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-copycss-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("out/css")).expect("create temp dir");
    std::fs::write(dir.join("a.css"), "p {}").expect("write stylesheet");
    std::fs::write(dir.join("out/css/a.css"), "p {}").expect("write stylesheet");
    std::fs::write(dir.join("doc.adoc"), "= Doc\n").expect("write source");
    let input = dir.join("doc.adoc");
    let output = dir.join("out/doc.html");

    let run = |safe: &str, stylesdir: &str| {
        let stylesdir = format!("stylesdir={stylesdir}");
        run_file(&[
            "-S",
            safe,
            "-a",
            "linkcss",
            "-a",
            "stylesheet=a.css",
            "-a",
            &stylesdir,
            "-o",
            output.to_str().unwrap(),
            input.to_str().unwrap(),
        ])
    };
    let climbs = run("safe", "..");
    let elsewhere = run("safe", dir.to_str().unwrap());
    let in_place = run("safe", dir.join("out/css").to_str().unwrap());
    let free = run("unsafe", "../up");
    let copied = dir.join("up/a.css").is_file();
    let _ = std::fs::remove_dir_all(&dir);

    let refused = "the safe mode only allows a relative path within the output directory\n";
    assert_eq!(
        climbs.1,
        format!("adoc: WARNING: stylesheet not copied to ../a.css: {refused}")
    );
    assert!(elsewhere
        .1
        .starts_with("adoc: WARNING: stylesheet not copied to "));
    assert!(elsewhere.1.ends_with(refused));
    assert_eq!(in_place.1, "");
    assert_eq!(free.1, "");
    assert!(copied);
}
