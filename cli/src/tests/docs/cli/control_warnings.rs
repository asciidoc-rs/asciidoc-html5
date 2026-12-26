use clap::Parser as _;

use crate::{run_with_streams, tests::sdd::*, Cli, TEST_STDIN_NOT_A_TERMINAL};

track_file!("docs/modules/cli/pages/control-warnings.adoc");

// This crate's "Control Warnings" page. It documents how `adoc` surfaces
// warnings: printed to standard error by default, silenced by `-q`, expanded to
// the info level by `-v`, turned into a non-zero exit code by
// `--failure-level`, and accepting Asciidoctor's `-w` as a no-op. Descriptive
// prose is tracked as non-normative; each `adoc` invocation and the behavior
// claimed for it is verified by driving the command end to end and inspecting
// the stream it writes to and the exit status it computes.

/// Pipes `source` through `adoc` with `args`, driving the fully injectable
/// [`run_with_streams`] core so both the warning stream and the failure-level
/// exit status are observable. Returns `(failure_reached, stdout, stderr)`.
fn run_piped(args: &[&str], source: &str) -> (bool, String, String) {
    let cli = Cli::parse_from(std::iter::once("adoc").chain(args.iter().copied()));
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
    (
        failed,
        String::from_utf8(stdout).expect("stdout is UTF-8"),
        String::from_utf8(stderr).expect("stderr is UTF-8"),
    )
}

non_normative!(
    r#"
= Control Warnings
:navtitle: Control Warnings
:description: How the adoc command reports warnings, and the options that silence them, add detail, or turn them into a failing exit code.

When `adoc` parses a document, anything ambiguous or likely unintended -- an
ordered list whose item numbers skip, a delimited block that is never closed, a
cross reference to an id that is not defined -- is reported as a warning. By
default `adoc` prints these warnings to standard error and still writes the
converted HTML, matching Asciidoctor.

[NOTE]
====
The prose on this page is non-normative documentation. The `adoc` invocations it
shows are normative: they are verified against the implementation, so the
documented behavior is guaranteed.
====

"#
);

// By default a document that provokes a warning prints one line to standard
// error — naming `<stdin>`, the line, and the condition — while the converted
// HTML goes to standard output, the two streams kept separate.
#[test]
fn warnings_print_to_standard_error_by_default() {
    verifies!(
        r#"
== Warnings print to standard error

Give a document that provokes a warning -- here an ordered list whose explicit
item numbers skip from 1 to 3 -- and `adoc` prints a warning line to standard
error while the HTML goes to standard output:

 $ printf '1. first\n3. third\n' | adoc -o -

The warning names the source (`<stdin>` for piped input, or the input file's
name), the line, and what was found:

 adoc: WARNING: <stdin>: line 2: list item index: expected 2, got 3

Because warnings go to standard error, they never mix into the converted HTML on
standard output.

"#
    );

    let (failed, stdout, stderr) = run_piped(&["-o", "-"], "1. first\n3. third\n");

    // The warning line is emitted verbatim on standard error.
    assert_eq!(
        stderr.trim_end(),
        "adoc: WARNING: <stdin>: line 2: list item index: expected 2, got 3"
    );

    // The HTML lands on standard output, with no warning text mixed in, and the
    // default failure level (FATAL) leaves the exit status successful.
    assert!(stdout.starts_with("<!DOCTYPE html>"));
    assert!(!stdout.contains("WARNING"));
    assert!(!failed);
}

