//! End-to-end tests for the `adoc` binary.
//!
//! These drive the compiled command exactly as a user would: the simplest case
//! from the documentation's "Convert Your First File" steps (`adoc
//! document.adoc` writes the HTML5 to a file whose name is derived from the
//! input), the `-o`/`-o -` variants, reading from standard input, and the
//! failure path when the input cannot be read.

use std::{
    fs,
    io::Write as _,
    process::{Command, Stdio},
};

/// Runs the `adoc` binary on an AsciiDoc file and checks that a complete HTML5
/// document is written to a file whose name is derived from the input by
/// swapping its extension for `.html`, and that nothing is printed on success.
#[test]
fn converts_a_file_and_writes_html_to_derived_file() {
    let input = std::env::temp_dir().join(format!("adoc-cli-derive-{}.adoc", std::process::id()));
    let derived = input.with_extension("html");
    fs::write(&input, "= Hello\n\nWorld.").expect("write temp input");

    // The exact command shown in the "Convert Your First File" steps:
    // `adoc document.adoc`, with the output file name derived from the input.
    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .output()
        .expect("run the adoc binary");

    let html = fs::read_to_string(&derived).unwrap_or_default();
    let _ = fs::remove_file(&input);
    let _ = fs::remove_file(&derived);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );

    // On success adoc prints no messages, matching Asciidoctor.
    assert!(output.stdout.is_empty(), "adoc wrote to stdout on success");
    assert!(output.stderr.is_empty(), "adoc wrote to stderr on success");

    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<title>Hello</title>"));
    assert!(html.contains("<p>World.</p>"));
}

/// Runs `adoc <input> -o -` and checks the HTML5 is written to standard output.
#[test]
fn writes_html_to_stdout_with_dash() {
    let input = std::env::temp_dir().join(format!("adoc-cli-stdout-{}.adoc", std::process::id()));
    fs::write(&input, "= Hello\n\nWorld.").expect("write temp input");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("-o")
        .arg("-")
        .output()
        .expect("run the adoc binary");
    let _ = fs::remove_file(&input);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );

    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<title>Hello</title>"));
    assert!(html.contains("<p>World.</p>"));
}

/// Runs `adoc --help` and checks the enriched help lists the usage examples.
#[test]
fn help_shows_usage_examples() {
    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg("--help")
        .output()
        .expect("run the adoc binary");

    assert!(
        output.status.success(),
        "adoc --help exited with {}",
        output.status
    );

    let help = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(help.contains("Examples:"));
    assert!(help.contains("adoc document.adoc -o out.html"));
    assert!(help.contains("read from standard input") || help.contains("standard input"));
}

/// Runs `adoc --help syntax` and checks it prints the AsciiDoc syntax crib
/// sheet to standard output and exits cleanly, matching Asciidoctor's
/// `--help syntax`.
#[test]
fn help_syntax_prints_the_crib_sheet() {
    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg("--help")
        .arg("syntax")
        .output()
        .expect("run the adoc binary");

    assert!(
        output.status.success(),
        "adoc --help syntax exited with {}",
        output.status
    );

    let sheet = String::from_utf8(output.stdout).expect("stdout is UTF-8");

    // The topic prints the crib sheet itself — a well-formed AsciiDoc document
    // — rather than clap's usage statement.
    assert!(
        sheet.starts_with("= AsciiDoc Syntax\n"),
        "adoc --help syntax should print the crib sheet, got:\n{sheet}"
    );
    assert!(
        sheet.contains("== Paragraphs"),
        "the crib sheet should include its section headings"
    );
    assert!(
        output.stderr.is_empty(),
        "adoc --help syntax wrote to stderr"
    );
}

/// Runs the documented `adoc --help syntax | adoc -o -` pipeline end to end:
/// the crib sheet the first command prints is valid AsciiDoc that the second
/// renders to HTML5 without any `unsupported` fallback marker.
#[test]
fn help_syntax_output_round_trips_through_the_renderer() {
    let sheet = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg("--help")
        .arg("syntax")
        .output()
        .expect("run the adoc binary")
        .stdout;

    let mut render = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg("-o")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn the adoc binary");

    render
        .stdin
        .take()
        .expect("child stdin")
        .write_all(&sheet)
        .expect("pipe the crib sheet in");

    let output = render.wait_with_output().expect("wait for adoc");

    assert!(
        output.status.success(),
        "the rendering adoc exited with {}",
        output.status
    );

    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");

    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(
        !html.contains("unsupported"),
        "the rendered crib sheet should contain no unsupported marker:\n{html}"
    );
}

