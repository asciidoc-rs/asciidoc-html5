use crate::tests::{messages::Scratch, sdd::*};

track_file!("ref/asciidoctor/docs/modules/ROOT/pages/errors-and-warnings.adoc");

// Asciidoctor's catalog of messages. Each row whose condition `adoc` reports is
// verified by causing it. The wording here is often not that of Asciidoctor
// 2.0.26 itself, which the page has fallen behind, and `adoc` words some
// messages in its own way (see `docs/modules/ROOT/pages/differences.adoc`), so
// what a test holds `adoc` to is that it reports the condition, at
// Asciidoctor's level.
//
// Non-normative are the rows about what this project does not have: Ruby gems,
// templates, other backends, reading over the network, and the `book` and
// `manpage` doctypes. So is the unknown block macro, which `asciidoc-parser`
// does not report.

non_normative!(
    r#"
= Errors and Warnings

All application messages (i.e., debug, info, warning, error, or fatal) emitted by Asciidoctor are written to the logger.
"#
);

// Without `-v`, only warnings and errors are printed, on standard error.
#[test]
fn levels_shown_by_default() {
    verifies!(
        r#"
By default, only warning, error, and fatal messages are logged.
When using the CLI, the logger routes messages to the console via stderr (i.e., standard error).

"#
    );

    let dir = Scratch::new("ref-levels");
    let source = "<<nope>>\n\n[nope]\nText.\n\n1. a\n3. b\n\ninclude::nope.adoc[]\n";
    let levels = |args: &[&str]| -> Vec<String> {
        dir.messages(args, source)
            .iter()
            .map(|message| message.split(':').next().unwrap_or_default().to_string())
            .collect()
    };

    let mut shown = levels(&[]);
    shown.sort();
    assert_eq!(shown, ["DEBUG", "ERROR", "INFO", "WARNING"]);

    // The last of `-v` and `-q` wins, so this silences the run.
    assert!(levels(&["-q"]).is_empty());

    let input = dir.write("levels.adoc", source);
    let cli = <crate::Cli as clap::Parser>::parse_from(["adoc", &input, "-o", "-"]);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    crate::run_with_streams(
        &cli,
        crate::TEST_STDIN_NOT_A_TERMINAL,
        &mut std::io::empty(),
        &mut stdout,
        &mut stderr,
    )
    .expect("adoc converts");
    let stderr = String::from_utf8(stderr).expect("stderr is UTF-8");
    assert_eq!(stderr.lines().count(), 2, "{stderr}");
    assert!(
        stderr.contains("WARNING: levels.adoc: line 7: "),
        "{stderr}"
    );
    assert!(stderr.contains("ERROR: levels.adoc: line 9: "), "{stderr}");
    assert!(!String::from_utf8_lossy(&stdout).contains("WARNING"));
}

non_normative!(
    r#"
== Notification types

DEBUG::
Debug messages provide insight into what the software is doing and can be useful for tracking down problems or unexpected behavior.
Currently, Asciidoctor does not log any messages at this level.
However, extensions may do so.

<<info,INFO>>::
Info messages do not stop conversion, but they indicate possible problems, and the output may not be what you were expecting.

"#
);

// Warnings and errors do not stop the conversion, and a failure leaves no
// output. `adoc` prints a failure without a level.
#[test]
fn only_failures_stop_the_conversion() {
    verifies!(
        r#"
<<warning,WARN>> (WARNING)::
Warnings do not stop conversion, but they indicate likely problems, and the output probably won't be what you were expecting.
In the CLI output, Asciidoctor labels these messages as `WARNING` rather than `WARN`.

<<error,ERROR>>::
Errors do not stop conversion, but the output document will almost certainly be wrong.

<<fatal,FATAL>> (FAILED)::
Failures are fatal; no output document will be produced.
"#
    );

    let dir = Scratch::new("ref-conversion");
    for (source, expected) in [
        ("1. a\n3. b\n", "WARNING: <stdin>: line 2: "),
        ("a\n\ninclude::nope.adoc[]\n", "ERROR: <stdin>: line 3: "),
    ] {
        dir.assert_message(&[], source, expected);
        std::fs::remove_file(dir.path("output.html")).expect("there is output");
    }

    dir.assert_message(&["-b", "docbook5"], "a\n", "unsupported backend 'docbook5'");
    assert!(!std::path::Path::new(&dir.path("output.html")).exists());
}