// A file that rendering needs but can't read is reported like the parser's
// warnings, as is a path that the safe mode refuses.
#[test]
fn unreadable_files_are_reported() {
    verifies!(
        r#"
== Files that cannot be read

`adoc` also warns about a file that it needs for the output but cannot read,
such as an image to embed under the `data-uri` attribute. The rest of the
document is still converted:

 $ printf 'image::missing.png[]\n' | adoc -a data-uri -o -

The warning gives the path that was tried, but not the line. If the current
directory is `/docs`, it is:

 adoc: WARNING: image to embed not found or not readable: /docs/missing.png

The same goes for a custom stylesheet and for an SVG image with the `inline`
option. As in Asciidoctor, the warning for such an SVG image starts with `<stdin>`
even if the input is a file.

You also get a warning if the xref:ROOT:safe-modes.adoc[safe mode] does not let a
path leave the base directory. `adoc` then looks for the file inside the base
directory:

 $ printf 'image::../logo.png[]\n' | adoc -S safe -a data-uri -o -

The path is reported first, and then the file, unless there is one of that name in
the base directory:

 adoc: WARNING: image has illegal reference to ancestor of jail; recovering automatically

The same goes for the target of an `include::` directive. If the file is not in the
base directory either, that is reported first, with its line.

If a document uses the same missing file more than once, `adoc` reports it only
once.

"#
    );

    let cwd = std::env::current_dir().expect("a current directory");
    let args = ["-a", "data-uri", "-o", "-"];

    let (failed, stdout, stderr) = run_piped(&args, "image::missing.png[]\n");
    let missing = |name: &str| {
        format!(
            "adoc: WARNING: image to embed not found or not readable: {}\n",
            cwd.join(name).display()
        )
    };
    assert_eq!(stderr, missing("missing.png"));
    assert!(stdout.contains("data:image/png;base64,\""));
    assert!(!failed);

    let (_, _, stderr) = run_piped(
        &["-S", "safe", "-a", "data-uri", "-o", "-"],
        "image::../logo.png[]\n",
    );
    let refused = "adoc: WARNING: image has illegal reference to ancestor of jail; recovering \
                   automatically\n";
    assert_eq!(stderr, format!("{refused}{}", missing("logo.png")));

    // The same goes for an include target.
    let (_, _, stderr) = run_piped(&["-S", "safe", "-o", "-"], "include::../no.adoc[]\n");
    let (first, second) = stderr.split_once('\n').expect("two lines");
    assert!(first.starts_with("adoc: ERROR: <stdin>: line 1: include file not found: "));
    assert_eq!(
        second,
        "adoc: WARNING: include file has illegal reference to ancestor of jail; recovering \
         automatically\n"
    );

    let (_, _, stderr) = run_piped(&args, "image::missing.png[]\n\nimage:missing.png[]\n");
    assert_eq!(stderr, missing("missing.png"));

    // The same goes for a stylesheet and an inline SVG.
    let source = "= Doc\n:stylesheet: missing.css\n\nimage::missing.svg[opts=inline]\n";
    let (_, _, stderr) = run_piped(&["-o", "-"], source);
    let expected = |label: &str, name: &str| {
        format!(
            "adoc: WARNING: <stdin>: {label} does not exist or cannot be read: {}\n",
            cwd.join(name).display()
        )
    };
    assert_eq!(
        stderr,
        expected("stylesheet", "missing.css") + &expected("SVG", "missing.svg")
    );
}

// `-q`/`--quiet` suppresses the warning stream while still converting: the HTML
// is written but standard error stays empty.
#[test]
fn q_silences_warnings() {
    verifies!(
        r#"
== Silence warnings with -q

Pass `-q` (`--quiet`) to suppress all log output, warnings included. The
conversion still runs and its HTML is still written; only the messages are
silenced:

 $ printf '1. first\n3. third\n' | adoc -q -o -

"#
    );

    let (_failed, stdout, stderr) = run_piped(&["-q", "-o", "-"], "1. first\n3. third\n");
    assert!(stderr.is_empty(), "expected no output, got: {stderr}");
    assert!(stdout.starts_with("<!DOCTYPE html>"));
}

// `-v`/`--verbose` reports the lower, info- and debug-level diagnostics that
// are held back by default; the last of `-q` and `-v` wins.
#[test]
fn v_shows_low_severity_diagnostics() {
    verifies!(
        r#"
== Show more detail with -v

A few low-severity diagnostics are held back by default, since they are easily
false positives. Pass `-v` (`--verbose`) to report them too. A cross reference
whose target is not defined is reported at the `INFO` level:

 $ printf 'See <<no-such-id>>.\n' | adoc -v -o -

The reference above then reports:

 adoc: INFO: <stdin>: line 1: possible invalid reference: no-such-id

A block style that `adoc` does not know, such as one meant for a diagram
extension, is reported at the `DEBUG` level:

 $ printf '[plantuml]\n----\na -> b\n----\n' | adoc -v -o -

That block then reports:

 adoc: DEBUG: <stdin>: line 2: unknown style for listing block: plantuml

`-q` and `-v` are opposites. If you give both, the last one wins.

"#
    );

    for (source, expected) in [
        (
            "See <<no-such-id>>.\n",
            "adoc: INFO: <stdin>: line 1: possible invalid reference: no-such-id",
        ),
        (
            "[plantuml]\n----\na -> b\n----\n",
            "adoc: DEBUG: <stdin>: line 2: unknown style for listing block: plantuml",
        ),
    ] {
        // Under `-v`, the low-severity diagnostic is reported verbatim.
        let (_failed, _stdout, stderr) = run_piped(&["-v", "-o", "-"], source);
        assert_eq!(stderr.trim_end(), expected);

        // Without `-v`, the same run reports nothing.
        let (_failed, _stdout, stderr) = run_piped(&["-o", "-"], source);
        assert!(stderr.is_empty(), "{stderr}");
    }

    // The last of `-q` and `-v` wins.
    let source = "See <<no-such-id>>.\n";
    let (_failed, _stdout, stderr) = run_piped(&["-q", "-v", "-o", "-"], source);
    assert!(stderr.contains("INFO"), "{stderr}");
    let (_failed, _stdout, stderr) = run_piped(&["-v", "-q", "-o", "-"], source);
    assert!(stderr.is_empty(), "{stderr}");
}