/// Runs `adoc <input> -o <output>` and checks the HTML5 lands in the file.
#[test]
fn writes_html_to_the_output_file() {
    let input = std::env::temp_dir().join(format!("adoc-cli-in-{}.adoc", std::process::id()));
    let output_path =
        std::env::temp_dir().join(format!("adoc-cli-out-{}.html", std::process::id()));
    fs::write(&input, "= Hello\n\nWorld.").expect("write temp input");

    let status = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("-o")
        .arg(&output_path)
        .status()
        .expect("run the adoc binary");
    let html = fs::read_to_string(&output_path).unwrap_or_default();
    let _ = fs::remove_file(&input);
    let _ = fs::remove_file(&output_path);

    assert!(status.success(), "adoc exited with {status}");
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<title>Hello</title>"));
}

/// Pipes AsciiDoc into the binary with no input argument and checks that the
/// HTML5 is read from standard input and written to standard output — the
/// `cat document.adoc | adoc` case.
#[test]
fn reads_stdin_and_writes_html_to_stdout() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn the adoc binary");

    child
        .stdin
        .take()
        .expect("child stdin is piped")
        .write_all(b"= Hello\n\nWorld.")
        .expect("write to child stdin");

    let output = child.wait_with_output().expect("wait for the adoc binary");

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );

    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<title>Hello</title>"));
    assert!(html.contains("<p>World.</p>"));
}

/// Runs the binary on a file that does not exist and checks it fails with a
/// nonzero exit status and an `adoc:`-prefixed error on standard error, writing
/// nothing to standard output — the documented "exit status 1 if the input
/// cannot be read" behavior.
#[test]
fn reports_failure_when_input_cannot_be_read() {
    let missing =
        std::env::temp_dir().join(format!("adoc-cli-missing-{}.adoc", std::process::id()));
    // Make sure the input really is absent, whatever ran before.
    let _ = fs::remove_file(&missing);

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&missing)
        .output()
        .expect("run the adoc binary");

    assert!(
        !output.status.success(),
        "adoc should fail on a missing input file, but exited with {}",
        output.status
    );
    assert!(output.stdout.is_empty(), "adoc wrote to stdout on failure");

    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(
        stderr.contains("adoc:"),
        "error should be prefixed with `adoc:`, got: {stderr}"
    );
}

/// Runs `adoc` on `source` from standard input with the given extra arguments,
/// returning the exit status, standard output, and standard error. Used by the
/// `-a`/`--attribute` tests, which need only vary the arguments and the source.
fn run_adoc(args: &[&str], source: &str) -> (std::process::ExitStatus, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the adoc binary");

    // `adoc` validates its arguments before it reads standard input, so an
    // invalid invocation (see `invalid_safe_mode_is_rejected`) can exit
    // before consuming the source, breaking the pipe mid-write. That is
    // expected here; the meaningful assertions are on the exit status and the
    // captured output. Any other write error is a genuine failure. Drop stdin
    // afterward so the child sees EOF (otherwise `wait_with_output` deadlocks).
    let mut stdin = child.stdin.take().expect("child stdin is piped");
    if let Err(err) = stdin.write_all(source.as_bytes()) {
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::BrokenPipe,
            "write to child stdin: {err}"
        );
    }
    drop(stdin);

    let output = child.wait_with_output().expect("wait for the adoc binary");
    (
        output.status,
        String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    )
}

/// A custom `stylesheet` set in the document header is read from the input
/// file's directory and embedded, under the `adoc` default (`unsafe`) mode.
/// This is the end-to-end custom-stylesheet path: the binary resolves the file
/// on disk without any extra flags.
#[test]
fn custom_stylesheet_is_embedded_from_the_input_directory() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-css-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let input = dir.join("doc.adoc");
    fs::write(&input, "= Doc\n:stylesheet: my-theme.css\n\nBody.").expect("write input");
    fs::write(dir.join("my-theme.css"), "body { color: #ff0000; }\n").expect("write stylesheet");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("-o")
        .arg("-")
        .output()
        .expect("run the adoc binary");
    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");

    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );
    assert!(html.contains("<style>\nbody { color: #ff0000; }\n</style>"));

    // A custom stylesheet suppresses the default stylesheet and the web fonts.
    assert!(!html.contains("/*! Asciidoctor default stylesheet"));
    assert!(!html.contains("fonts.googleapis.com"));
}

/// Under `--safe-mode=secure`, the same custom stylesheet is *linked* (at its
/// normalized web path) rather than read from disk.
#[test]
fn custom_stylesheet_is_linked_under_secure() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-css-link-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    let input = dir.join("doc.adoc");
    fs::write(&input, "= Doc\n:stylesheet: my-theme.css\n\nBody.").expect("write input");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("--safe-mode=secure")
        .arg("-o")
        .arg("-")
        .output()
        .expect("run the adoc binary");
    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");

    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );
    assert!(html.contains("<link rel=\"stylesheet\" href=\"./my-theme.css\">"));
    assert!(!html.contains("<style>"));
}

