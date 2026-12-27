use clap::CommandFactory as _;

use crate::{
    man_page::{listed_options, option_names, render, value_name},
    requests_help_topic,
    tests::sdd::*,
    Cli,
};

track_file!("docs/modules/cli/pages/man1/adoc.adoc");

// This crate's counterpart of Asciidoctor's `asciidoctor(1)` page. It has the
// list of options in short form; the manual page itself has the full
// descriptions, and `adoc` prints it.

non_normative!(
    r#"
= adoc(1)
:navtitle: adoc(1)
:description: The options of the adoc command, and how to view and install its manual page.

[NOTE]
====
The prose on this page is non-normative documentation. The list of options and the
`adoc` invocations are normative: they are verified against the implementation, so
the documented behavior is guaranteed.
====

== Name

adoc - Convert an AsciiDoc document to HTML5

== Synopsis

`adoc` [_OPTION_]... [_FILE_]...

With no _FILE_, or when _FILE_ is `-`, `adoc` reads standard input.

[#options]
== Options

"#
);

/// The list of options that the page should have, made from the options that
/// clap accepts.
fn option_list() -> String {
    let mut command = Cli::command();
    command.build();

    listed_options(&command)
        .map(|option| {
            let names: Vec<String> = option_names(option)
                .iter()
                .map(|name| format!("`{name}`"))
                .collect();
            let value = match value_name(option) {
                name if name.is_empty() => name,
                name => format!(" _{name}_"),
            };
            let help = option.get_help().expect("an option has a description");
            format!("{}{value}::\n{help}\n\n", names.join(", "))
        })
        .collect()
}

// If this fails after a change to the options, replace the list in the page,
// and its copy here, with the expected one that the failure prints.
#[test]
fn lists_every_option() {
    verifies!(
        r#"
`-o`, `--out-file`, `--output` _FILE_::
Write HTML to this file (`-` for stdout; default: derived from input)

`-D`, `--destination-dir` _DIR_::
Write output to this directory (default: the input file's directory)

`-R`, `--source-dir` _DIR_::
Source root for recreating input subdirectories under `-D`

`-a`, `--attribute` _NAME[=VALUE]_::
Set a document attribute (`name`, `name=value`, or `name!` to unset)

`-B`, `--base-dir` _DIR_::
Base directory for the document and its resources (default: input's dir)

`-S`, `--safe-mode` _SAFE_MODE_::
Set the safe mode: unsafe, safe, server, or secure (default: unsafe)

`--safe`::
Set the safe mode to safe (compatibility shorthand for --safe-mode=safe)

`-b`, `--backend` _BACKEND_::
Select the output backend; only `html5` is supported (default: html5)

`-d`, `--doctype` _DOCTYPE_::
Select the document type; only `article` is supported (default: article)

`-n`, `--section-numbers`::
Auto-number section titles (sets the `sectnums` attribute)

`-e`, `-s`, `--embedded`, `--no-header-footer`::
Produce embedded (body-only) output instead of a standalone document

`-q`, `--quiet`::
Silence log messages, including warnings (default: off)

`-v`, `--verbose`::
Show verbose (info- and debug-level) log messages too (default: off)

`-w`, `--warnings`::
Accepted for compatibility with Asciidoctor's -w; has no effect

`--trace`::
Accepted for compatibility with Asciidoctor's --trace; has no effect

`-t`, `--timings`::
Print a timing report (read, parse, convert) to stderr after converting

`--failure-level` _LEVEL_::
Minimum level that yields a non-zero exit: INFO, WARN, ERROR, or FATAL

`-h`, `--help`::
Print help (see more with '--help')

`-V`, `--version`::
Print version

"#
    );

    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/modules/cli/pages/man1/adoc.adoc"
    );

    // Git can check the file out with Windows line endings.
    let page = std::fs::read_to_string(path)
        .expect("read the page")
        .replace("\r\n", "\n");
    let start = page.find("== Options\n\n").expect("the Options section");
    let (_, rest) = page.split_at(start + "== Options\n\n".len());
    let (list, _) = rest.split_once("== View").expect("the next section");

    let expected = option_list();
    assert!(list == expected, "expected this list:\n\n{expected}");
}

#[test]
fn prints_the_manual_page() {
    verifies!(
        r#"
== View the manual page

The manual page has the full description of each option, with examples, the
environment variables and the exit status. To print it in the format that the `man`
command reads, pass the `manpage` topic to the `--help` option. You can pipe it to
`man` to view it:

 $ adoc --help manpage | man -l -

The page is made from the same definitions as the output of `adoc --help`, so it always
matches the version of `adoc` that prints it.

"#
    );

    let args = ["adoc", "--help", "manpage"].map(std::ffi::OsString::from);
    assert!(requests_help_topic(&args, "manpage"));

    let page = render(Cli::command());
    for section in ["OPTIONS", "EXAMPLES", "ENVIRONMENT", "EXIT STATUS"] {
        assert!(page.contains(&format!("\n.SH {section}\n")), "{section}");
    }
}

// Where `man` looks for pages depends on the system.
non_normative!(
    r#"
[#install]
== Install the manual page

Cargo installs only the command. To make `man adoc` work, save the page in a
directory that `man` searches. On most systems, that includes the `share/man` directory
next to the `bin` directory of a command on your PATH:

 $ mkdir -p ~/.cargo/share/man/man1
 $ adoc --help manpage > ~/.cargo/share/man/man1/adoc.1

Do this again after you update `adoc`. If `man` does not find the page, add
[.path]_~/.cargo/share/man_ to the `MANPATH` environment variable.

[NOTE]
.Known limitations
====
`adoc` can print its own manual page, but it cannot convert an AsciiDoc document to one:
the `manpage` backend and doctype of Asciidoctor are not supported.
====
"#
);