// `--failure-level` turns diagnostics at or above the named level into a
// non-zero exit code (WARN catching any warning), and the level is evaluated
// even under `-q`, so the run can fail silently.
#[test]
fn failure_level_sets_the_exit_code() {
    verifies!(
        r#"
== Fail the build with --failure-level

By default a warning does not change the exit code: `adoc` reports it and exits
0. Pass `--failure-level` to make diagnostics at or above a level fail the run
instead, so a build script can stop on them. The accepted levels are `INFO`,
`WARN`, `ERROR`, and `FATAL` (the default, effectively never reached by a
parse).

Setting the level to `WARN` makes any warning or error exit non-zero:

 $ printf '1. first\n3. third\n' | adoc --failure-level=WARN -o -

Setting it to `ERROR` tolerates warnings and fails only on an error, such as an
include file that is not found:

 $ printf 'include::no-such-file.adoc[]\n' | adoc --failure-level=ERROR -o -

Diagnostics have the same levels as in Asciidoctor. The `DEBUG` diagnostics that
`-v` shows never change the exit code. An undefined cross reference counts towards
`--failure-level=INFO` only under `-v`.

The failure level is evaluated even under `-q`, so you can fail the build on a
warning without printing anything:

 $ printf '1. first\n3. third\n' | adoc -q --failure-level=WARN -o -

"#
    );

    let source = "1. first\n3. third\n";

    // Every documented level parses; `WARN` is case-insensitive and `WARNING`
    // is accepted as its alias.
    for level in ["INFO", "WARN", "warning", "ERROR", "FATAL"] {
        let arg = format!("--failure-level={level}");
        run_piped(&[&arg, "-o", "-"], source);
    }

    // `--failure-level=WARN` makes the warning fail the run (non-zero exit),
    // while the warning is still printed.
    let (failed, _stdout, stderr) = run_piped(&["--failure-level=WARN", "-o", "-"], source);
    assert!(failed);
    assert!(stderr.contains("WARNING"));

    // `--failure-level=ERROR` tolerates that warning but not a missing include.
    let (failed, _stdout, _stderr) = run_piped(&["--failure-level=ERROR", "-o", "-"], source);
    assert!(!failed);
    let (failed, _stdout, stderr) = run_piped(
        &["--failure-level=ERROR", "-o", "-"],
        "include::no-such-file.adoc[]\n",
    );
    assert!(failed);
    assert!(stderr.contains("ERROR"), "{stderr}");

    // A debug-level diagnostic is below every level the option accepts.
    let (failed, _stdout, _stderr) = run_piped(
        &["-v", "--failure-level=INFO", "-o", "-"],
        "[plantuml]\n----\na -> b\n----\n",
    );
    assert!(!failed);

    // An undefined cross reference is only looked for under `-v`.
    let xref = "See <<no-such-id>>.\n";
    let (failed, _stdout, _stderr) = run_piped(&["-v", "--failure-level=INFO", "-o", "-"], xref);
    assert!(failed);
    let (failed, _stdout, _stderr) = run_piped(&["--failure-level=INFO", "-o", "-"], xref);
    assert!(!failed);

    // Adding `-q` keeps the failure but silences the message.
    let (failed, _stdout, stderr) = run_piped(&["-q", "--failure-level=WARN", "-o", "-"], source);
    assert!(failed);
    assert!(stderr.is_empty(), "{stderr}");

    // Without `--failure-level`, the default is never reached by the warning,
    // so the exit status stays successful.
    let (failed, _stdout, _stderr) = run_piped(&["-o", "-"], source);
    assert!(!failed);
}

// Asciidoctor's `-w`/`--warnings` is accepted for compatibility but has no
// effect: parser warnings print by default whether or not it is given.
#[test]
fn w_is_accepted_but_has_no_effect() {
    verifies!(
        r#"
== Compatibility with asciidoctor -w

Asciidoctor's `-w` (`--warnings`) turns on the Ruby interpreter's own script
warnings, which have no analog in this native binary. `adoc` accepts `-w` so
`asciidoctor -w` invocations keep working, but the flag has no effect: warnings
are printed by default regardless, and `-q` is what silences them.

 $ printf '1. first\n3. third\n' | adoc -w -o -
"#
    );

    let source = "1. first\n3. third\n";

    // `-w` parses into its flag and does not disturb the default output: the
    // warning is printed exactly as it is without the flag.
    assert!(Cli::parse_from(["adoc", "-w", "-o", "-", "-"]).warnings);
    let (_failed, _stdout, with_w) = run_piped(&["-w", "-o", "-"], source);
    let (_failed, _stdout, without_w) = run_piped(&["-o", "-"], source);
    assert!(with_w.contains("WARNING"));
    assert_eq!(with_w, without_w);
}