/// `-a name=value` supplies a document attribute and, being an override, wins
/// over an assignment of the same name in the document header.
#[test]
fn attribute_override_beats_the_document_header() {
    let source = "= Doc\n:webfonts: from-header\n\nBody.";
    let (status, html, _) = run_adoc(&["-a", "webfonts=from-cli", "-o", "-"], source);

    assert!(status.success(), "adoc exited with {status}");
    assert!(html.contains(
        "<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css?family=from-cli\">"
    ));
}

/// `-a name=value@` is a soft default, so a document-header assignment of the
/// same name wins over it.
#[test]
fn soft_attribute_yields_to_the_document_header() {
    let source = "= Doc\n:webfonts: from-header\n\nBody.";
    let (status, html, _) = run_adoc(&["-a", "webfonts=from-cli@", "-o", "-"], source);

    assert!(status.success(), "adoc exited with {status}");
    assert!(html.contains(
        "<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css?family=from-header\">"
    ));
}

/// `-a name!` unsets an attribute; here it drops the web-font `<link>`.
#[test]
fn attribute_unset_drops_the_web_font_link() {
    let (status, html, _) = run_adoc(&["-a", "webfonts!", "-o", "-"], "= Doc\n\nBody.");

    assert!(status.success(), "adoc exited with {status}");
    assert!(!html.contains("<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com"));
    // The default stylesheet is still embedded.
    assert!(html.contains("<style>"));
}

/// The leading-bang form `-a !name` unsets an attribute too, matching
/// Asciidoctor's alternative to the trailing `name!`.
#[test]
fn attribute_leading_bang_unsets() {
    let (status, html, _) = run_adoc(&["-a", "!webfonts", "-o", "-"], "= Doc\n\nBody.");

    assert!(status.success(), "adoc exited with {status}");
    assert!(!html.contains("<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com"));
    // The default stylesheet is still embedded.
    assert!(html.contains("<style>"));
}

/// A `!` on either end of the key unsets the attribute and discards any
/// `=value`, matching Asciidoctor: `-a name!=value` and `-a !name=value` both
/// unset `name` rather than assigning the value.
#[test]
fn bang_key_unsets_and_discards_value() {
    for spec in ["webfonts!=X:400", "!webfonts=X:400"] {
        let (status, html, _) = run_adoc(&["-a", spec, "-o", "-"], "= Doc\n\nBody.");

        assert!(status.success(), "adoc exited with {status} for -a {spec}");
        assert!(
            !html.contains("<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com"),
            "-a {spec} should unset webfonts and drop the font link"
        );
        // The discarded value must not leak through as a font family.
        assert!(
            !html.contains("family=X:400"),
            "-a {spec} must discard the value"
        );
    }
}

/// `-a linkcss` links the stylesheet instead of embedding it.
#[test]
fn attribute_set_links_the_stylesheet() {
    let (status, html, _) = run_adoc(&["-a", "linkcss", "-o", "-"], "= Doc\n\nBody.");

    assert!(status.success(), "adoc exited with {status}");
    assert!(html.contains("<link rel=\"stylesheet\" href=\"./asciidoctor.css\">"));
    assert!(!html.contains("<style>"));
}

/// The soft-toggle forms `-a name@` (set) and `-a name!@` (unset) apply when
/// the document is silent but yield to a document assignment of the same name.
#[test]
fn soft_toggle_attributes_yield_to_the_document() {
    // `-a linkcss@` softly sets `linkcss`: with the document silent, the
    // stylesheet is linked...
    let (status, linked, _) = run_adoc(&["-a", "linkcss@", "-o", "-"], "= Doc\n\nBody.");
    assert!(status.success(), "adoc exited with {status}");
    assert!(linked.contains("<link rel=\"stylesheet\" href=\"./asciidoctor.css\">"));

    // ...but the document can turn it back off, so the stylesheet is embedded.
    let (_, relinked, _) = run_adoc(&["-a", "linkcss@", "-o", "-"], "= Doc\n:linkcss!:\n\nBody.");
    assert!(!relinked.contains("./asciidoctor.css"));
    assert!(relinked.contains("<style>"));

    // `-a webfonts!@` softly unsets `webfonts`: with the document silent, the
    // web-font link is gone...
    let (_, unfonted, _) = run_adoc(&["-a", "webfonts!@", "-o", "-"], "= Doc\n\nBody.");
    assert!(!unfonted.contains("<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com"));

    // ...but a document assignment of `webfonts` wins.
    let (_, refonted, _) = run_adoc(
        &["-a", "webfonts!@", "-o", "-"],
        "= Doc\n:webfonts: X:400\n\nBody.",
    );
    assert!(refonted.contains(
        "<link rel=\"stylesheet\" href=\"https://fonts.googleapis.com/css?family=X:400\">"
    ));
}