non_normative!(
    r#"
If the `--trace` CLI option is specified, the message may be accompanied by a stacktrace.
In the CLI output, Asciidoctor labels these messages as `FAILED` rather than `FATAL`.

The messages listed in the following sections may contain some of the following representative placeholders:

<docname>::
Represents the basename of the source file being processed (e.g., `sample.adoc`).

<file>::
Represents a path to the input file or other referenced file.

<uri>::
Represents a URI (i.e., URL) being referenced.

<x> or <y>::
Placeholders for other contextual information in the message.

[#debug]
== Debug messages

[cols=2*]
|===
|Message |Troubleshooting

"#
);

#[test]
fn unknown_block_style() {
    verifies!(
        r#"
|unknown style for <y> block: <x>
|The processor could not find an extension registered for the <y> block with the custom style <x>.
It's not required to register an extension for a custom block, so this message is merely informational.
If the extension is not registered, the processor will fall back to the default semantics of the block.
The block will be rendered as though the custom style is not present.

"#
    );

    let dir = Scratch::new("ref-block-style");
    dir.assert_message(
        &[],
        "[nope]\n----\na\n----\n",
        "DEBUG: <stdin>: line 2: unknown style for listing block: nope",
    );
}

#[test]
fn unknown_block_macro() {
    verifies!(
        r#"
|unknown name for block macro: <x>
|The processor could not find an extension registered for the block macro named <x>.
It's not required to register an extension for a custom block macro, so this message is merely informational.
If the extension is not registered, the processor will leave the block macro unprocessed (treat it as paragraph text).

"#
    );

    let dir = Scratch::new("ref-block-macro");
    dir.assert_message(
        &[],
        "nope::a[]\n",
        "DEBUG: <stdin>: line 1: unknown name for block macro: nope",
    );
}

#[test]
fn unknown_paragraph_style() {
    verifies!(
        r#"
|unknown style for paragraph: <x>
|The processor could not find an extension registered for the paragraph with the custom style <x>.
It's not required to register an extension for a custom paragraph, so this message is merely informational.
If the extension is not registered, the processor will fall back to the default semantics of the paragraph.
The paragraph will be rendered as though the custom style is not present.
|===

"#
    );

    let dir = Scratch::new("ref-paragraph-style");
    dir.assert_message(
        &[],
        "[nope]\nText.\n",
        "DEBUG: <stdin>: line 2: unknown style for paragraph block: nope",
    );
}

non_normative!(
    r#"
[#info]
== Info messages

[cols=2*]
|===
|Message |Troubleshooting

"#
);

#[test]
fn possible_invalid_reference() {
    verifies!(
        r#"
|possible invalid reference: <x>
|The processor could not validate the internal reference named <x>.
This message doesn't definitively indicate a missing reference.
Rather, it indicates the reference (i.e., anchor) is not in a location where the reference can be validated.
|===

"#
    );

    let dir = Scratch::new("ref-reference");
    dir.assert_message(
        &[],
        "<<nope>>\n",
        "INFO: <stdin>: line 1: possible invalid reference: nope",
    );
}

non_normative!(
    r#"
[#warning]
== Warning messages

[cols=2*]
|===
|Message |Troubleshooting

|abstract block cannot be used in a document without a title when doctype is book. Excluding block content.
|Invalid book document structure.

"#
);

#[test]
fn remote_file() {
    verifies!(
        r#"
|cannot retrieve contents of <x> at URI: <uri> (allow-uri-read attribute not enabled)
|Reading from a URI is only allowed if the allow-uri-read attribute is set from the CLI or API.

"#
    );

    let dir = Scratch::new("ref-remote");
    dir.assert_message(
        &[],
        "image::https://example.com/a.svg[opts=inline]\n",
        "WARNING: cannot retrieve contents of SVG at URI: https://example.com/a.svg \
         (allow-uri-read attribute not enabled)",
    );
}

non_normative!(
    r#"
|could not retrieve contents of <x> at URI: <uri>
|Web address not found.

|could not retrieve image data from URI: <uri>
|Web address not found.
Only occurs with `allow-uri-read` and `data-uri`.
Check the URI.

"#
);

// Asciidoctor 2.0.26 gives the first of these the level `INFO`, not the
// `WARNING` that the page has it under.
#[test]
fn missing_attribute_and_stylesheet() {
    verifies!(
        r#"
|dropping line containing reference to missing attribute: <x>
|An attribute cannot be resolved and the `attribute-missing` attribute is set to `drop-line`.

|file does not exist or cannot be read: <file>
|You specified a stylesheet (`-a stylesheet=<file>`) but <file> does not exist or is not readable.

"#
    );

    let dir = Scratch::new("ref-missing");
    dir.assert_message(
        &["-a", "attribute-missing=drop-line"],
        "{nope}\n",
        "INFO: <stdin>: line 1: dropping line containing reference to missing attribute: nope",
    );
    dir.assert_message(
        &["-a", "stylesheet=nope.css"],
        "a\n",
        &format!(
            "WARNING: <stdin>: stylesheet does not exist or cannot be read: {}",
            dir.path("nope.css")
        ),
    );
}

non_normative!(
    r#"
|gem 'concurrent-ruby' is not installed. This gem is recommended when registering custom converters.
|You have registered a custom converter, and you have not installed the concurrent-ruby gem.

|gem 'concurrent-ruby' is not installed. This gem is recommended when using custom backend templates.
|You are using custom templates (`-T <template_dir>`), but you have not installed the concurrent-ruby gem.

"#
);

#[test]
fn missing_image() {
    verifies!(
        r#"
|image to embed not found or not readable: <file>
|You used `:data-uri:` but the file could not be found.

"#
    );

    let dir = Scratch::new("ref-image");
    dir.assert_message(
        &["-a", "data-uri"],
        "image::nope.png[]\n",
        &format!(
            "WARNING: image to embed not found or not readable: {}",
            dir.path("nope.png")
        ),
    );
}

// A file without read permission can't be set up here in a way that holds on
// Windows, or for a superuser.
non_normative!(
    r#"
|include file not readable: <file>
|You do not have permission to access the file.

"#
);

#[test]
fn input_path_is_not_a_file() {
    verifies!(
        r#"
|input path <file> is a <x>, not a file
|The path is not a file (perhaps it is a socket or a block device).

"#
    );

    let dir = Scratch::new("ref-input-path");
    let path = dir.path("");
    dir.assert_message(
        &[&path],
        "",
        &format!("input path {path} is a directory, not a file"),
    );
}

non_normative!(
    r#"
|optional gem 'asciimath' is not installed. Functionality disabled.
|asciimath is a required library when converting AsciiMath expressions in AsciiDoc to DocBook.

|optional gem 'rouge' is not installed. Functionality disabled.
|Rouge is used for source code highlighting when `source-highlighter` is set to `rouge`.

"#
);

#[test]
fn skipped_attribute_reference() {
    verifies!(
        r#"
|skipping reference to missing attribute: <x>
|An attribute cannot be resolved and the `attribute-missing` attribute is set to `skip`.

"#
    );

    let dir = Scratch::new("ref-skip");
    dir.assert_message(
        &["-a", "attribute-missing=warn"],
        "{nope}\n",
        "WARNING: <stdin>: line 1: skipping reference to missing attribute: nope",
    );
}

// Only Asciidoctor's DocBook converter reports a table without a body row.
non_normative!(
    r#"
|tables must have at least one body row
|

"#
);

#[test]
fn includes_ids_and_callouts() {
    verifies!(
        r#"
|tag '<x>' not found in include file: <file>
|You tried to include by tagged region, but the included document does not have that tag.

|<docname>: id assigned to <type> already in use: <id>
|<id> is a duplicate ID, meaning it has already been assigned to a node of <type> (e.g., section, block, anchor).
If you don't see the problem in <docname>, check that the duplicate ID isn't coming from a file which is being included.

|<docname> callout list item index: expected <x> got <y>
|Callouts are expected to be in numerical order, just like any ordered list.

"#
    );

    let dir = Scratch::new("ref-ids");
    dir.write("part.txt", "a\n");
    for (source, expected) in [
        (
            "include::part.txt[tag=nope]\n",
            "WARNING: <stdin>: line 1: tag 'nope' not found in include file",
        ),
        (
            "[#a]\nOne.\n\n[#a]\nTwo.\n",
            "WARNING: <stdin>: line 4: duplicate ID: \"a\" is already registered",
        ),
        (
            "[#a]\nOne.\n\n[#a]\n== Two\n",
            "WARNING: <stdin>: line 4: duplicate ID: \"a\" is already registered",
        ),
        (
            "[[a]]One [[a]]two.\n",
            "WARNING: <stdin>: line 1: duplicate ID: \"a\" is already registered",
        ),
        (
            "----\na <1>\nb <2>\n----\n<1> a\n<3> b\n",
            "WARNING: <stdin>: line 6: callout list item index: expected 2, got 3",
        ),
    ] {
        dir.assert_message(&[], source, expected);
    }
}

non_normative!(
    r#"
|<docname> include <x> not readable: <y>
|If <y> is a file, do you have read permissions for it?
If it is a URI and `-a allow-uri-read` is set, does it exist?

"#
);

// Asciidoctor gives a missing include file the level `ERROR`, not the `WARNING`
// that the page has it under.
#[test]
fn block_attributes_and_lists() {
    verifies!(
        r#"
|<docname> include file not found: <file>
|Probably a typo or missing file.
If not, make sure you understand the search process.

|<docname> invalid empty <x> detected in style attribute
|The first positional attribute in the block attributes could not be parsed.

|<docname> invalid style for <x> block: <y>
|You have added a custom style to a block, but you haven't registered a custom block extension to handle it.

|<docname> invalid style for paragraph: <x>
|You have a line `[<name-of-style>]` before a paragraph, but `name-of-style` isn't a recognized built-in style.

|<docname> list item index: expected <x>, got <y>
|You gave explicit numbers on an ordered list, but they were not sequential.
Asciidoctor renumbers them for you, and gives this warning.

|<docname> multiple ids detected in style attribute
|Multiple IDs cannot be specified in the block style (e.g., `[#cat#dog]`).

|<docname> no callouts refer to list item <x>
|The callout is missing or not recognized.
In source listings, is the callout the last thing on the line?

|<docname> section title out of sequence
|Invalid document structure.
Check section levels.
|===

"#
    );

    let dir = Scratch::new("ref-blocks");
    for (source, expected) in [
        (
            "include::nope.adoc[]\n",
            "ERROR: <stdin>: line 1: include file not found: nope.adoc",
        ),
        (
            "[quote#]\na\n",
            "WARNING: <stdin>: line 1: a shorthand element attribute marker",
        ),
        (
            "[nope]\n====\na\n====\n",
            "DEBUG: <stdin>: line 2: unknown style for example block: nope",
        ),
        (
            "[nope]\na\n",
            "DEBUG: <stdin>: line 2: unknown style for paragraph block: nope",
        ),
        (
            "1. a\n3. b\n",
            "WARNING: <stdin>: line 2: list item index: expected 2, got 3",
        ),
        (
            "[#cat#dog]\na\n",
            "WARNING: <stdin>: line 1: multiple IDs were found",
        ),
        (
            "----\na\n----\n<1> a\n",
            "WARNING: <stdin>: line 4: no callout found for <1>",
        ),
        (
            "== A\n\n==== B\n",
            "WARNING: <stdin>: line 3: section heading level skipped",
        ),
    ] {
        dir.assert_message(&[], source, expected);
    }
}

non_normative!(
    r#"
[#error]
== Error messages

[cols=2*]
|===
|Message |Troubleshooting

"#
);

// The message about the base directory is a warning in Asciidoctor 2.0.26.
#[test]
fn input_and_include_paths() {
    verifies!(
        r#"
|input file <file> missing or cannot be read
|Check that the file exists and that the filename is not misspelled.

|include file has illegal reference to ancestor of jail; recovering automatically
|The safe mode is restricting access to an include file outside of the base directory.

|input file and output file cannot be the same: <file>
|Choose a different output directory or filename.

"#
    );

    let dir = Scratch::new("ref-paths");
    let missing = dir.path("nope.adoc");
    dir.assert_message(&[&missing], "", &format!("input file {missing} is missing"));

    dir.assert_message(
        &["-S", "safe"],
        "include::../../nope.adoc[]\n",
        "WARNING: include file has illegal reference to ancestor of jail; recovering automatically",
    );

    let same = dir.write("same.adoc", "a\n");
    dir.assert_message(
        &["-o", &same, &same],
        "",
        &format!("input file and output file cannot be the same: {same}"),
    );
}

non_normative!(
    r#"
|partintro block can only be used when doctype is book and it\'s a child of a part section. Excluding block content.
|Invalid book document structure.

"#
);

#[test]
fn unmatched_endif_and_extra_cell() {
    verifies!(
        r#"
|unmatched macro: endif::<x>[]
|`endif::[]` with no unclosed preceding `ifdef::<x>[]`.

|<docname> dropping cell because it exceeds specified number of columns
// The extra cells are dropped, but this message is not produced ???
|

"#
    );

    let dir = Scratch::new("ref-endif");
    dir.assert_message(
        &[],
        "endif::a[]\n",
        "ERROR: <stdin>: line 1: unmatched preprocessor directive: endif::a[]",
    );
    dir.assert_message(
        &[],
        "[cols=2*]\n|===\n|a 2+|b\n|===\n",
        "ERROR: <stdin>: line 3: dropping table cell because it exceeds the specified number",
    );
}

non_normative!(
    r#"
|<docname> illegal block content outside of partintro block
|Invalid book document structure.

|<docname> invalid part, must have at least one section (e.g., chapter, appendix, etc.)
|Invalid book document structure.

|<docname> malformed manpage title
|Document does not conform to the structure required by the declared manpage doctype.

|<docname> malformed name section body
|Document does not conform to the structure required by the declared manpage doctype.

"#
);

#[test]
fn include_depth_and_mismatched_endif() {
    verifies!(
        r#"
|<docname> maximum include depth of 64 exceeded
|Does your file include itself, directly or indirectly?

|<docname> mismatched macro: endif::<x>[], expected endif::<y>[]
|ifdef/endif blocks must be strictly nested.

"#
    );

    // `adoc` stops a file that includes itself before the depth matters, so
    // this uses a chain of files.
    let dir = Scratch::new("ref-depth");
    for level in 1..=65 {
        dir.write(
            &format!("{level}.adoc"),
            format!("include::{}.adoc[]\n", level + 1),
        );
    }
    dir.assert_message(
        &[],
        "include::1.adoc[]\n",
        "ERROR: 64.adoc: line 1: maximum include depth of 64 exceeded",
    );

    dir.assert_message(
        &["-a", "a"],
        "ifdef::a[]\nendif::b[]\nendif::a[]\n",
        "ERROR: <stdin>: line 2: mismatched preprocessor directive: endif::b[]",
    );
}

non_normative!(
    r#"
|<docname> name section expected
|Document does not conform to the structure required by the declared manpage doctype.

|<docname> name section title must be at level 1
|Document does not conform to the structure required by the declared manpage doctype.

"#
);

#[test]
fn level_0_section_and_leading_separator() {
    verifies!(
        r#"
|<docname> only book doctypes can contain level 0 sections
|Illegal use of a level-0 section when doctype is not book.

|<docname> table missing leading separator, recovering automatically
|Check for missing cell separator characters at the start of the line.
|===

"#
    );

    let dir = Scratch::new("ref-level-0");
    dir.assert_message(
        &[],
        "= A\n\n= B\n",
        "ERROR: <stdin>: line 3: level 0 section headings not supported",
    );
    dir.assert_message(
        &[],
        "|===\na |b\n|===\n",
        "ERROR: <stdin>: line 2: table is missing a leading separator; recovering automatically",
    );
}

non_normative!(
    r#"
[#fatal]
== Fatal messages

[cols=2*]
|===
|Message |Troubleshooting

"#
);

#[test]
fn unknown_backend() {
    verifies!(
        r#"
|missing converter for backend '<x>'. Processing aborted.
|You used -b with an invalid or missing backend.

"#
    );

    let dir = Scratch::new("ref-backend");
    dir.assert_message(&["-b", "nope"], "a\n", "unsupported backend 'nope'");
}

non_normative!(
    r#"
//|Failed to load AsciiDoc document - undefined method `convert' for nil:NilClass
//|

|'tilt' could not be loaded
|You must have the tilt gem installed (`gem install tilt`) to use custom templates.
|===

////
API only

|ERROR
|IOError, %(target directory does not exist: #{to_dir})
|API, the mkdirs option is not set, and the target directory does not already exist.
////
"#
);
