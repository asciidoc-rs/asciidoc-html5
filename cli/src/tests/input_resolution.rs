//! Unit coverage for `main.rs`'s input-resolution helpers: `resolve_inputs`,
//! which turns the command's positional arguments into the ordered list of
//! sources to convert (files, expanded globs, or standard input), and
//! `expand_glob`, which it calls to match a pattern. The page-driven suites
//! exercise the common file and glob cases; these cover the edges they do not:
//! a `-` mixed in with file arguments, a glob that matches a directory, and a
//! pattern that is not valid UTF-8 or is otherwise malformed. The last group
//! covers the pattern translation in `input_pattern.rs` and the check that
//! rejects inputs `adoc` cannot convert.

use std::path::{Path, PathBuf};

use crate::{
    expand_glob,
    input_pattern::{expand_braces, spells_out_leading_dots, to_glob_syntax},
    resolve_inputs,
};

// Standard input is read only when `-` is the sole argument. A `-` mixed in
// with other inputs is an extra argument: `adoc` ignores it (matching
// Asciidoctor, which warns and skips it), rather than reading standard input a
// second time and converting the resulting empty document.
#[test]
fn a_dash_among_file_arguments_is_ignored() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-dash-among-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create dir");
    let file = dir.join("a.adoc");
    std::fs::write(&file, "= A\n").expect("write file");

    let sources = resolve_inputs(&[file.clone(), PathBuf::from("-")]).expect("resolve inputs");
    let _ = std::fs::remove_dir_all(&dir);

    // Only the file resolves; the stray `-` produces no source at all, so no
    // empty standard-input document is converted.
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].file(), Some(file.as_path()));

    // With every argument a `-`, none is the sole input, so all are ignored and
    // nothing is converted — the same as Asciidoctor emitting no document.
    let sources =
        resolve_inputs(&[PathBuf::from("-"), PathBuf::from("-")]).expect("resolve inputs");
    assert!(sources.is_empty());
}

// `expand_glob` needs a UTF-8 pattern to hand to the glob matcher, so an
// argument that is not valid UTF-8 (and names no existing file, so it is
// treated as a pattern) is rejected as invalid input rather than silently
// ignored.
#[cfg(unix)]
#[test]
fn a_non_utf8_pattern_is_rejected() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    // A lone continuation byte (0x80) never forms valid UTF-8, and no such file
    // exists, so resolution falls through to the glob path and fails there.
    let bad = PathBuf::from(OsStr::from_bytes(b"no-such-\x80-*.adoc"));

    let err = expand_glob(&bad).expect_err("non-UTF-8 pattern is rejected");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

    // The same argument fails the whole resolution, since `resolve_inputs`
    // propagates the error.
    let err = resolve_inputs(&[bad]).expect_err("resolution fails");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