/// When the output file cannot be written, adoc fails with a nonzero exit
/// status and an `adoc:`-prefixed error, writing nothing to standard output.
///
/// adoc creates a missing output directory (matching Asciidoctor), so a merely
/// absent parent is not an error. To force a genuine failure, the output path's
/// parent is a regular file here, which cannot be turned into a directory.
#[test]
fn reports_failure_when_output_cannot_be_written() {
    let input =
        std::env::temp_dir().join(format!("adoc-cli-badout-in-{}.adoc", std::process::id()));

    // A regular file standing where the output's parent directory would need to
    // be, so creating that directory (and thus the write) fails.
    let blocker = std::env::temp_dir().join(format!("adoc-cli-blocker-{}", std::process::id()));
    let unwritable = blocker.join("out.html");
    fs::write(&input, "= Hello\n\nWorld.").expect("write temp input");
    fs::write(&blocker, "not a directory").expect("write blocker file");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("-o")
        .arg(&unwritable)
        .output()
        .expect("run the adoc binary");
    let _ = fs::remove_file(&input);
    let _ = fs::remove_file(&blocker);

    assert!(
        !output.status.success(),
        "adoc should fail when the output cannot be written, but exited with {}",
        output.status
    );
    assert!(output.stdout.is_empty(), "adoc wrote to stdout on failure");

    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(
        stderr.contains("adoc:"),
        "error should be prefixed with `adoc:`, got: {stderr}"
    );
}

/// An unrecognized `-S`/`--safe-mode` value is rejected with a nonzero exit
/// status and an `adoc:`-prefixed error naming the offending mode.
#[test]
fn invalid_safe_mode_is_rejected() {
    let (status, stdout, stderr) = run_adoc(&["-S", "bogus", "-o", "-"], "= Doc\n\nBody.");

    assert!(
        !status.success(),
        "adoc should reject an unrecognized safe mode"
    );
    assert!(stdout.is_empty(), "adoc wrote to stdout on failure");
    assert!(
        stderr.contains("adoc:")
            && stderr.contains("invalid safe mode")
            && stderr.contains("bogus"),
        "error should name the invalid safe mode, got: {stderr}"
    );
}

/// A shared docinfo file sitting next to the input is read from disk (via the
/// base directory `adoc` derives from the input path) and its content is
/// injected at each of the three positions: the head docinfo lands at the
/// bottom of `<head>`, the header docinfo just before `<div id="header">`, and
/// the footer docinfo just after the footer `<div>`. This exercises docinfo
/// resolution end to end.
#[test]
fn docinfo_files_are_read_from_disk_and_injected() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-docinfo-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create docinfo dir");
    let input = dir.join("document.adoc");
    let derived = dir.join("document.html");

    fs::write(&input, "= Doc\n:docinfo: shared\n\nBody.").expect("write input");
    fs::write(dir.join("docinfo.html"), "<meta name=\"di-head\">\n").expect("write head docinfo");

    fs::write(
        dir.join("docinfo-header.html"),
        "<div class=\"di-header\"></div>\n",
    )
    .expect("write header docinfo");

    fs::write(
        dir.join("docinfo-footer.html"),
        "<p class=\"di-footer\"></p>\n",
    )
    .expect("write footer docinfo");

    let status = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .status()
        .expect("run the adoc binary");

    assert!(status.success(), "adoc exited with {status}");

    let html = fs::read_to_string(&derived).unwrap_or_default();
    let _ = fs::remove_dir_all(&dir);

    // Head docinfo appears flush above `</head>` (its trailing newline
    // chomped).
    assert!(
        html.contains("<meta name=\"di-head\">\n</head>"),
        "head docinfo not placed at the bottom of <head>: {html}"
    );

    // Header docinfo appears immediately before the header div.
    assert!(
        html.contains("<div class=\"di-header\"></div>\n<div id=\"header\">"),
        "header docinfo not placed before the header div"
    );

    // Footer docinfo appears immediately after the footer div, before
    // `</body>`.
    assert!(
        html.contains("</div>\n<p class=\"di-footer\"></p>\n</body>"),
        "footer docinfo not placed after the footer div"
    );
}

/// Under the `secure` safe mode, docinfo files are not read even when the
/// `docinfo` attribute is set and the file exists — matching Asciidoctor, which
/// disables docinfo at `secure` and above.
#[test]
fn secure_safe_mode_disables_docinfo() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-docinfo-secure-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create docinfo dir");
    let input = dir.join("document.adoc");

    fs::write(&input, "= Doc\n:docinfo: shared\n\nBody.").expect("write input");
    fs::write(dir.join("docinfo.html"), "<meta name=\"di-head\">\n").expect("write head docinfo");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .args(["-S", "secure", "-o", "-"])
        .output()
        .expect("run the adoc binary");

    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );

    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");

    assert!(
        !html.contains("di-head"),
        "docinfo should be disabled under the secure safe mode"
    );
}

/// Under the jailed `--safe` mode, a docinfo file inside the base directory is
/// still read and injected — the jail confines reads to the base directory but
/// does not forbid them, matching Asciidoctor.
#[test]
fn safe_mode_still_reads_in_base_docinfo() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-docinfo-safe-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create docinfo dir");
    let input = dir.join("document.adoc");

    fs::write(&input, "= Doc\n:docinfo: shared\n\nBody.").expect("write input");
    fs::write(dir.join("docinfo.html"), "<meta name=\"di-head\">\n").expect("write head docinfo");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .args(["--safe", "-o", "-"])
        .output()
        .expect("run the adoc binary");

    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );

    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");

    assert!(
        html.contains("<meta name=\"di-head\">\n</head>"),
        "in-base docinfo should still be injected under --safe"
    );
}

/// Under the `server` safe mode, a document that enables docinfo itself
/// (`:docinfo: shared` in its header) is ignored — Asciidoctor's SERVER
/// "prevents the document from setting … docinfo". The file is present but must
/// not be read.
#[test]
fn server_ignores_document_set_docinfo() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-docinfo-server-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create docinfo dir");
    let input = dir.join("document.adoc");

    fs::write(&input, "= Doc\n:docinfo: shared\n\nBody.").expect("write input");
    fs::write(dir.join("docinfo.html"), "<meta name=\"di-head\">\n").expect("write head docinfo");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .args(["-S", "server", "-o", "-"])
        .output()
        .expect("run the adoc binary");

    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );

    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");

    assert!(
        !html.contains("di-head"),
        "a document-set docinfo must be ignored under the server safe mode"
    );
}

/// A `-a` spec with no attribute name is ignored, as in Asciidoctor, so a
/// script can pass `-a "$VAR"` with an empty variable.
#[test]
fn empty_attribute_name_is_ignored() {
    for spec in ["", " ", "=", "=value", "!", "@", "!@"] {
        let (status, stdout, stderr) = run_adoc(&["-a", spec, "-o", "-"], "= Doc\n\nBody.");
        assert!(status.success(), "{spec:?}: {stderr}");
        assert!(stdout.contains("<p>Body.</p>"), "{spec:?}: {stdout}");
    }
}

/// Usage errors and unsupported options exit with status 1, as in Asciidoctor,
/// while requests for information succeed.
#[test]
fn exit_status_matches_asciidoctor() {
    for args in [
        &["--bogus"][..],
        &["-o"],
        &["-T", "templates"],
        &["-E", "haml"],
        &["--eruby", "erubi"],
        &["-I", "lib"],
        &["-rlib"],
    ] {
        let (status, stdout, stderr) = run_adoc(args, "Body.");
        assert_eq!(status.code(), Some(1), "{args:?}");
        assert!(stdout.is_empty(), "{args:?}: {stdout}");
        assert!(
            stderr.contains(args[0].get(..2).unwrap()),
            "{args:?}: {stderr}"
        );
    }

    for args in [&["--help"][..], &["-V"], &["-hsyntax"], &["--trace"]] {
        let (status, stdout, stderr) = run_adoc(args, "Body.");
        assert_eq!(status.code(), Some(0), "{args:?}: {stderr}");
        assert!(!stdout.is_empty(), "{args:?}");
    }
}

/// Dates and times are in the local time zone, with the offset in effect at
/// that time, unless `SOURCE_DATE_EPOCH` is set. `TZ` selects the zone, except
/// on Windows.
#[test]
fn dates_are_in_the_local_time_zone() {
    use std::time::{Duration, UNIX_EPOCH};

    // Use a new directory in Cargo's own `target` directory, which other users
    // can't write to, rather than a predictable path in the shared one.
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("adoc-cli-zone-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).expect("create a new directory");
    let input = dir.join("input.adoc");
    fs::write(&input, "= T\n\n{docdatetime}, {localtime}").expect("write temp input");

    let run = |modified: u64, epoch: &str| {
        fs::OpenOptions::new()
            .write(true)
            .open(&input)
            .and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(modified)))
            .expect("set the modification time");
        let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
            .args(["-o", "-"])
            .arg(&input)
            .env("TZ", "PST8PDT,M3.2.0,M11.1.0")
            .env("SOURCE_DATE_EPOCH", epoch)
            .output()
            .expect("run the adoc binary");
        String::from_utf8(output.stdout).expect("stdout is UTF-8")
    };

    // 2026-03-01 and 2026-07-01, both at 02:30:00 UTC.
    let winter = run(1_772_332_200, "");
    let summer = run(1_782_873_000, "");
    let pinned = run(1_782_873_000, "1772332200");
    let _ = fs::remove_dir_all(&dir);

    #[cfg(unix)]
    {
        assert!(
            winter.contains("<p>2026-02-28 18:30:00 -0800, "),
            "{winter}"
        );
        assert!(winter.contains("Last updated 2026-02-28 18:30:00 -0800"));
        assert!(winter.contains(" -0800</p>") || winter.contains(" -0700</p>"));
        assert!(
            summer.contains("<p>2026-06-30 19:30:00 -0700, "),
            "{summer}"
        );
    }

    // On Windows, `TZ` has no effect, so compare with the system's own answer.
    #[cfg(windows)]
    for (html, seconds) in [(&winter, 1_772_332_200), (&summer, 1_782_873_000)] {
        let script = format!(
            "[DateTimeOffset]::FromUnixTimeSeconds({seconds}).LocalDateTime\
             .ToString('yyyy-MM-dd HH:mm:ss', [cultureinfo]::InvariantCulture)"
        );
        let output = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output()
            .expect("run PowerShell");
        let expected = String::from_utf8(output.stdout).expect("stdout is UTF-8");
        assert!(output.status.success() && !expected.trim().is_empty());
        assert!(html.contains(&format!("<p>{} ", expected.trim())), "{html}");
    }

    assert!(pinned.contains("<p>2026-03-01 02:30:00 UTC, 02:30:00 UTC</p>"));
}