// A glob can match directories as well as files; `expand_glob` keeps only the
// files, so a pattern never resolves to a directory `adoc` would then fail to
// read. Here `*` matches both a subdirectory and a file, and only the file
// comes back.
#[test]
fn a_directory_match_is_dropped() {
    let dir = std::env::temp_dir().join(format!("adoc-cli-dir-drop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("subdir")).expect("create subdir");
    let file = dir.join("doc.adoc");
    std::fs::write(&file, "= Doc\n").expect("write file");

    let pattern = dir.join("*");
    let matches = expand_glob(&pattern).expect("expand glob");
    let _ = std::fs::remove_dir_all(&dir);

    // The subdirectory is dropped; only the file remains.
    assert_eq!(matches, vec![file]);
}

// A malformed glob pattern (here, a recursive `**` that is not a whole path
// component) is likewise reported as invalid input, rather than being taken as
// a literal file name.
#[test]
fn a_malformed_glob_pattern_is_rejected() {
    let bad = PathBuf::from("no-such-dir/**bad/*.adoc");

    let err = expand_glob(&bad).expect_err("malformed pattern is rejected");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);

    // And the error propagates out of resolution.
    let err = resolve_inputs(&[bad]).expect_err("resolution fails");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

// Brace alternatives expand in the order they are written, nested groups
// included, and a brace without a partner is an ordinary character. The
// expected values are what Ruby's `Dir.glob` does.
#[test]
fn braces_expand_to_alternatives() {
    assert_eq!(expand_braces("a.adoc"), ["a.adoc"]);
    assert_eq!(expand_braces("{b,a}.adoc"), ["b.adoc", "a.adoc"]);
    assert_eq!(expand_braces("{a,{b,c}/d}"), ["a", "b/d", "c/d"]);
    assert_eq!(expand_braces("{a,b}{1,2}"), ["a1", "a2", "b1", "b2"]);
    assert_eq!(expand_braces("{,a}{}"), ["", "a"]);
    assert_eq!(expand_braces("a}{b"), ["a}{b"]);
}

/// Whether the translation of a one-component Ruby `pattern` matches `name`.
fn matches(pattern: &str, name: &str) -> bool {
    glob::Pattern::new(&to_glob_syntax(pattern))
        .expect("a valid pattern")
        .matches(name)
}

/// Asserts which printable ASCII characters the class `pattern` matches.
fn assert_class(pattern: &str, expected: &str) {
    let matched: String = (' '..='~')
        .filter(|c| matches(pattern, c.encode_utf8(&mut [0; 4])))
        .collect();
    assert_eq!(matched, expected, "{pattern}");
}

// Character classes match what they do in Ruby's `Dir.glob`, including members
// whose meaning depends on their position.
#[test]
fn character_classes_are_translated() {
    assert_class("[ab]", "ab");
    assert_class("[a-cx]", "abcx");
    assert_class("[a-]", "-a");
    assert_class("[-a]", "-a");
    assert_class("[a^!]", "!^a");
    assert_class("[+--]", "+,-");
    assert_class("[c-a]", "ac");
    assert_class("[-!]", "!-");
    assert_class("[]", "");
    assert_class("[^ -y{-~]", "z");
    assert_class("[! -y{-~]", "z");
    assert!(matches("[^]", "a"));

    // The first `]` ends the class, and a `^` elsewhere is literal.
    assert!(matches("[^a]^*", "b^c"));
    assert!(!matches("[]a]", "a"));

    // An unterminated class is left for the `glob` crate to reject.
    assert!(glob::Pattern::new(&to_glob_syntax("[^a")).is_err());
}

// Escaped characters in a class are ordinary members.
#[cfg(not(windows))]
#[test]
fn escapes_in_character_classes_are_literal() {
    assert_class(r"[a\-c]", "-ac");
    assert_class(r"[\]]", "]");
    assert_class(r"[a\]b]", "]ab");
    assert_class(r"[\!]", "!");
    assert_class(r"[\!a]", "!a");
    assert_class(r"[\^a]", "^a");
    assert_class(r"[\\]", r"\");
    assert_class(r"[\!-#]", r##"!"#"##);
    assert_class(r"[\--/]", "-./");
    assert_class(r"[Z-\]]", r"Z[\]");
    assert_class(r"[\]-a]", "]^_`a");
    assert_class(r"[^\ -\]_-~]", "^");
    assert!(glob::Pattern::new(&to_glob_syntax(r"[a\]")).is_err());
}

// A backslash escapes the character after it, except on Windows, where it
// separates path components.
#[cfg(not(windows))]
#[test]
fn escaped_characters_are_literal() {
    assert_eq!(to_glob_syntax(r"\a\*\"), r"a[*]\");
    assert_eq!(expand_braces(r"\{a,b}"), [r"\{a,b}"]);
    assert_eq!(expand_braces(r"{a\,b,c\}}"), [r"a\,b", r"c\}"]);
}

// A leading dot in any component must be matched by a literal dot in the
// pattern, not by a wildcard.
#[test]
fn leading_dots_must_be_spelled_out() {
    let allows = |pattern, path| spells_out_leading_dots(pattern, Path::new(path));

    assert!(allows("**/*.adoc", "a.adoc"));
    assert!(allows("./**/*.adoc", "sub/deep/a.adoc"));
    assert!(allows("**/.hidden.adoc", "sub/.hidden.adoc"));
    assert!(allows("**/.*/*.adoc", "sub/.cache/a.adoc"));
    assert!(allows("../*.adoc", "../a.adoc"));

    assert!(!allows("*.adoc", ".hidden.adoc"));
    assert!(!allows("[.]hidden.adoc", ".hidden.adoc"));
    assert!(!allows("**/*.adoc", ".cache/a.adoc"));
    assert!(!allows("**/*.adoc", "sub/.cache/a.adoc"));
}

// An input that is not a file or a pipe is rejected before anything is
// converted, with the message Asciidoctor gives.
#[test]
fn inputs_that_cannot_be_documents_are_rejected() {
    let dir = std::env::temp_dir();
    let err = resolve_inputs(std::slice::from_ref(&dir)).expect_err("a directory is rejected");
    assert_eq!(
        err.to_string(),
        format!("input path {} is a directory, not a file", dir.display())
    );

    #[cfg(unix)]
    {
        let err = resolve_inputs(&[PathBuf::from("/dev/null")]).expect_err("a device is rejected");
        assert_eq!(
            err.to_string(),
            "input path /dev/null is a characterSpecial, not a file"
        );

        let socket = dir.join(format!("adoc-cli-socket-{}", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind a socket");
        let err = resolve_inputs(std::slice::from_ref(&socket)).expect_err("a socket is rejected");
        assert!(err.to_string().ends_with("is a socket, not a file"));
        let _ = std::fs::remove_file(&socket);

        // A path that runs through a file fails with the system's own message.
        let err = resolve_inputs(&[PathBuf::from("/dev/null/x")]).expect_err("not a directory");
        assert!(err.to_string().starts_with("cannot read /dev/null/x: "));
    }
}

// Among several inputs, a pipe gets a derived output name like any file; only a
// lone pipe defaults to standard output.
#[cfg(unix)]
#[test]
fn only_a_lone_pipe_defaults_to_standard_output() {
    use crate::InputSource;

    let dir = std::env::temp_dir().join(format!("adoc-cli-pipe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create dir");
    let file = dir.join("a.adoc");
    std::fs::write(&file, "= A\n").expect("write file");
    let fifo = dir.join("in.fifo");
    assert!(std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo")
        .success());

    let lone = resolve_inputs(std::slice::from_ref(&fifo)).expect("resolve a pipe");
    let several = resolve_inputs(&[file, fifo.clone()]).expect("resolve a file and a pipe");
    let _ = std::fs::remove_dir_all(&dir);

    assert!(matches!(&lone[..], [InputSource::Pipe(path)] if *path == fifo));
    assert!(matches!(
        &several[..],
        [InputSource::File(_), InputSource::File(_)]
    ));
}