/// A conversion succeeds even if its warnings cannot be printed, but not if its
/// output cannot be.
#[cfg(target_os = "linux")]
#[test]
fn only_a_full_stdout_fails_the_run() {
    let run = |stdout: Stdio, stderr: Stdio| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_adoc"))
            .args(["-t", "-e", "-o", "-"])
            .stdin(Stdio::piped())
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .expect("spawn the adoc binary");
        let mut stdin = child.stdin.take().expect("child stdin is piped");
        stdin
            .write_all(b"1. first\n3. third\n")
            .expect("write to child stdin");
        drop(stdin);
        child.wait().expect("wait for the adoc binary").code()
    };
    let full = || {
        let file = fs::OpenOptions::new().write(true).open("/dev/full");
        Stdio::from(file.expect("open /dev/full"))
    };

    assert_eq!(run(Stdio::null(), full()), Some(0));
    assert_eq!(run(full(), Stdio::null()), Some(1));
    assert_eq!(run(full(), full()), Some(1));
}

/// Creates a fresh temp directory named after `tag` for a `copycss` test to
/// write its input, output, and copied stylesheet into.
fn copycss_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("adoc-cli-copycss-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create copycss dir");
    dir
}

/// With `linkcss` set (and `copycss` on by default under the CLI's `unsafe`
/// mode), `adoc` copies the default stylesheet next to the output HTML as
/// `asciidoctor.css`, matching Asciidoctor.
#[test]
fn linkcss_copies_the_default_stylesheet_next_to_the_output() {
    let dir = copycss_dir("default");
    let input = dir.join("doc.adoc");
    let output = dir.join("doc.html");
    fs::write(&input, "= Hello\n\nWorld.").expect("write input");

    let status = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .arg("-a")
        .arg("linkcss")
        .status()
        .expect("run the adoc binary");

    let stylesheet = dir.join("asciidoctor.css");
    let copied = fs::read_to_string(&stylesheet).unwrap_or_default();
    let html = fs::read_to_string(&output).unwrap_or_default();
    let _ = fs::remove_dir_all(&dir);

    assert!(status.success(), "adoc exited with {status}");
    assert!(
        html.contains(r#"<link rel="stylesheet" href="./asciidoctor.css">"#),
        "the HTML should link the stylesheet"
    );
    assert!(
        copied.contains("Asciidoctor default stylesheet") || !copied.is_empty(),
        "asciidoctor.css should be copied next to the output"
    );
}

/// When the output file coincides with the copied stylesheet's destination
/// (`adoc -a linkcss -o asciidoctor.css …`), `adoc` skips the copy with a
/// warning rather than letting it clobber — or be clobbered by — the HTML
/// output: the `-o` file wins and holds the HTML.
#[test]
fn stylesheet_copy_does_not_clobber_the_output_file() {
    let dir = copycss_dir("collide");
    let input = dir.join("doc.adoc");
    // The output file is named exactly like the copied default stylesheet.
    let output = dir.join("asciidoctor.css");
    fs::write(&input, "= Hello\n\nWorld.").expect("write input");

    let result = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .arg("-a")
        .arg("linkcss")
        .output()
        .expect("run the adoc binary");

    let written = fs::read_to_string(&output).unwrap_or_default();
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        result.status.success(),
        "adoc exited with {}",
        result.status
    );

    // The output file holds the requested HTML, not stylesheet CSS.
    assert!(
        written.starts_with("<!DOCTYPE html>"),
        "the -o file should hold the HTML output, was: {written:.40}"
    );

    // adoc warns that it skipped the copy because it is the output file.
    assert!(
        stderr.contains("not copying the stylesheet"),
        "adoc should warn about the collision; stderr was: {stderr}"
    );
}

/// Unsetting `copycss` (`-a copycss!`) keeps `adoc` from writing the stylesheet
/// file even though the HTML still links it.
#[test]
fn copycss_unset_does_not_copy_the_stylesheet() {
    let dir = copycss_dir("unset");
    let input = dir.join("doc.adoc");
    let output = dir.join("doc.html");
    fs::write(&input, "= Hello\n\nWorld.").expect("write input");

    let status = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .arg("-a")
        .arg("linkcss")
        .arg("-a")
        .arg("copycss!")
        .status()
        .expect("run the adoc binary");

    let stylesheet_exists = dir.join("asciidoctor.css").exists();
    let _ = fs::remove_dir_all(&dir);

    assert!(status.success(), "adoc exited with {status}");
    assert!(
        !stylesheet_exists,
        "asciidoctor.css must not be copied when copycss is unset"
    );
}

/// Runs `adoc -a linkcss -D out <args> doc.adoc` in `dir`, where _doc.adoc_ has
/// been given `header` lines after its title.
fn run_copycss(dir: &std::path::Path, header: &str, args: &[&str]) -> std::process::Output {
    fs::write(
        dir.join("doc.adoc"),
        format!("= Hello\n:linkcss:\n{header}\nWorld."),
    )
    .expect("write input");

    Command::new(env!("CARGO_BIN_EXE_adoc"))
        .current_dir(dir)
        .args(["-D", "out"])
        .args(args)
        .arg("doc.adoc")
        .output()
        .expect("run the adoc binary")
}

/// A `stylesdir` outside the output directory receives the stylesheet under
/// `unsafe`, matching Asciidoctor, and nothing is written there under `safe`.
#[test]
fn only_unsafe_mode_copies_the_stylesheet_outside_the_output_directory() {
    let dir = copycss_dir("outside");
    let absolute = dir.join("absolute");

    for (stylesdir, copied) in [
        ("../up".to_string(), dir.join("up/asciidoctor.css")),
        (
            absolute.to_string_lossy().into_owned(),
            absolute.join("asciidoctor.css"),
        ),
    ] {
        let attribute = format!("stylesdir={stylesdir}");

        let result = run_copycss(&dir, "", &["-S", "safe", "-a", &attribute]);
        assert!(result.status.success());
        assert!(!copied.exists(), "{stylesdir} must not be used under safe");

        let result = run_copycss(&dir, "", &["-a", &attribute]);
        assert!(result.status.success());
        assert!(copied.is_file(), "{stylesdir} should hold the stylesheet");
    }

    let _ = fs::remove_dir_all(&dir);
}

/// Under `server` a document cannot trigger the stylesheet copy, but the
/// command line can.
#[test]
fn server_mode_copies_the_stylesheet_only_on_request() {
    let dir = copycss_dir("server");

    let result = run_copycss(&dir, ":copycss:\n", &["-S", "server"]);
    assert!(result.status.success());
    assert!(!dir.join("out/asciidoctor.css").exists());

    let result = run_copycss(&dir, "", &["-S", "server", "-a", "copycss"]);
    assert!(result.status.success());
    assert!(dir.join("out/asciidoctor.css").is_file());

    let _ = fs::remove_dir_all(&dir);
}

/// The stylesheet copy never overwrites an input file, whether that is the
/// document being converted or another one in the same run.
#[test]
fn stylesheet_copy_does_not_overwrite_an_input() {
    let dir = copycss_dir("input");
    let other = dir.join("other.adoc");
    fs::write(dir.join("theme.css"), "body { color: teal; }").expect("write css");
    fs::write(&other, "= Other").expect("write other");

    for (target, extra) in [("doc.adoc", None), ("other.adoc", Some("other.adoc"))] {
        let header = format!(":stylesheet: ../{target}\n:copycss: theme.css\n");
        let args: Vec<&str> = extra.into_iter().collect();
        let result = run_copycss(&dir, &header, &args);
        let stderr = String::from_utf8_lossy(&result.stderr).into_owned();

        assert!(!result.status.success());
        assert!(stderr.contains("it is an input file"), "stderr: {stderr}");
        assert!(dir.join("out/doc.html").is_file());

        let source = fs::read_to_string(dir.join("doc.adoc")).unwrap();
        assert!(source.starts_with("= Hello"));
        assert_eq!(fs::read_to_string(&other).unwrap(), "= Other");
    }

    let _ = fs::remove_dir_all(&dir);
}

/// A stylesheet that cannot be copied fails the run, but the HTML is still
/// written. Here `safe` mode refuses to write through a symbolic link.
#[cfg(unix)]
#[test]
fn failed_stylesheet_copy_still_writes_the_html() {
    let dir = copycss_dir("symlink");
    let victim = dir.join("victim.rc");
    fs::write(&victim, "original").expect("write victim");
    fs::create_dir_all(dir.join("out")).expect("create out");
    std::os::unix::fs::symlink(&victim, dir.join("out/asciidoctor.css")).expect("symlink");

    let result = run_copycss(&dir, "", &["-S", "safe"]);
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();

    assert!(!result.status.success());
    assert!(
        stderr.contains("could not copy the stylesheet"),
        "stderr was: {stderr}"
    );
    assert_eq!(fs::read_to_string(&victim).unwrap(), "original");
    assert!(dir.join("out/doc.html").is_file());

    let _ = fs::remove_dir_all(&dir);
}

/// Writing the HTML to standard output has no output directory, so `copycss` is
/// inert — nothing is copied, matching Asciidoctor.
#[test]
fn copycss_is_inert_when_writing_to_stdout() {
    let dir = copycss_dir("stdout");
    let input = dir.join("doc.adoc");
    fs::write(&input, "= Hello\n\nWorld.").expect("write input");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg(&input)
        .arg("-o")
        .arg("-")
        .arg("-a")
        .arg("linkcss")
        .current_dir(&dir)
        .output()
        .expect("run the adoc binary");

    // No stylesheet is written anywhere near the input or the working
    // directory.
    let near_input = dir.join("asciidoctor.css").exists();
    let _ = fs::remove_dir_all(&dir);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );
    assert!(
        !near_input,
        "copycss must not write a stylesheet when the HTML goes to stdout"
    );
    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(html.contains(r#"<link rel="stylesheet" href="./asciidoctor.css">"#));
}

/// With `-D`, inputs from different directories that share a base name derive
/// the same output name and collapse onto one file: `adoc` writes them in
/// order, so the last one wins, with no error.
///
/// This is deliberate parity, not an oversight. Asciidoctor 2.0.26 — this
/// crate's output oracle — flattens every input into the destination directory
/// by its derived base name with no source-tree preservation (it has no
/// `--source-dir`), so `asciidoctor -D build a/guide.adoc b/guide.adoc`
/// likewise exits 0 and leaves a single `build/guide.html` holding the second
/// document. Warning or erroring on the collision would diverge from that
/// oracle.
#[test]
fn destination_dir_same_basename_inputs_last_one_wins() {
    let root = std::env::temp_dir().join(format!("adoc-cli-dcollide-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("a")).expect("create dir a");
    fs::create_dir_all(root.join("b")).expect("create dir b");
    fs::write(root.join("a/guide.adoc"), "= A\n\nFrom directory A.").expect("write a");
    fs::write(root.join("b/guide.adoc"), "= B\n\nFrom directory B.").expect("write b");
    let build = root.join("build");

    let output = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg("-D")
        .arg(&build)
        .arg(root.join("a/guide.adoc"))
        .arg(root.join("b/guide.adoc"))
        .output()
        .expect("run the adoc binary");

    let entries: Vec<_> = fs::read_dir(&build)
        .expect("read build dir")
        .map(|e| e.expect("dir entry").file_name())
        .collect();
    let html = fs::read_to_string(build.join("guide.html")).unwrap_or_default();
    let _ = fs::remove_dir_all(&root);

    assert!(
        output.status.success(),
        "adoc exited with {}",
        output.status
    );

    // Both inputs collapsed onto the single derived name, and the second wins.
    assert_eq!(entries, [std::ffi::OsString::from("guide.html")]);
    assert!(
        html.contains("From directory B."),
        "the last input should win, got: {html}"
    );
}

/// Runs the binary with `--failure-level=WARN` on a document that provokes a
/// parser warning and checks that it exits with a nonzero status while still
/// converting — the documented "fail the build on a warning" behavior, driven
/// through the real process so the exit-code mapping in `main` is exercised.
#[test]
fn failure_level_makes_a_warning_exit_nonzero() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_adoc"))
        .arg("--failure-level=WARN")
        .arg("-o")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the adoc binary");

    child
        .stdin
        .take()
        .expect("child stdin is piped")
        .write_all(b"1. first\n3. third\n")
        .expect("write to child stdin");

    let output = child.wait_with_output().expect("wait for the adoc binary");

    // The out-of-sequence list item is a warning, so the run exits nonzero.
    assert!(
        !output.status.success(),
        "adoc should fail at --failure-level=WARN on a warning, but exited with {}",
        output.status
    );

    // The conversion still happened: the HTML is on standard output, and the
    // warning is reported on standard error.
    let html = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(html.starts_with("<!DOCTYPE html>"));
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(
        stderr.contains("WARNING"),
        "expected a warning, got: {stderr}"
    );
}
