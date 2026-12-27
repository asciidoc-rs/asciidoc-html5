//! `adoc` — a command-line AsciiDoc to HTML5 converter.
//!
//! Reads AsciiDoc from one or more files (or standard input) and writes the
//! rendered HTML5 to a file or to standard output. Given a file and no
//! `-o`/`--out-file`, the output file name is derived from the input by
//! swapping its extension for `.html`, matching `asciidoctor document.adoc`
//! producing `document.html`. Several files can be converted in a single
//! invocation, each to its own derived output, and a quoted glob pattern
//! (`'*.adoc'`) is expanded by `adoc` itself the way `asciidoctor` does, so it
//! works the same on every platform.

// No input may make the command panic. The library denies the same lints. The
// unit tests are exempt, because a panic there is a failed test.
#![cfg_attr(
    not(test),
    deny(
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::string_slice,
        clippy::unwrap_used
    )
)]

mod input_pattern;
mod man_page;

use std::{
    ffi::OsString,
    fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use asciidoc_html5::{
    Asset, AssetWriter, DirAssetWriter, Document, Options, ReferenceTime, RenderFileKind,
    RenderWarning, SafeMode,
};
use asciidoc_parser::{
    document::Attribute,
    parser::SourceLine,
    warnings::{Warning, WarningKind, WarningSeverity},
    HasSpan, Span,
};
use clap::{
    builder::{OsStringValueParser, TypedValueParser},
    ArgMatches, Args, CommandFactory, FromArgMatches, Parser,
};
use jiff::{tz::TimeZone, Timestamp};

/// Convert an AsciiDoc document to HTML5.
#[derive(Debug, Parser)]
#[command(
    name = "adoc",
    version,
    args_override_self = true,
    infer_long_args = true,
    about = "Convert an AsciiDoc document to HTML5.",
    long_about = "Convert an AsciiDoc document to a standalone HTML5 document.\n\n\
adoc reads AsciiDoc from a file or from standard input, renders it with the \
asciidoc-html5 library, and writes the resulting HTML5 to a file or to standard \
output. Given a file and no -o option, adoc derives the output file name from \
the input, replacing its extension with .html, so `adoc document.adoc` writes \
document.html. The output aims to be compatible with Asciidoctor's default html5 \
backend.",
    after_help = "Pass `--help manpage` for the manual page, or `--help syntax` for an AsciiDoc \
syntax crib sheet. \
Use -h for a short summary or --help for the full description.",
    // `man_page` turns this text into sections, so keep to the layout that it
    // describes.
    after_long_help = "\
A long option can be shortened to any unambiguous prefix. When an option is \
repeated, or given with its opposite, the last one wins; only -a accumulates.\n\n\
Examples:\n  \
adoc document.adoc              Convert a file; write the HTML to document.html\n  \
adoc a.adoc b.adoc              Convert several files, each to its own .html\n  \
adoc '*.adoc'                   Convert every .adoc file in the directory\n  \
adoc document.adoc -o out.html  Convert a file; write the HTML to out.html\n  \
adoc document.adoc -D build     Convert a file; write the HTML to build/document.html\n  \
adoc document.adoc -o -         Convert a file; write the HTML to stdout\n  \
cat document.adoc | adoc        Convert AsciiDoc from stdin; write to stdout\n  \
cat document.adoc | adoc -e     Convert stdin; write just the body (embedded)\n  \
adoc --help syntax              Print an AsciiDoc syntax crib sheet (itself AsciiDoc)\n  \
adoc --help syntax | adoc -o -  Render that crib sheet to HTML5 on stdout\n  \
adoc --help manpage | man -l -  Show the manual page\n\n\
Environment:\n  \
SOURCE_DATE_EPOCH  Seconds since the Unix epoch (UTC), used in place of the\n                     \
current time and of each input's modification time, for\n                     \
reproducible output\n\n\
Exit status:\n  \
0  Success\n  \
1  An option is unknown or its value is not supported, an input cannot be\n     \
read, an output cannot be written, SOURCE_DATE_EPOCH is not an integer, a\n     \
diagnostic reaches --failure-level, or there is nothing to convert (no\n     \
FILE, and standard input is a terminal)"
)]
struct Cli {
    // This comes first because it reads the matches that the fields below take
    // their values from.
    #[command(flatten)]
    order: OptionOrder,

    /// AsciiDoc input files or glob patterns (omit or use `-` to read stdin)
    #[arg(
        value_name = "FILE",
        long_help = "Paths to the AsciiDoc documents to convert.\n\n\
Pass several files to convert each in turn, writing each to its own output \
(derived, or the single -o target). An argument that names no existing file is \
treated as a glob pattern and expanded by adoc itself — the same portable, \
Ruby-style matching asciidoctor performs — so `'*.adoc'` converts every .adoc \
file in the directory and `'**/*.adoc'` recurses into subdirectories at any \
depth. Wildcards skip names that start with a dot unless the pattern spells out \
the dot, `{a,b}` matches either alternative, and `[^a]` negates a class. A \
pattern skips any directory it matches. Quote the pattern so the shell passes it \
through rather than expanding it first.\n\n\
Every input is checked before the first one is converted, so a missing file \
converts nothing. If an output cannot be written, adoc stops there and keeps the \
outputs it has already written.\n\n\
When omitted, or given as a single dash (`-`), adoc reads the document from \
standard input instead, so it can sit at the end of a pipeline. If nothing is \
given and standard input is a terminal, adoc prints a usage summary and exits \
with status 1 (or, with -v, prints its version)."
    )]
    inputs: Vec<PathBuf>,

    /// Write HTML to this file (`-` for stdout; default: derived from input)
    #[arg(
        short = 'o',
        long = "out-file",
        visible_alias = "output",
        value_name = "FILE",
        long_help = "Path of the file to write the rendered HTML5 to.\n\n\
When omitted, adoc derives the output file name from the input file by replacing \
its extension with .html and writing alongside it. Pass a single dash (`-`) to \
write to standard output instead. When the input is read from standard input, \
there is no name to derive from, so adoc writes to standard output. It does the \
same when the only input is a named pipe or a process substitution. An \
outfilesuffix attribute, set with -a or in the document's header, replaces \
.html.\n\n\
A relative path is resolved against the current directory (or the -D destination \
directory, when one is given), not against the input file's directory."
    )]
    output: Option<PathBuf>,

    /// Write output to this directory (default: the input file's directory)
    #[arg(
        short = 'D',
        long = "destination-dir",
        value_name = "DIR",
        value_parser = directory_value_parser(),
        long_help = "Set the output directory, the way Asciidoctor's -D option does.\n\n\
Write the rendered HTML5 (and any companion files, such as a linked stylesheet) \
into this directory instead of alongside the input file. The output file keeps \
its derived name unless -o names one; a relative -o path is resolved inside this \
directory, while an absolute -o path is used unchanged. The directory is created \
if it does not exist.\n\n\
When omitted, output goes to the input file's directory, or to the location -o \
names."
    )]
    destination_dir: Option<PathBuf>,

    /// Source root for recreating input subdirectories under `-D`
    #[arg(
        short = 'R',
        long = "source-dir",
        value_name = "DIR",
        value_parser = directory_value_parser(),
        long_help = "Set the source root directory, the way Asciidoctor's -R option does.\n\n\
Names a directory that the input files live under, so that -D recreates each \
input's subdirectory structure inside the destination directory. With both set, \
converting `src/sub/index.adoc` under `-R src -D out` writes `out/sub/index.html` \
rather than flattening it to `out/index.html`. Only inputs actually located \
below the source directory are relocated this way; an input elsewhere keeps the \
plain -D behavior.\n\n\
Has no effect without -D (there is no destination directory to build the tree \
under), and none on a document read from standard input (there is no input path \
to take a subdirectory from)."
    )]
    source_dir: Option<PathBuf>,

    /// Set a document attribute (`name`, `name=value`, or `name!` to unset)
    #[arg(
        short = 'a',
        long = "attribute",
        value_name = "NAME[=VALUE]",
        long_help = "Set a document attribute from outside the document, the way \
Asciidoctor's -a option does.\n\n\
Give `name` to set an attribute, `name=value` to set it to a value, or `name!` \
(equivalently `!name`) to unset it. By default the value supplied here overrides any assignment of the \
same name inside the document. End the name or the value with `@` (`name@=value` or \
`name=value@`) to make it a soft default instead, which a document assignment of \
the same name overrides.\n\n\
Repeat -a to set several attributes. Spaces at the end are dropped, and an empty \
value (`-a ''`) is ignored. The `backend` and `doctype` attributes accept only the \
values that -b and -d do."
    )]
    attribute: Vec<String>,

    /// Base directory for the document and its resources (default: input's dir)
    #[arg(
        short = 'B',
        long = "base-dir",
        value_name = "DIR",
        value_parser = directory_value_parser(),
        long_help = "Set the base directory, the way Asciidoctor's -B option does.\n\n\
The base directory is where filesystem-relative resources are resolved from: \
`include::` targets, a custom stylesheet, docinfo files, inline SVGs, and data-URI \
images. An `include::` target in the input file resolves against the base directory \
even if the file is in another directory; a target in an included file resolves \
against that file's directory. Under the `safe` and `server` safe modes reads may \
not climb above the base directory (a target that tries is recovered back \
inside). Under `unsafe` there is no such restriction; under `secure` includes \
become links and are never read.\n\n\
When omitted, the base directory is the directory containing the input file, or \
the current directory when the document is read from standard input."
    )]
    base_dir: Option<PathBuf>,

    /// Set the safe mode: unsafe, safe, server, or secure (default: unsafe)
    #[arg(
        short = 'S',
        long = "safe-mode",
        value_name = "SAFE_MODE",
        long_help = "Set the safe mode level, the way Asciidoctor's -S option does.\n\n\
The safe mode controls how far a document may reach outside itself, and (as in \
Asciidoctor) whether the default stylesheet is embedded or linked. Accepts \
`unsafe`, `safe`, `server`, or `secure` (case-insensitive).\n\n\
When omitted, adoc runs in `unsafe` mode — the Asciidoctor CLI default — which \
embeds the default stylesheet. The `secure` mode links it instead. See also \
--safe."
    )]
    safe_mode: Option<String>,

    /// Set the safe mode to safe (compatibility shorthand for --safe-mode=safe)
    #[arg(
        long = "safe",
        overrides_with = "safe_mode",
        long_help = "Set the safe mode level to `safe`.\n\n\
Provided for compatibility with the Python AsciiDoc `safe` command, and \
equivalent to --safe-mode=safe. If both this and --safe-mode are given, the last \
one wins."
    )]
    safe: bool,

    /// Select the output backend; only `html5` is supported (default: html5)
    #[arg(
        short = 'b',
        long = "backend",
        value_name = "BACKEND",
        long_help = "Select the output backend, the way Asciidoctor's -b option does.\n\n\
adoc produces only the HTML5 backend, so the sole accepted value is `html5` \
(case-insensitive) or its alias `html`, which — like omitting the option — is a \
no-op accepted for command-line compatibility, so an existing `asciidoctor -b html5 …` invocation \
runs unchanged.\n\n\
Any other backend Asciidoctor documents (`xhtml5`, `docbook5`, `manpage`, and \
the like) is not implemented here, so it is rejected with a non-zero exit rather \
than being silently ignored."
    )]
    backend: Option<String>,

    /// Select the document type; only `article` is supported (default: article)
    #[arg(
        short = 'd',
        long = "doctype",
        value_name = "DOCTYPE",
        long_help = "Select the document type, the way Asciidoctor's -d option does.\n\n\
adoc models only the `article` doctype, so the sole accepted value is `article` \
(case-insensitive), which — like omitting the option — is a no-op accepted for \
command-line compatibility, so an existing `asciidoctor -d article …` invocation \
runs unchanged.\n\n\
The other doctypes Asciidoctor defines (`book`, `manpage`, and `inline`) are not \
implemented here, so each is rejected with a non-zero exit rather than being \
silently ignored."
    )]
    doctype: Option<String>,

    /// Auto-number section titles (sets the `sectnums` attribute)
    #[arg(
        short = 'n',
        long = "section-numbers",
        long_help = "Auto-number section titles, the way Asciidoctor's -n option does.\n\n\
Equivalent to setting the `sectnums` document attribute (`-a sectnums`): each \
section heading is prefixed with its dotted section number (`1.`, `1.1.`, …), \
nesting down to the `sectnumlevels` depth (3 by default). Numbering is off \
unless this flag, or the attribute, turns it on.\n\n\
If -a also names `sectnums`, whichever option comes last wins: `-n -a sectnums!` \
leaves the headings unnumbered."
    )]
    section_numbers: bool,

    /// Produce embedded (body-only) output instead of a standalone document
    #[arg(
        short = 'e',
        visible_short_alias = 's',
        long = "embedded",
        visible_alias = "no-header-footer",
        long_help = "Produce embedded output, the way Asciidoctor's -e option does.\n\n\
By default adoc writes a standalone HTML5 document — the full \
<!DOCTYPE>/<head>/<body> shell around the header, content, and footer. With -e \
it writes just the converted body, with no document shell, stylesheet, or \
header/footer frame, suitable for dropping into a surrounding template.\n\n\
Asciidoctor's original spelling, -s/--no-header-footer (which -e/--embedded \
superseded), is accepted as an alias, so `asciidoctor -s` and \
`asciidoctor --no-header-footer` invocations run unchanged. Note that -s is \
distinct from -S/--safe-mode.\n\n\
Embedded output omits the doctitle by default; add `-a showtitle` to include it \
as a leading <h1>."
    )]
    embedded: bool,

    /// Silence log messages, including warnings (default: off)
    #[arg(
        short = 'q',
        long = "quiet",
        overrides_with = "verbose",
        long_help = "Silence log messages, the way Asciidoctor's -q option does.\n\n\
By default adoc prints warnings about the document, and about files that it \
cannot read, to standard error. With -q it prints nothing, whatever the document \
contains. A --failure-level threshold is still evaluated against the (now unprinted) diagnostics, so `-q \
--failure-level=WARN` can still exit non-zero on a warning without emitting any \
text.\n\n\
If both this and -v/--verbose are given, the last one wins."
    )]
    quiet: bool,

    /// Show verbose (info- and debug-level) log messages too (default: off)
    #[arg(
        short = 'v',
        long = "verbose",
        long_help = "Show verbose log messages, the way Asciidoctor's -v option does.\n\n\
By default adoc reports only warnings and errors. With -v it also reports the \
lower, info- and debug-level diagnostics — for example a cross reference whose \
target is not defined, or a block style adoc does not know — which are otherwise \
suppressed as likely false positives.\n\n\
If both this and -q/--quiet are given, the last one wins. With no FILE, and \
standard input at a terminal, -v prints the version, as asciidoctor -v does."
    )]
    verbose: bool,

    /// Accepted for compatibility with Asciidoctor's -w; has no effect
    #[arg(
        short = 'w',
        long = "warnings",
        long_help = "Accepted for compatibility with Asciidoctor's -w/--warnings option.\n\n\
In Asciidoctor -w turns on the Ruby interpreter's script warnings, a concern \
with no analog in this native binary, so adoc accepts the flag and does \
nothing with it. Warnings are printed by default regardless (silence \
them with -q); this flag does not govern them."
    )]
    warnings: bool,

    /// Accepted for compatibility with Asciidoctor's --trace; has no effect
    #[arg(
        long = "trace",
        long_help = "Accepted for compatibility with Asciidoctor's --trace option.\n\n\
In Asciidoctor --trace adds a Ruby backtrace to an error, which has no analog in \
this native binary, so adoc accepts the flag and does nothing with it."
    )]
    #[allow(dead_code)]
    trace: bool,

    /// Print a timing report (read, parse, convert) to stderr after converting
    #[arg(
        short = 't',
        long = "timings",
        long_help = "Print a timing report to standard error, the way Asciidoctor's -t option \
does.\n\n\
After converting each input, adoc reports how long the work took — the time to read and \
parse the source, the time to convert it to HTML5, and the total of the two — on standard \
error, labeled with the input file (or `-` when the document was read from standard \
input). The report is independent of -q/--quiet, which silences only warnings.\n\n\
With several inputs, a separate report is printed for each."
    )]
    timings: bool,

    /// Minimum level that yields a non-zero exit: INFO, WARN, ERROR, or FATAL
    #[arg(
        long = "failure-level",
        value_name = "LEVEL",
        default_value = "FATAL",
        long_help = "Set the minimum log level that yields a non-zero exit code, the way \
Asciidoctor's --failure-level option does.\n\n\
Accepts `INFO`, `WARN` (`WARNING`), `ERROR`, or `FATAL` (case-insensitive). \
When a diagnostic at or above this level is emitted, adoc exits with status 1 \
after finishing the conversion. Each diagnostic has the level Asciidoctor gives \
it: a missing include file is an error, for example, and an out-of-sequence list \
item is a warning. So `--failure-level=ERROR` fails on the former alone and \
`--failure-level=WARN` fails on both. Debug-level diagnostics, shown under -v, \
never affect the exit code.\n\n\
The default, `FATAL`, is effectively never reached by a parse — matching \
Asciidoctor, whose conversions succeed despite warnings unless this option \
lowers the bar. An undefined cross reference, an INFO diagnostic, is only looked \
for under -v, so it counts only then."
    )]
    failure_level: String,

    /// Asciidoctor's `-T`, which [`check_unsupported_options`] rejects.
    #[arg(short = 'T', long, hide = true)]
    template_dir: Option<OsString>,

    /// Asciidoctor's `-E`, which [`check_unsupported_options`] rejects.
    #[arg(short = 'E', long, hide = true)]
    template_engine: Option<OsString>,

    /// Asciidoctor's `--eruby`, which [`check_unsupported_options`] rejects.
    #[arg(long, hide = true)]
    eruby: Option<OsString>,

    /// Asciidoctor's `-I`, which [`check_unsupported_options`] rejects.
    #[arg(short = 'I', long, hide = true)]
    load_path: Option<OsString>,

    /// Asciidoctor's `-r`, which [`check_unsupported_options`] rejects.
    #[arg(short = 'r', long, hide = true)]
    require: Option<OsString>,
}

impl Cli {
    /// The `-a` specs in command-line order, with `-n` as the `sectnums` spec
    /// it stands for.
    fn attribute_specs(&self) -> Vec<String> {
        let section_numbers = self.section_numbers.then(|| "sectnums".to_string());
        self.attribute_specs_with(section_numbers, self.order.section_numbers)
    }

    /// The `-a` specs with `spec`, if there is one, inserted at `position`.
    fn attribute_specs_with(&self, spec: Option<String>, position: usize) -> Vec<String> {
        let mut specs = self.attribute.clone();
        if let Some(spec) = spec {
            specs.insert(position.min(specs.len()), spec);
        }
        specs
    }

    /// The backend that the last `-b` or `-a backend=…` selects, or `None` for
    /// the default.
    fn selected_backend(&self) -> Option<String> {
        let spec = self.backend.as_ref().map(|name| format!("backend={name}"));
        last_value(
            "backend",
            &self.attribute_specs_with(spec, self.order.backend),
        )
    }

    /// The doctype that the last `-d` or `-a doctype=…` selects, or `None` for
    /// the default. Like Asciidoctor, `-d` accepts a prefix of a doctype.
    fn selected_doctype(&self) -> Option<String> {
        let spec = self.doctype.as_ref().map(|name| {
            let lower = name.to_lowercase();
            let doctype = ["article", "book", "manpage", "inline"]
                .into_iter()
                .find(|doctype| !lower.is_empty() && doctype.starts_with(&lower))
                .unwrap_or(name);
            format!("doctype={doctype}")
        });
        last_value(
            "doctype",
            &self.attribute_specs_with(spec, self.order.doctype),
        )
    }
}

/// The value that the last of the `-a` `specs` to name the attribute `name`
/// assigns, or `None` when it unsets the attribute or no spec names it.
fn last_value(name: &str, specs: &[String]) -> Option<String> {
    let spec = specs
        .iter()
        .filter_map(|spec| AttributeSpec::parse(spec))
        .rfind(|spec| spec.name.eq_ignore_ascii_case(name))?;

    match spec.assignment {
        Assignment::Unset => None,
        Assignment::Set => Some(String::new()),
        Assignment::Value(value) => Some(value.to_string()),
    }
}

/// Where the options that are shorthand for an attribute stand among the `-a`
/// options, each as the number of `-a` options before it.
///
/// Asciidoctor lets the last option to assign an attribute win, whichever
/// spelling it uses. The other fields of [`Cli`] do not record their order, so
/// this takes it from clap's matches. It defines no arguments of its own.
#[derive(Debug)]
struct OptionOrder {
    section_numbers: usize,
    backend: usize,
    doctype: usize,
}

impl Args for OptionOrder {
    fn augment_args(command: clap::Command) -> clap::Command {
        command
    }

    fn augment_args_for_update(command: clap::Command) -> clap::Command {
        command
    }
}

impl FromArgMatches for OptionOrder {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        let attributes: Vec<usize> = matches
            .indices_of("attribute")
            .into_iter()
            .flatten()
            .collect();
        let position = |id| {
            let last = matches.indices_of(id).and_then(Iterator::last);
            attributes
                .iter()
                .filter(|index| Some(**index) < last)
                .count()
        };

        Ok(Self {
            section_numbers: position("section_numbers"),
            backend: position("backend"),
            doctype: position("doctype"),
        })
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), clap::Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

/// Parses the value of an option that names a directory. As in Asciidoctor, an
/// empty value is the current directory.
fn directory_value_parser() -> impl TypedValueParser<Value = PathBuf> {
    OsStringValueParser::new().map(|dir| {
        if dir.is_empty() {
            PathBuf::from(".")
        } else {
            PathBuf::from(dir)
        }
    })
}

/// The AsciiDoc syntax crib sheet printed by `adoc --help syntax`, embedded at
/// build time.
///
/// This is `adoc`'s counterpart to Asciidoctor's `--help syntax` topic (whose
/// crib sheet lives in `data/reference/syntax.adoc`). Like Asciidoctor's, the
/// document is itself valid AsciiDoc, so `adoc --help syntax | adoc -o -`
/// renders it to HTML5 with this crate's own renderer. It is scoped to the
/// constructs this renderer supports today, so that rendered preview is
/// accurate; see the crib sheet's source for the constructs held back.
const SYNTAX_CRIB_SHEET: &str = include_str!("../assets/syntax.adoc");

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();

    // Asciidoctor's `--help syntax` prints an AsciiDoc syntax crib sheet, and
    // its `--help manpage` prints the manual page. clap's derived `--help` is a
    // plain flag that ignores any trailing topic, so the topics are handled
    // here, before clap parses the rest.
    let topic = if requests_help_topic(&args, "syntax") {
        Some(SYNTAX_CRIB_SHEET.to_string())
    } else if requests_help_topic(&args, "manpage") {
        Some(man_page::render(Cli::command()))
    } else {
        None
    };
    if let Some(text) = topic {
        let mut stdout = io::stdout().lock();

        // Ignore a broken pipe, so `adoc --help syntax | head` (or piping into
        // a reader that closes early) exits cleanly rather than
        // panicking.
        let _ = stdout.write_all(text.as_bytes());
        return ExitCode::SUCCESS;
    }

    let cli = match Cli::try_parse() {
        Ok(cli) => cli,

        // clap would exit with status 2 for a usage error. Asciidoctor's status
        // is 1. A request for the help or the version also ends up here.
        Err(err) => {
            let _ = err.print();
            return if err.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };

    // Whether standard input is an interactive terminal decides the bare-
    // invocation case inside [`run_with_streams`]: with no input argument and a
    // terminal there is nothing piped in, so it prints usage instead of
    // blocking on the read. Sampled before locking, though the lock does
    // not change it.
    let stdin_is_terminal = io::stdin().is_terminal();

    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let mut stderr = Diagnostics(io::stderr().lock());
    match run_with_streams(
        &cli,
        stdin_is_terminal,
        &mut stdin,
        &mut stdout,
        &mut stderr,
    ) {
        // A run that reached the configured `--failure-level` — or that printed
        // usage for a bare invocation at a terminal — finishes but exits
        // non-zero, matching Asciidoctor.
        Ok(false) => ExitCode::SUCCESS,
        Ok(true) => ExitCode::FAILURE,
        Err(err) => {
            log(err);
            ExitCode::FAILURE
        }
    }
}

/// A stream for diagnostics, which discards what it cannot write. As in
/// Asciidoctor, a conversion does not fail because standard error is closed or
/// full.
struct Diagnostics<W>(W);

impl<W: Write> Write for Diagnostics<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = self.0.write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = self.0.flush();
        Ok(())
    }
}

/// Prints `message` to standard error, if it can be written there. (`eprintln!`
/// panics if it cannot.)
fn log(message: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "adoc: {message}");
}

/// Whether the raw command-line `args` request the help topic `name` — the way
/// Asciidoctor's `--help syntax` prints its AsciiDoc syntax crib sheet, and its
/// `--help manpage` prints its manual page.
///
/// The topic may follow the help flag as its own argument (`--help syntax`,
/// `-h syntax`) or be joined to it (`--help=syntax`, `-h=syntax`, `-hsyntax`).
/// The caller asks only for the topics that exist; any other trailing word
/// falls through to clap, which renders the usage statement (matching
/// Asciidoctor, which shows usage for an unrecognized topic). An argument after
/// `--` is a file name, not a flag.
fn requests_help_topic(args: &[OsString], name: &str) -> bool {
    let options_end = args.iter().position(|arg| arg == "--");
    let args = options_end.and_then(|end| args.get(..end)).unwrap_or(args);

    args.iter().enumerate().any(|(i, arg)| {
        // `--help=syntax`, `-h=syntax`, `-hsyntax`: the topic is joined to the
        // flag.
        if let Some(topic) = arg.to_str().and_then(|arg| {
            arg.strip_prefix("--help=")
                .or_else(|| arg.strip_prefix("-h="))
                .or_else(|| arg.strip_prefix("-h").filter(|topic| !topic.is_empty()))
        }) {
            return topic == name;
        }

        // `--help syntax` / `-h syntax`: the topic is the following argument.
        let flag = arg.as_os_str();
        (flag == "--help" || flag == "-h")
            && args
                .get(i + 1)
                .is_some_and(|topic| topic.as_os_str() == name)
    })
}

/// Reads the AsciiDoc input, converts it, and writes the HTML5 out.
///
/// The destination follows [`output_target_for`]: a file named by
/// `-o`/`--out-file`, a file whose name is derived from the input, or `stdout`.
/// Threading the
/// standard-output writer in as a parameter keeps the conversion pipeline
/// testable without spawning the binary. Reads from the process's standard
/// input, and prints warnings to the process's standard error;
/// [`run_with_streams`] is the same pipeline with those two streams injectable,
/// so the `-`/stdin read path and the warning output can be exercised in tests.
///
/// The failure-level exit code [`run_with_streams`] computes is discarded here
/// (this returns only success or the propagated I/O error); the binary's
/// entry point calls [`run_with_streams`] directly to honor it.
///
/// This convenience over [`run_with_streams`] is used by the tests, which
/// exercise conversions that emit no warnings and so need neither the injected
/// warning stream nor the exit code.
#[cfg(test)]
fn run(cli: &Cli, stdout: &mut dyn Write) -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    run_with_input(cli, &mut stdin, stdout)
}

/// The `stdin_is_terminal` value the test helpers [`run`] and
/// [`run_with_input`] pass into [`run_with_streams`]: `false`, so an injected
/// reader is always read rather than being intercepted by the
/// interactive-terminal usage path (which is exercised on its own by driving
/// [`run_with_streams`] with `true`).
#[cfg(test)]
const TEST_STDIN_NOT_A_TERMINAL: bool = false;

/// Reads the AsciiDoc input from `stdin` (when `-`/no input file) or the named
/// files, converts each, and writes the HTML5 out — the injectable-reader
/// counterpart of [`run`], routing warnings to the process's standard error.
///
/// Like [`run`], the failure-level exit code is discarded; use
/// [`run_with_streams`] to observe it and to capture the warning stream.
#[cfg(test)]
fn run_with_input(cli: &Cli, stdin: &mut dyn Read, stdout: &mut dyn Write) -> io::Result<()> {
    let mut stderr = io::stderr().lock();
    run_with_streams(cli, TEST_STDIN_NOT_A_TERMINAL, stdin, stdout, &mut stderr).map(|_| ())
}

/// Reads the AsciiDoc input from `stdin` (when `-`/no input file) or the named
/// files, converts each, writes the HTML5 to `stdout`, and prints any parser
/// warnings to `stderr` — the fully injectable core of `run`.
///
/// The command's positional arguments are first resolved into a list of
/// [`InputSource`]s by [`resolve_inputs`], expanding any glob patterns the way
/// Asciidoctor does. Each source is then converted in turn: several files in
/// one invocation each produce their own output. Options shared across every
/// source (the attributes, safe mode, and standalone/embedded choice) are built
/// once; the per-source base directory and input file are layered on top for
/// each.
///
/// Parsing surfaces warnings (see [`Document::warnings`](asciidoc_parser::Document::warnings)); how they reach
/// `stderr`, and whether they raise the exit code, is governed by the
/// `-q`/`-v`/`--failure-level` options, gathered once into a
/// [`WarningReporter`]. Returns `true` when the run should exit non-zero — a
/// source emitted a diagnostic at or above the configured failure level
/// (regardless of whether it was printed), or usage was printed for a bare
/// invocation at an interactive terminal (see below) — and `false` otherwise.
///
/// `stdin_is_terminal` reports whether the process's standard input is an
/// interactive terminal. With no input argument and a terminal, there is
/// nothing piped in, so [`should_report_usage`] diverts to printing usage on
/// `stderr` (returning `true`) rather than blocking on the read; the tests
/// inject this flag to drive both the usage path and the ordinary conversion
/// path. That divert happens only *after* the option checks (backend, doctype,
/// safe mode, attributes, failure level), so an invalid option still surfaces
/// its own error rather than being masked by generic usage.
fn run_with_streams(
    cli: &Cli,
    stdin_is_terminal: bool,
    stdin: &mut dyn Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> io::Result<bool> {
    // Resolve `SOURCE_DATE_EPOCH` before touching the input: a malformed value
    // must fail the whole run (exit 1), matching Asciidoctor and the
    // reproducible-builds spec, rather than silently converting with the wall
    // clock. A valid value pins the whole clock (both the `local*` and `doc*`
    // date/time families), so it overrides any input file's modification time.
    let source_date_epoch = source_date_epoch_from_env()?;

    run_with_streams_using(
        cli,
        source_date_epoch,
        stdin_is_terminal,
        stdin,
        stdout,
        stderr,
    )
}

/// The core of [`run_with_streams`] with the reproducible clock already
/// resolved into `source_date_epoch`, so tests can pin it without mutating the
/// process environment. A `Some` value overrides each input file's modification
/// time; `None` leaves the `doc*` attributes to follow that mtime.
fn run_with_streams_using(
    cli: &Cli,
    source_date_epoch: Option<ReferenceTime>,
    stdin_is_terminal: bool,
    stdin: &mut dyn Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> io::Result<bool> {
    check_unsupported_options(cli)?;

    // Reject an unsupported backend or doctype before reading or converting
    // anything, so an `-b docbook5` or `-d book` invocation fails cleanly
    // without touching the input.
    check_backend(cli)?;
    check_doctype(cli)?;

    // Unlike the library's string API (embedded by default), the CLI defaults
    // to a standalone document — matching Asciidoctor's command, which
    // writes a full document even when piping STDIN to STDOUT.
    // `-e`/`--embedded` opts into body-only output. Setting the mode
    // explicitly here also makes `-e` produce embedded output when writing
    // to a file, not just to standard output.
    let mut base_options = build_options(&cli.attribute_specs())
        .safe_mode(resolve_safe_mode(cli)?)
        .standalone(!cli.embedded);

    // A valid `SOURCE_DATE_EPOCH` pins the reference time, so it drives every
    // date/time attribute and overrides any input file's modification time.
    if let Some(reference_time) = &source_date_epoch {
        base_options = base_options.reference_time(reference_time.clone());
    }

    // Absent a pinned `SOURCE_DATE_EPOCH`, each file input's modification time
    // seeds its `doc*` attributes, and the current time seeds the rest.
    let seed_clock = source_date_epoch.is_none();

    let reporter = WarningReporter::from_cli(cli)?;

    // A bare invocation (no input argument) at an interactive terminal would
    // otherwise block reading standard input, which reads as a freeze. Print
    // the usage summary and exit non-zero instead, matching Asciidoctor's
    // behavior when no input file is given. Piped or redirected input
    // (standard input is not a terminal), and an explicit `-`, fall through
    // and read standard input, so the piping design keeps working.
    //
    // This runs *after* the option checks above so that an invalid
    // `-b`/`-d`/`-S`/ `-a`/`--failure-level` still reports its own specific
    // error rather than being masked by generic usage — none of those
    // checks read or block on standard input, so surfacing them first is
    // safe.
    if should_report_usage(&cli.inputs, stdin_is_terminal) {
        // `asciidoctor -v` with nothing to convert prints the version.
        if cli.verbose {
            write!(stdout, "{}", Cli::command().render_version())?;
            return Ok(false);
        }

        print_usage(stderr)?;
        return Ok(true);
    }

    let sources = resolve_inputs(&cli.inputs)?;

    // Every on-disk input in this invocation. A source's resolved output must
    // not name any of them — not only its own input — or converting one
    // source would truncate another (or itself) before that source is read.
    let input_paths: Vec<PathBuf> = sources
        .iter()
        .filter_map(InputSource::file)
        .map(Path::to_path_buf)
        .collect();

    // Snapshot each input's file identity *now*, before any conversion, so the
    // write-time collision check (see [`write_output`]) compares the opened
    // output against identities frozen up front rather than against input paths
    // re-resolved after conversion. A concurrent process that later renames an
    // input's path — while keeping that input's original identity reachable
    // through the output path — cannot slip it past the check: its identity was
    // already captured here, so re-resolving the (now-changed) path can neither
    // point the check at a replacement nor drop it. Inputs whose identity
    // cannot be read are omitted (an unreadable input exposes no identity
    // to protect); see [`FileId`] for how identity is captured on each
    // platform.
    let input_ids: Vec<FileId> = input_paths
        .iter()
        .filter_map(|path| FileId::from_path(path))
        .collect();

    // A single source reaching the failure level fails the whole invocation,
    // but every source is still converted first — matching Asciidoctor,
    // which sets its exit code from the highest severity seen across all
    // inputs.
    let mut failure_reached = false;
    for source in &sources {
        failure_reached |= convert_source(
            cli,
            &base_options,
            source,
            &input_paths,
            &input_ids,
            seed_clock,
            &reporter,
            stdin,
            stdout,
            stderr,
        )?;
    }

    Ok(failure_reached)
}

/// Converts one [`InputSource`] and writes its HTML5 to the destination
/// [`output_target_for`] picks for it, printing the source's warnings to
/// `stderr` through `reporter`.
///
/// The shared `base_options` are cloned and the source's own base directory and
/// input file are applied, so a file's top-level `include::` targets resolve
/// against its own directory and each file gets its own derived output name.
/// When `seed_clock` is set (no `SOURCE_DATE_EPOCH` pinned the clock), the
/// current time and a file source's modification time seed its date/time
/// attributes.
///
/// `input_paths` and `input_ids` describe the same set of inputs two ways:
/// `input_paths` drives the up-front, best-effort path check below, while
/// `input_ids` holds those inputs' identities frozen before any conversion, for
/// the race-free write-time check in [`write_output`].
///
/// Returns whether this source emitted a diagnostic at or above the reporter's
/// failure level, so the caller can raise the invocation's exit code.
#[allow(clippy::too_many_arguments)]
fn convert_source(
    cli: &Cli,
    base_options: &Options,
    source: &InputSource,
    input_paths: &[PathBuf],
    input_ids: &[FileId],
    seed_clock: bool,
    reporter: &WarningReporter,
    stdin: &mut dyn Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> io::Result<bool> {
    let input = source.file();
    let mut options = apply_base_dir(cli, base_options.clone(), input)?;

    // Seed the date/time attributes from the current time and, for the `doc*`
    // family, from the input file's modification time, matching Asciidoctor's
    // `input_mtime`. Standard input has no file to stat, so its `doc*`
    // attributes follow the current time. Skipped when a `SOURCE_DATE_EPOCH`
    // already pinned the clock (it takes precedence).
    if seed_clock {
        options = options.reference_time(reference_time_in(
            TimeZone::system(),
            unix_seconds(SystemTime::now()),
        ));
        if let Some(mtime) = input.and_then(input_file_mtime) {
            options = options.input_mtime(mtime);
        }
    }

    // Collect the problems found while rendering, to report them once it is
    // done.
    let render_warnings = Arc::new(Mutex::new(vec![]));
    let sink = Arc::clone(&render_warnings);
    options = options.render_warning_handler(move |warning| {
        lock(&sink).push(warning.clone());
    });

    // Measure the read and the parse together, matching Asciidoctor's timings
    // report, which combines them into one "read and parse" figure. The clocks
    // are always read (the cost is negligible); the report is only printed
    // under `-t`/`--timings`.
    let read_parse_start = Instant::now();
    let source_text = read_input(input, stdin)?;

    // Load the document once so its warnings can be surfaced to `stderr`, then
    // render that same parse — rather than parsing a second time — to `stdout`
    // or the output file. The reporter both prints the warnings (subject to
    // `-q`/`-v`) and reports whether any reached the failure level.
    //
    // The document can refer to the output file, whose name can in turn depend
    // on the document: its header may set `outfilesuffix`. So assume that it
    // does not, and load the document again if it does.
    let assumed = output_target_for(cli, source, &assumed_output_suffix(cli)).ok();
    let load = |target: Option<&OutputTarget>| {
        asciidoc_html5::load_with(&source_text, &with_output_attributes(&options, target))
    };
    let mut document = load(assumed.as_ref());

    let target = output_target_for(cli, source, &output_suffix(cli, &document));
    if let Ok(target) = &target {
        if assumed.as_ref() != Some(target) {
            document = load(Some(target));
        }
    }
    let read_parse = read_parse_start.elapsed();

    let doc_name = warning_document_name(input);
    let mut failure_reached = reporter.report_doctype(cli, &document, &doc_name, stderr)?;
    failure_reached |= reporter.report(&document, doc_name, stderr)?;
    let mut report_rendering = |output_dir: Option<&Path>| {
        let warnings = std::mem::take(&mut *lock(&render_warnings));
        reporter.report_rendering(&document, &warnings, output_dir, stderr)
    };

    let target = target?;

    // Refuse to write the output onto any input file in this invocation,
    // matching Asciidoctor's refusal to convert a file onto itself — and
    // extending it across a multi-file run, where one source's resolved
    // output (named with `-o` or derived, e.g. via an `outfilesuffix`
    // landing on an input's extension) could otherwise truncate a sibling
    // input before it is read. The comparison (see [`same_file`]) tests
    // file identity, so an output that aliases an input through a symlink
    // or a hard link is caught too.
    //
    // This check is best-effort against *accidental* clobbering: a typo
    // (`-o doc.adoc` on `doc.adoc`), an `outfilesuffix` landing on an input's
    // extension, or a pre-existing alias fails before anything is rendered or
    // created. It is not itself race-free — a concurrent process could swap the
    // output path for an alias to an input before the write (the identity
    // checked here is not bound to the file finally opened). That narrow TOCTOU
    // window is closed at write time by [`write_output`], which re-verifies the
    // *opened* output handle's identity against the inputs' identities frozen
    // before conversion (`input_ids`) before truncating.
    if let OutputTarget::File(path) = &target {
        if input_paths.iter().any(|input| same_file(path, input)) {
            return Err(same_file_error(path));
        }
    }

    // The convert time excludes writing the output, matching Asciidoctor, whose
    // report times the conversion apart from the file write.
    let convert = match target {
        OutputTarget::File(path) => {
            let dir = output_dir(&path);

            // Create the output directory if it is missing, matching
            // Asciidoctor, which makes the destination directory
            // (named by `-D`, or embedded in an `-o` path like
            // `build/out.html`) before writing to it.
            fs::create_dir_all(&dir).map_err(|err| {
                with_context(err, format!("cannot create directory {}", dir.display()))
            })?;

            // Write any companion stylesheet (`copycss`) into the output file's
            // directory, so a linked stylesheet lands next to the HTML that
            // references it — matching Asciidoctor, which copies only when
            // converting to a file. The guard keeps the copy from clobbering
            // the output file itself when the two paths coincide.
            // Only `unsafe` lets the copy leave the output directory, again
            // matching Asciidoctor.
            let output_dir = dir.clone();
            let mut writer = OutputGuard {
                inner: if resolve_safe_mode(cli)? == SafeMode::Unsafe {
                    DirAssetWriter::unconfined(dir)
                } else {
                    DirAssetWriter::new(dir)
                },
                output: path.clone(),
                inputs: input_paths,
                error: None,
            };

            let convert_start = Instant::now();
            let html =
                asciidoc_html5::convert_document_with_writer(&document, &options, &mut writer)?;
            let convert = convert_start.elapsed();
            failure_reached |= report_rendering(Some(&output_dir))?;

            write_output(&path, &html, input_ids)?;

            // A stylesheet that could not be copied fails the run, but only
            // once the HTML is written, as in Asciidoctor.
            if let Some(error) = writer.error {
                return Err(error);
            }
            convert
        }

        // Writing to standard output has no directory to copy alongside, so
        // `copycss` is inert here — again matching Asciidoctor, which skips the
        // copy unless there is an output file.
        OutputTarget::Stdout => {
            let convert_start = Instant::now();
            let html = asciidoc_html5::convert_document(&document);
            let convert = convert_start.elapsed();
            failure_reached |= report_rendering(None)?;

            // As in Asciidoctor, output to a stream ends with a line feed,
            // which is nicer to a terminal, but the same output to a file does
            // not. Empty output stays empty.
            let written = if html.is_empty() {
                Ok(())
            } else {
                writeln!(stdout, "{}", html.strip_suffix('\n').unwrap_or(&html))
            };

            written
                .and_then(|()| stdout.flush())
                .map_err(|err| with_context(err, "cannot write to standard output"))?;
            convert
        }
    };

    // Print the timing report after the write, matching Asciidoctor, which
    // reports once each converted input has been written out.
    if cli.timings {
        print_timings_report(stderr, timings_subject(input), read_parse, convert)?;
    }

    Ok(failure_reached)
}

/// Adds the `outfile` and `outdir` attributes to `options`, which hold the
/// absolute path of the output file and of its directory. As in Asciidoctor,
/// they replace any value from `-a`, and are not set for standard output.
///
/// Asciidoctor sets them only once it has parsed the document, so there the
/// header and conditional directives do not see them.
fn with_output_attributes(options: &Options, target: Option<&OutputTarget>) -> Options {
    let options = options.clone();
    let Some(OutputTarget::File(path)) = target else {
        return options;
    };

    let path = normalize_lexically(path).unwrap_or_else(|| path.clone());
    options
        .attribute("outdir", output_dir(&path).to_string_lossy())
        .attribute("outfile", path.to_string_lossy())
}

/// Adds `context` — the operation that failed and the file involved — in front
/// of `err`'s message, keeping its [`io::ErrorKind`].
fn with_context(err: io::Error, context: impl std::fmt::Display) -> io::Error {
    io::Error::new(err.kind(), format!("{context}: {err}"))
}

/// The error for an output `path` that names one of the invocation's inputs.
fn same_file_error(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "input file and output file cannot be the same: {}",
            path.display()
        ),
    )
}

/// The document name to attach to a warning's location line: the input file's
/// base name, or the conventional `<stdin>` when the document was read from
/// standard input — matching how Asciidoctor labels the source of a diagnostic.
fn warning_document_name(input: Option<&Path>) -> String {
    match input {
        Some(path) => path
            .file_name()
            .map(Path::new)
            .unwrap_or(path)
            .display()
            .to_string(),
        None => "<stdin>".to_string(),
    }
}

/// The subject label a timing report attributes its figures to: the input
/// file's path, or the conventional `-` when the document was read from
/// standard input — matching how Asciidoctor's `Timings#print_report` labels
/// its `Input file:` line.
fn timings_subject(input: Option<&Path>) -> String {
    match input {
        Some(path) => path.display().to_string(),
        None => "-".to_string(),
    }
}

/// Prints a `-t`/`--timings` report to `stderr`, mirroring
/// `Asciidoctor::Timings#print_report`: the input `subject`, the combined time
/// to read and parse the source, the time to convert it, and the total of the
/// two. Each duration is rendered as fractional seconds with five decimal
/// places, matching Asciidoctor's `%05.5f` formatting.
fn print_timings_report(
    stderr: &mut dyn Write,
    subject: String,
    read_parse: Duration,
    convert: Duration,
) -> io::Result<()> {
    let read_parse = read_parse.as_secs_f64();
    let convert = convert.as_secs_f64();
    let total = read_parse + convert;

    // Emit the whole report in one write, returning its result directly, so the
    // four lines are not each a separate error-propagation branch.
    write!(
        stderr,
        "Input file: {subject}\n  \
         Time to read and parse source: {read_parse:05.5}\n  \
         Time to convert document: {convert:05.5}\n  \
         Total time (read, parse and convert): {total:05.5}\n"
    )
}

/// A single resolved source for `adoc` to convert: an on-disk file, or standard
/// input.
#[derive(Debug)]
enum InputSource {
    /// A file named on the command line (or matched by a glob pattern).
    File(PathBuf),

    /// A pipe that is the invocation's only input: a FIFO, or a shell's process
    /// substitution. It is read like a file, but its output goes to standard
    /// output by default, since its name says nothing about the document.
    Pipe(PathBuf),

    /// Standard input, selected by a lone `-` or no input argument at all.
    Stdin,
}

impl InputSource {
    /// The file this source reads from, or `None` when it reads standard input.
    fn file(&self) -> Option<&Path> {
        match self {
            InputSource::File(path) | InputSource::Pipe(path) => Some(path),
            InputSource::Stdin => None,
        }
    }
}

/// Whether a bare invocation (no input argument) running at an interactive
/// terminal should print usage instead of blocking on standard input.
///
/// With no input file, `adoc` normally reads standard input (its piping design,
/// so `cat doc.adoc | adoc` works). But when standard input is a terminal there
/// is nothing piped in, so reading it would hang until the user sends EOF,
/// which reads as a freeze. In that case `adoc` prints usage and exits non-zero
/// instead, matching Asciidoctor, which prints its option summary when no input
/// file is given. An explicit `-` (which makes `inputs` non-empty) still
/// selects standard input, even at a terminal, and piped or redirected input
/// (standard input is not a terminal) is still read.
fn should_report_usage(inputs: &[PathBuf], stdin_is_terminal: bool) -> bool {
    inputs.is_empty() && stdin_is_terminal
}

/// Writes the command's help, which begins with the `Usage:` line, to `stderr`,
/// the way Asciidoctor prints its option summary when no input file is given.
fn print_usage(stderr: &mut dyn Write) -> io::Result<()> {
    write!(stderr, "{}", Cli::command().render_help())
}

/// Resolves the command's positional arguments into the ordered list of sources
/// to convert, mirroring how the Asciidoctor CLI treats its input arguments.
///
/// With no arguments, or a lone `-`, `adoc` reads standard input. (The bare
/// no-argument case at an interactive terminal is intercepted earlier by
/// [`should_report_usage`], which prints usage rather than reaching this
/// standard-input read.) Otherwise each argument names a file to convert,
/// except that an argument matching no
/// existing file is expanded as a glob pattern — the same portable, Ruby-style
/// matching Asciidoctor performs, so `'*.adoc'` and `'**/*.adoc'` work the same
/// on every platform regardless of what the shell would expand. A pattern that
/// matches nothing is kept as-is, so it surfaces as a missing-file error when
/// the conversion tries to read it, again matching Asciidoctor.
///
/// Standard input is read only when `-` is the *sole* argument. A `-` mixed in
/// with other inputs is an extra argument — Asciidoctor warns about it and
/// ignores it rather than reading standard input a second time (which would
/// yield an empty document at end-of-stream), so `adoc` does the same.
///
/// Every resolved input is then checked with [`check_input`], so an input that
/// cannot be converted fails the run before any other is converted.
fn resolve_inputs(inputs: &[PathBuf]) -> io::Result<Vec<InputSource>> {
    // No input argument, or a single `-`, reads standard input — the same two
    // spellings the single-file path already treats as stdin.
    if inputs.is_empty() || matches!(inputs, [input] if input.as_os_str() == "-") {
        return Ok(vec![InputSource::Stdin]);
    }

    let mut sources = Vec::new();
    for arg in inputs {
        if arg.as_os_str() == "-" {
            // A `-` here is not the sole argument, so it is an extra one: warn
            // and skip it, matching Asciidoctor, rather than reading standard
            // input again.
            log("ignoring extra '-' argument; standard input is read only \
                 when it is the only input");
        } else if arg.exists() {
            // An argument naming an existing path is taken literally;
            // Asciidoctor only globs when the file is not found.
            sources.push(InputSource::File(arg.clone()));
        } else {
            let matches = expand_glob(arg)?;
            if matches.is_empty() {
                // No matches: keep the literal argument so the check below
                // reports it as missing, exactly as a plain
                // misspelled filename would.
                sources.push(InputSource::File(arg.clone()));
            } else {
                sources.extend(matches.into_iter().map(InputSource::File));
            }
        }
    }

    let mut pipe = false;
    for path in sources.iter().filter_map(InputSource::file) {
        pipe = check_input(path)? == InputKind::Pipe;
    }

    // Only a pipe that is the sole input defaults to standard output; among
    // several inputs it gets a derived output name like the rest, matching
    // Asciidoctor.
    if let ([InputSource::File(path)], true) = (sources.as_slice(), pipe) {
        return Ok(vec![InputSource::Pipe(path.clone())]);
    }

    Ok(sources)
}

/// The kinds of on-disk input `adoc` can convert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputKind {
    /// A regular file.
    File,

    /// A FIFO or an anonymous pipe.
    Pipe,
}

/// Checks that `path` names something `adoc` can read a document from — a
/// regular file or a pipe — and reports which, with the messages Asciidoctor
/// gives for the same failures.
///
/// A regular file is opened to confirm that it is readable. A pipe is not,
/// because opening it could block or consume its content.
///
/// # Errors
///
/// Returns an error naming `path` when it is missing, is not readable, or is a
/// directory, a device, or a socket.
fn check_input(path: &Path) -> io::Result<InputKind> {
    let name = path.display();
    let file_type = match fs::metadata(path) {
        Ok(meta) => meta.file_type(),
        // Windows calls a name with a `*` or `?` invalid rather than not found,
        // which is how a pattern that matches nothing arrives here.
        Err(err)
            if err.kind() == io::ErrorKind::NotFound
                || (cfg!(windows) && err.kind() == io::ErrorKind::InvalidFilename) =>
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("input file {name} is missing"),
            ));
        }
        Err(err) => return Err(with_context(err, format!("cannot read {name}"))),
    };

    if file_type.is_file() {
        return match fs::File::open(path) {
            Ok(_) => Ok(InputKind::File),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => Err(io::Error::new(
                err.kind(),
                format!("input file {name} is not readable"),
            )),
            Err(err) => Err(with_context(err, format!("cannot read {name}"))),
        };
    }

    #[cfg(unix)]
    if std::os::unix::fs::FileTypeExt::is_fifo(&file_type) {
        return Ok(InputKind::Pipe);
    }

    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "input path {name} is a {}, not a file",
            file_type_name(file_type)
        ),
    ))
}

/// The name Asciidoctor (through Ruby's `File::Stat#ftype`) gives a file type
/// that is not a regular file or a pipe.
fn file_type_name(file_type: fs::FileType) -> &'static str {
    if file_type.is_dir() {
        return "directory";
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;

        if file_type.is_char_device() {
            return "characterSpecial";
        }
        if file_type.is_block_device() {
            return "blockSpecial";
        }
        if file_type.is_socket() {
            return "socket";
        }
    }

    "unknown"
}

/// Expands `pattern` as a glob, returning the matching files.
///
/// Matching follows the Ruby `Dir.glob` rules Asciidoctor uses. `**` spans
/// directories at any depth (and zero depth, so `**/*.adoc` also matches files
/// in the current directory), a wildcard does not match a name that starts with
/// `.` unless the pattern spells out that dot, `[^…]` negates a class, and
/// `{a,b}` matches either alternative (see [`input_pattern`]).
///
/// Only regular files are returned. Asciidoctor instead fails when a pattern
/// matches a directory; `adoc` drops the match, so that a broad pattern stays
/// usable. The matches of each brace alternative are sorted, so the conversion
/// order is deterministic across platforms, and the alternatives keep the order
/// they are written in.
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error when `pattern` is not valid
/// UTF-8 or is not a valid glob pattern.
fn expand_glob(pattern: &Path) -> io::Result<Vec<PathBuf>> {
    let pattern = pattern.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid input path {}: not valid UTF-8", pattern.display()),
        )
    })?;

    let mut matches = Vec::new();
    for alternative in input_pattern::expand_braces(pattern) {
        let alternative = input_pattern::to_glob_syntax(&alternative);
        let paths = glob::glob(&alternative).map_err(|err| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid input pattern {pattern}: {err}"),
            )
        })?;

        // Keep only file matches, discarding entries the glob crate could not
        // stat, any directories it matched, and hidden files the pattern does
        // not ask for.
        let mut files: Vec<PathBuf> = paths
            .filter_map(Result::ok)
            .filter(|path| {
                path.is_file() && input_pattern::spells_out_leading_dots(&alternative, path)
            })
            .collect();
        files.sort();
        matches.append(&mut files);
    }

    Ok(matches)
}

/// An [`AssetWriter`] wrapping a [`DirAssetWriter`] that refuses to write a
/// companion file onto the primary output path, warning instead.
///
/// This guards the contradictory `adoc -a linkcss -o asciidoctor.css …` case,
/// where the copied stylesheet and the output HTML resolve to the same file:
/// the `-o` output must win, so the copy is skipped rather than being
/// overwritten by (or overwriting) the HTML.
///
/// It likewise refuses to overwrite any input file of the invocation, since a
/// document chooses the name of the copy. This is stricter than Asciidoctor,
/// which protects inputs only from the HTML output.
///
/// It also holds back a failed write, so that the HTML is still produced before
/// the failure is reported.
struct OutputGuard<'a> {
    /// The underlying filesystem writer, rooted at the output directory.
    inner: DirAssetWriter,

    /// The primary output file the copy must not collide with.
    output: PathBuf,

    /// The input files the copy must not overwrite.
    inputs: &'a [PathBuf],

    /// The error from a companion file that could not be written.
    error: Option<io::Error>,
}

impl AssetWriter for OutputGuard<'_> {
    fn write_asset(&mut self, asset: &Asset<'_>) -> io::Result<()> {
        let dest = self.inner.destination(asset.path());
        if same_file(&dest, &self.output) {
            log(format_args!(
                "not copying the stylesheet to {}: it is the output file \
                 (choose a different -o, or unset copycss)",
                dest.display()
            ));
            return Ok(());
        }

        let result = if self.inputs.iter().any(|input| same_file(&dest, input)) {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "it is an input file",
            ))
        } else {
            self.inner.write_asset(asset)
        };

        if let Err(error) = result {
            self.error = Some(io::Error::new(
                error.kind(),
                format!(
                    "could not copy the stylesheet to {}: {error}",
                    dest.display()
                ),
            ));
        }
        Ok(())
    }

    fn accepts_outside_paths(&self) -> bool {
        self.inner.accepts_outside_paths()
    }
}

/// Writes `html` to `path`, binding the input/output collision check to the
/// file actually opened and to input identities frozen before conversion —
/// rather than to paths re-resolved at either end after the fact.
///
/// The up-front guard in [`convert_source`] compares *paths* before the input
/// is read; between that check and this write a concurrent process could swap
/// the output path for a symlink or hard link to an input, so the identity
/// verified there need not be the file finally written (a TOCTOU race). Here
/// the output is opened *without* truncating, its [`FileId`] is read from the
/// open handle, and that identity is compared against `input_ids` — each
/// input's identity as captured up front in [`run_with_streams`], before any
/// conversion. A substituted alias is therefore opened but left intact when it
/// is caught, so no source is truncated; only once the handle matches no input
/// is it truncated ([`std::fs::File::set_len`]) and written.
///
/// Both ends of the comparison are pinned: the output to the descriptor just
/// opened, and each input to an identity frozen before conversion. So neither
/// swapping the *output* path for an alias nor renaming an *input's* path
/// (while keeping its identity reachable through the output) can slip a source
/// past the check — closing the window the path-based check cannot, on both
/// sides.
///
/// The identity comparison runs on Unix and Windows (see [`FileId`] and
/// [`opened_output_aliases_input`]). On a platform exposing no file identity at
/// all, that check is a no-op, so the write proceeds — no worse than the
/// pre-guard behavior on such a platform.
///
/// The output need not be a regular file: a device (`/dev/null`) or a pipe has
/// no previous contents, and cannot be truncated, so it is only written to.
fn write_output(path: &Path, html: &str, input_ids: &[FileId]) -> io::Result<()> {
    let cannot_write = |err| with_context(err, format!("cannot write {}", path.display()));

    // Open (creating if absent) *without* truncating, so a substituted symlink
    // or hard link to an input is opened but its contents are left intact —
    // the identity check below can then reject it before any data is
    // written.
    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(cannot_write)?;

    // Compare the *opened* file's identity — bound to the descriptor — against
    // each input identity frozen before conversion. A match means the handle we
    // are about to truncate is one of this invocation's sources, reached either
    // directly or through an alias swapped in after the up-front path check.
    if opened_output_aliases_input(&file, input_ids).map_err(cannot_write)? {
        return Err(same_file_error(path));
    }

    // The handle aliases no input; truncate the (possibly pre-existing) file
    // now and write the rendered HTML from the start.
    if is_regular_file(&file).map_err(cannot_write)? {
        file.set_len(0).map_err(cannot_write)?;
    }
    file.write_all(html.as_bytes()).map_err(cannot_write)
}

/// Whether the already-open `file` is a regular file, rather than a device or a
/// pipe.
#[cfg(not(windows))]
fn is_regular_file(file: &fs::File) -> io::Result<bool> {
    Ok(file.metadata()?.is_file())
}

/// Whether the already-open `file` is a regular file, rather than a device or a
/// pipe. Asks for the handle's type, because Windows refuses to report any
/// metadata for a device such as `NUL`.
#[cfg(windows)]
fn is_regular_file(file: &fs::File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle as _;

    const FILE_TYPE_DISK: u32 = 1;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileType(h_file: *mut core::ffi::c_void) -> u32;
    }

    // SAFETY: `file` owns a valid handle for the duration of this call, which
    // only reads it.
    Ok(unsafe { GetFileType(file.as_raw_handle()) } == FILE_TYPE_DISK)
}

/// Whether `a` and `b` name the same file on disk.
///
/// When both paths exist, compares their file identity (see [`FileId`]) so two
/// entries pointing at the same underlying file are recognized even under
/// different path spellings, including a hard link (which shares an identity
/// but has no common path) and a symlink (whose target is resolved). Writing
/// through either would replace that shared file's contents, so an output
/// aliasing an input this way must be refused.
///
/// For a path that does not exist yet — a derived output not written, or one
/// reached through a parent-directory symlink — there is no identity to
/// compare, so it falls back to comparing resolved paths (see
/// [`resolve_for_compare`]), and finally to the plain absolute comparison, so
/// the check still works before either file exists.
fn same_file(a: &Path, b: &Path) -> bool {
    if let (Some(ida), Some(idb)) = (FileId::from_path(a), FileId::from_path(b)) {
        if ida == idb {
            return true;
        }
    }

    if let (Some(a), Some(b)) = (resolve_for_compare(a), resolve_for_compare(b)) {
        return a == b;
    }

    match (std::path::absolute(a), std::path::absolute(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// An OS-level file identity: enough to decide whether two paths or two open
/// handles name the same underlying file, across hard links and resolved
/// symlinks. It underpins both the up-front path check ([`same_file`]) and the
/// race-free write-time check ([`write_output`]).
///
/// On Unix it is the `(device, inode)` pair, read from the file's metadata. On
/// Windows it is the volume serial number paired with the 128-bit file id
/// (`FILE_ID_128`), read from an open handle via
/// `GetFileInformationByHandleEx(FileIdInfo)` — the 128-bit id is preferred
/// over the legacy 64-bit index, which can alias on ReFS. On any other platform
/// there is no identity to read: [`FileId::from_path`] always yields `None` and
/// [`opened_output_aliases_input`] is a no-op, so callers fall back to path
/// comparison and an unchecked write — exactly as before this identity check
/// existed.
#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId {
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
impl FileId {
    /// The identity recorded in `meta` (device + inode).
    fn from_metadata(meta: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt as _;

        Self {
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }

    /// The identity of the file `path` names, following symlinks, or `None` if
    /// it cannot be stat'd.
    fn from_path(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|m| Self::from_metadata(&m))
    }

    /// The identity of the already-open `file`, read from its descriptor
    /// (`fstat`) so it is bound to the handle rather than to a path.
    fn from_file(file: &fs::File) -> io::Result<Self> {
        Ok(Self::from_metadata(&file.metadata()?))
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId {
    volume_serial_number: u64,
    file_id: [u8; 16],
}

#[cfg(windows)]
impl FileId {
    /// The identity of the file `path` names, following symlinks and junctions,
    /// or `None` if it cannot be opened. The handle asks only for
    /// `FILE_READ_ATTRIBUTES` (the minimal right for a metadata query, so it
    /// succeeds even where data access would be denied) with backup semantics
    /// so a directory can be opened too, sharing fully so a concurrent user
    /// is not disturbed.
    fn from_path(path: &Path) -> Option<Self> {
        use std::os::windows::fs::OpenOptionsExt as _;

        // `FILE_READ_ATTRIBUTES`.
        const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;

        // `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`.
        const FILE_SHARE_ALL: u32 = 0x0000_0007;

        // `FILE_FLAG_BACKUP_SEMANTICS`, required to open a directory handle.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

        let file = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;

        Self::from_file(&file).ok()
    }

    /// The identity of the already-open `file`, read from its handle via
    /// `GetFileInformationByHandleEx(FileIdInfo)` so it is bound to the handle
    /// rather than to a path.
    fn from_file(file: &fs::File) -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle as _;

        // `FileIdInfo` in the `FILE_INFO_BY_HANDLE_CLASS` enumeration.
        const FILE_ID_INFO: i32 = 18;

        #[repr(C)]
        struct FileIdInfoRaw {
            volume_serial_number: u64,
            file_id: [u8; 16],
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn GetFileInformationByHandleEx(
                h_file: *mut core::ffi::c_void,
                file_information_class: i32,
                lp_file_information: *mut core::ffi::c_void,
                dw_buffer_size: u32,
            ) -> i32;
        }

        let mut info = FileIdInfoRaw {
            volume_serial_number: 0,
            file_id: [0; 16],
        };

        // SAFETY: `file` owns a valid handle for the duration of this call;
        // `info` is a live, correctly-sized `FILE_ID_INFO` buffer whose size we
        // pass, and `GetFileInformationByHandleEx` only writes into it.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FILE_ID_INFO,
                (&mut info as *mut FileIdInfoRaw).cast(),
                core::mem::size_of::<FileIdInfoRaw>() as u32,
            )
        };

        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(Self {
            volume_serial_number: info.volume_serial_number,
            file_id: info.file_id,
        })
    }
}

/// A platform exposing no file identity: [`FileId::from_path`] always yields
/// `None` and [`opened_output_aliases_input`] is a no-op, so [`same_file`] and
/// [`write_output`] fall back to path comparison and to an unchecked write
/// respectively — the behavior that predated this guard. The type is
/// uninhabited, so no `FileId` is ever constructed here.
#[cfg(not(any(unix, windows)))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum FileId {}

#[cfg(not(any(unix, windows)))]
impl FileId {
    fn from_path(_path: &Path) -> Option<Self> {
        None
    }
}

/// Whether the just-opened output `file` is one of this invocation's inputs — a
/// direct collision or an alias (symlink/hard link) swapped in after the
/// up-front path check. Reads the opened handle's [`FileId`] and tests it
/// against `input_ids`, the identities frozen before conversion.
///
/// On a platform exposing no file identity there is nothing to compare, so this
/// is a no-op returning `false` and [`write_output`] proceeds unchecked, as it
/// did before this guard existed.
#[cfg(any(unix, windows))]
fn opened_output_aliases_input(file: &fs::File, input_ids: &[FileId]) -> io::Result<bool> {
    // A Windows device has no identity to read, and cannot be an input.
    if cfg!(windows) && !is_regular_file(file)? {
        return Ok(false);
    }

    Ok(input_ids.contains(&FileId::from_file(file)?))
}

#[cfg(not(any(unix, windows)))]
fn opened_output_aliases_input(_file: &fs::File, _input_ids: &[FileId]) -> io::Result<bool> {
    Ok(false)
}

/// Resolves `path` to a canonical identity suitable for comparing whether two
/// paths name the same file, even when the file does not exist yet.
///
/// An existing path is canonicalized outright, following a symlink to its
/// target. A path that does not exist is resolved by canonicalizing its parent
/// directory (so parent-directory symlinks are still accounted for) and
/// re-attaching the file name; a bare file name resolves against the current
/// directory. Returns `None` when neither the path nor its parent can be
/// resolved — an unresolvable output cannot alias an existing input, so callers
/// treat that as "not the same file".
fn resolve_for_compare(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = path.canonicalize() {
        return Some(canonical);
    }

    let name = path.file_name()?;
    let parent = path.parent().unwrap_or(Path::new(""));
    let base = if parent.as_os_str().is_empty() {
        std::env::current_dir().ok()?
    } else {
        parent.canonicalize().ok()?
    };
    Some(base.join(name))
}

/// The directory to root companion-file writes at for an output file `path`:
/// its parent directory, or the current directory when `path` is a bare file
/// name.
fn output_dir(path: &Path) -> PathBuf {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Records the base directory and the given `input` file on `options`,
/// mirroring Asciidoctor's `-B`/`--base-dir`.
///
/// An explicit `-B` sets the base directory. Otherwise it is left to the
/// library to derive from the input file's directory, except when the document
/// is read from standard input (`input` is `None`) — there is no file to derive
/// from, so the current directory is used, matching Asciidoctor. That standard-
/// input fallback yields to an explicit `-a docdir=…`, which Asciidoctor treats
/// as a second way to anchor a piped document's relative includes and which the
/// library honors on its own; forcing the current directory here would mask it.
/// In every case the input file (when there is one) is recorded, which names
/// the document.
///
/// # Errors
///
/// Returns an [`io::Error`] when the current directory is needed but cannot be
/// determined.
fn apply_base_dir(cli: &Cli, mut options: Options, input: Option<&Path>) -> io::Result<Options> {
    if let Some(dir) = &cli.base_dir {
        options = options.base_dir(dir.clone());
    } else if input.is_none() && !has_explicit_docdir(cli) {
        options = options.base_dir(std::env::current_dir()?);
    }

    if let Some(path) = input {
        options = options.input_file(path.to_path_buf());
    }

    Ok(options)
}

/// Whether the `-a`/`--attribute` specs explicitly assign a `docdir` *value*
/// (`docdir=…`), as opposed to setting, unsetting, or not mentioning it.
///
/// Such a value seeds include resolution inside the library, so the standard-
/// input base-directory fallback in [`apply_base_dir`] must defer to it rather
/// than pinning the base directory to the current directory.
fn has_explicit_docdir(cli: &Cli) -> bool {
    cli.attribute
        .iter()
        .filter_map(|spec| AttributeSpec::parse(spec))
        .rfind(|spec| spec.name.eq_ignore_ascii_case("docdir"))
        .is_some_and(|spec| matches!(spec.assignment, Assignment::Value(_)))
}

/// The name of the reproducible-builds environment variable that pins the
/// document's date/time attributes.
const SOURCE_DATE_EPOCH: &str = "SOURCE_DATE_EPOCH";

/// Resolves the `SOURCE_DATE_EPOCH` environment variable into a pinned
/// [`ReferenceTime`] for reproducible builds.
///
/// Per the [reproducible-builds specification], the variable holds a count of
/// seconds since the Unix epoch (interpreted as UTC) that fixes the document's
/// time-dependent attributes. `adoc` honors it the way Asciidoctor does: a
/// valid value pins the whole clock — both the `local*` and `doc*` families —
/// so it overrides any input file's modification time; an unset or empty value
/// is ignored (`Ok(None)`); and a *malformed* value fails the run rather than
/// silently falling back to the wall clock.
///
/// This is the CLI's own gate: `asciidoc-parser` reads the same variable but
/// tolerates a malformed value (it has no error channel there), so `adoc`
/// validates it up front and pins the resolved instant explicitly.
///
/// [reproducible-builds specification]: https://reproducible-builds.org/specs/source-date-epoch/
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error when the variable is set to
/// a non-empty value that is not a valid integer. A non-Unicode value is read
/// lossily and so is rejected as malformed too.
fn source_date_epoch_from_env() -> io::Result<Option<ReferenceTime>> {
    resolve_source_date_epoch(std::env::var_os(SOURCE_DATE_EPOCH))
}

/// Resolves a raw `SOURCE_DATE_EPOCH` value (as read from the environment by
/// [`source_date_epoch_from_env`]) into a pinned [`ReferenceTime`], independent
/// of the process environment so the rules can be unit-tested without mutating
/// shared state.
///
/// An absent, empty, or all-whitespace value yields `Ok(None)`; a valid integer
/// count of seconds since the Unix epoch yields `Ok(Some(_))`; any other value
/// (including non-Unicode, read lossily) is malformed and yields an error.
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error when `raw` is a non-empty
/// value that is not a valid integer.
fn resolve_source_date_epoch(raw: Option<OsString>) -> io::Result<Option<ReferenceTime>> {
    match raw {
        Some(value) => parse_source_date_epoch(&value.to_string_lossy()),
        None => Ok(None),
    }
}

/// Parses a raw `SOURCE_DATE_EPOCH` value into a pinned [`ReferenceTime`],
/// applying the reproducible-builds rules independently of the process
/// environment (so the rules can be unit-tested without mutating shared state).
///
/// An empty or all-whitespace value yields `Ok(None)` (ignored, per
/// Asciidoctor's `nil_or_empty?` guard); a valid integer count of seconds since
/// the Unix epoch yields `Ok(Some(_))`; any other value is malformed and yields
/// an error.
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error when `raw` is non-empty but
/// not a valid integer.
fn parse_source_date_epoch(raw: &str) -> io::Result<Option<ReferenceTime>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    match trimmed.parse::<i64>() {
        Ok(secs) => Ok(Some(ReferenceTime::from_unix_timestamp(secs))),
        Err(_) => Err(source_date_epoch_error(trimmed)),
    }
}

/// Builds the error reported for a malformed `SOURCE_DATE_EPOCH` value.
fn source_date_epoch_error(value: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "malformed SOURCE_DATE_EPOCH value '{value}': \
             expected an integer count of seconds since the Unix epoch"
        ),
    )
}

/// Reads `path`'s modification time as a [`ReferenceTime`] that seeds the
/// `doc*` document attributes (`docdate`, `doctime`, `docdatetime`, `docyear`),
/// matching Asciidoctor's `input_mtime`. Like Asciidoctor, it gives the time in
/// the local time zone.
///
/// Returns `None` when the file's metadata or modification time is unavailable,
/// leaving the `doc*` attributes to fall back to the wall clock.
fn input_file_mtime(path: &Path) -> Option<ReferenceTime> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;

    Some(reference_time_in(
        TimeZone::system(),
        unix_seconds(modified),
    ))
}

/// The instant `seconds` after the Unix epoch in `zone`, with the UTC offset
/// that is in effect there at that instant.
///
/// The library and `asciidoc-parser` have no time zone data, so they read the
/// clock as UTC. The CLI resolves the zone for them.
fn reference_time_in(zone: TimeZone, seconds: i64) -> ReferenceTime {
    let Ok(timestamp) = Timestamp::from_second(seconds) else {
        // The year is out of the range that `jiff` supports.
        return ReferenceTime::from_unix_timestamp(seconds);
    };

    let local = timestamp.to_zoned_datetime(zone);
    ReferenceTime::from_local(
        local.year().into(),
        local.month() as u32,
        local.day() as u32,
        local.hour() as u32,
        local.minute() as u32,
        local.second() as u32,
        local.offset().seconds(),
    )
}

/// Whole seconds from the Unix epoch to `time`, negative for an instant before
/// it (a source file whose modification time predates 1970).
fn unix_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(delta) => delta.as_secs() as i64,

        // A time before the Unix epoch yields a negative count, floored toward
        // the containing Unix second rather than truncated toward zero: a
        // fractional pre-epoch instant belongs to the earlier second, so its
        // sub-second remainder subtracts a further second.
        Err(err) => {
            let delta = err.duration();
            -(delta.as_secs() as i64) - i64::from(delta.subsec_nanos() != 0)
        }
    }
}

/// Returns the input file path when `adoc` reads from a single real file, or
/// `None` when it reads from standard input (no input argument, or the
/// conventional `-`).
///
/// This reports the *first* input for the invocation, which is all the
/// stdin-versus-file distinction needs; the multi-file conversion loop resolves
/// each source's own file through [`resolve_inputs`]. It is a convenience for
/// the tests, which exercise `adoc`'s single-input routing.
#[cfg(test)]
fn input_file(cli: &Cli) -> Option<&Path> {
    match cli.inputs.first() {
        Some(path) if path.as_os_str() != "-" => Some(path),
        _ => None,
    }
}

/// Rejects the options of Asciidoctor that configure its Ruby runtime, with an
/// explanation of why `adoc` has no counterpart.
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error naming the first such
/// option that was given.
fn check_unsupported_options(cli: &Cli) -> io::Result<()> {
    const TEMPLATES: &str = "adoc has no custom converter templates";
    const RUBY: &str = "adoc does not run Ruby code";

    let options = [
        ("-T/--template-dir", &cli.template_dir, TEMPLATES),
        ("-E/--template-engine", &cli.template_engine, TEMPLATES),
        ("--eruby", &cli.eruby, TEMPLATES),
        ("-I/--load-path", &cli.load_path, RUBY),
        ("-r/--require", &cli.require, RUBY),
    ];

    match options.into_iter().find(|(_, value, _)| value.is_some()) {
        Some((option, _, reason)) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("unsupported option {option}: {reason}"),
        )),
        None => Ok(()),
    }
}

/// Validates the `-b`/`--backend` selection, accepting only the HTML5 backend.
/// The `backend` attribute (`-a backend=…`) is the same setting, so it is held
/// to the same rule.
///
/// `adoc` produces solely the HTML5 backend, so `-b html5` (case-insensitive)
/// and the default (no `-b`) are accepted as a no-op, purely for command-line
/// compatibility with `asciidoctor -b html5 …`. Every other backend Asciidoctor
/// documents — `xhtml5`, `docbook5`, `manpage`, extended converters — is simply
/// not implemented here, so it is rejected rather than silently ignored, and a
/// caller expecting different output finds out immediately.
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error naming the unsupported
/// backend.
fn check_backend(cli: &Cli) -> io::Result<()> {
    let Some(name) = cli.selected_backend() else {
        return Ok(());
    };

    match name.to_lowercase().as_str() {
        "html5" | "html" => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("unsupported backend '{name}': adoc only produces the html5 backend"),
        )),
    }
}

/// Validates the `-d`/`--doctype` selection, accepting only the article
/// doctype. The `doctype` attribute (`-a doctype=…`) is the same setting, so it
/// is held to the same rule.
///
/// `adoc` models solely the `article` doctype, so `-d article`
/// (case-insensitive) and the default (no `-d`) are accepted as a no-op, purely
/// for command-line compatibility with `asciidoctor -d article …`. The other
/// doctypes Asciidoctor defines — `book`, `manpage`, and `inline` — are not
/// implemented here, so each is rejected rather than silently ignored, and a
/// caller expecting different output finds out immediately.
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error naming the unsupported
/// doctype.
fn check_doctype(cli: &Cli) -> io::Result<()> {
    let Some(name) = cli.selected_doctype() else {
        return Ok(());
    };

    match name.to_lowercase().as_str() {
        "article" => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            unsupported_doctype(&name),
        )),
    }
}

/// The message for a doctype that `adoc` does not produce.
fn unsupported_doctype(name: &str) -> String {
    format!("unsupported doctype '{name}': adoc only produces the article doctype")
}

/// Resolves the [`SafeMode`] to convert under from the CLI's safe-mode options.
///
/// `--safe-mode=MODE` names the mode explicitly; the compatibility flag
/// `--safe` selects [`SafeMode::Safe`]. (When both are given, clap keeps only
/// the last one.) With neither, `adoc` defaults to
/// [`SafeMode::Unsafe`], matching the Asciidoctor CLI (which embeds the default
/// stylesheet rather than linking it).
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error when `--safe-mode` names an
/// unrecognized mode.
fn resolve_safe_mode(cli: &Cli) -> io::Result<SafeMode> {
    if let Some(name) = &cli.safe_mode {
        return parse_safe_mode(name);
    }
    if cli.safe {
        return Ok(SafeMode::Safe);
    }
    Ok(SafeMode::Unsafe)
}

/// Parses a safe-mode name (case-insensitive) into a [`SafeMode`].
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error when `name` is not one of
/// `unsafe`, `safe`, `server`, or `secure`.
fn parse_safe_mode(name: &str) -> io::Result<SafeMode> {
    match name.to_lowercase().as_str() {
        "unsafe" => Ok(SafeMode::Unsafe),
        "safe" => Ok(SafeMode::Safe),
        "server" => Ok(SafeMode::Server),
        "secure" => Ok(SafeMode::Secure),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid safe mode '{name}': expected unsafe, safe, server, or secure"),
        )),
    }
}

/// A diagnostic's severity, ordered least to most severe. The parser's
/// diagnostics are reported at the levels from `Debug` to `Error`;
/// `--failure-level` accepts the levels from `Info` to `Fatal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LogLevel {
    /// A diagnostic shown only under `-v` that never affects the exit code,
    /// being below every level `--failure-level` accepts (an unknown block
    /// style).
    Debug,

    /// A low-severity, easily-a-false-positive diagnostic Asciidoctor shows
    /// only under `-v` (an unresolved cross reference).
    Info,

    /// The level of most parser diagnostics, shown by default.
    Warn,

    /// A condition that loses or misplaces content, such as a missing include
    /// file or an incomplete table row.
    Error,

    /// The default `--failure-level`; never reached by a parse.
    Fatal,
}

impl LogLevel {
    /// The label Asciidoctor's basic formatter prints for this level (`WARN`
    /// renders as `WARNING`, `FATAL` as `FAILED`).
    fn label(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARNING",
            LogLevel::Error => "ERROR",
            LogLevel::Fatal => "FAILED",
        }
    }
}

/// Whether `document` ends with `attribute-missing` set to `drop-line`.
///
/// The parser reports a missing-attribute reference with the same
/// [`WarningKind`] under `warn` and `drop-line`, but Asciidoctor gives the two
/// different levels and messages, so the document's mode has to tell them
/// apart. Only the final value is visible here: a document that switches
/// between the two modes part-way through has all of its missing references
/// reported under the last one.
fn drops_lines_with_missing_attributes(document: &Document) -> bool {
    document.attribute_value("attribute-missing").as_str() == Some("drop-line")
}

/// The severity `adoc` reports a parser warning at, or `None` for a condition
/// Asciidoctor says nothing about at any level.
///
/// The levels are the ones Asciidoctor 2.0.26 logs the same conditions at.
/// `drop_line` is whether the document's `attribute-missing` mode is
/// `drop-line` (see [`drops_lines_with_missing_attributes`]).
///
/// Any warning kind not named here has the parser's own severity, which is
/// `Warn` (printed by default) for most of them, including any that a later
/// parser version adds without a lower one.
fn warning_severity(warning: &Warning<'_>, drop_line: bool) -> Option<LogLevel> {
    let level = match &warning.kind {
        // Asciidoctor silently ignores an assignment to an attribute that is
        // locked by the caller or the safe mode, or that only the header may
        // set.
        WarningKind::AttributeValueIsLocked { .. } => return None,

        WarningKind::PossibleInvalidReference { .. } => LogLevel::Info,
        WarningKind::SkippingReferenceToMissingAttribute { .. } if drop_line => LogLevel::Info,

        WarningKind::IncludeFileNotFound { .. }
        | WarningKind::IncludeFileNotReadable { .. }
        | WarningKind::MaxIncludeDepthExceeded { .. }
        | WarningKind::MalformedConditionalDirective { .. }
        | WarningKind::UnmatchedConditionalDirective { .. }
        | WarningKind::MismatchedConditionalDirective { .. }
        | WarningKind::UnterminatedConditionalDirective { .. }
        | WarningKind::Level0SectionHeadingNotSupported
        | WarningKind::SpecialSectionCannotHaveNestedSections { .. }
        | WarningKind::IllegalTableFormat { .. }
        | WarningKind::TableCellExceedsColumnCount
        | WarningKind::TableCsvDataHasUnclosedQuote
        | WarningKind::TableMissingLeadingSeparator
        | WarningKind::TableIncompleteRowAtEndOfTable => LogLevel::Error,

        // A `leveloffset` that raises a heading to level 0 or above makes it a
        // document title in the wrong place, like an authored one.
        WarningKind::SectionHeadingLevelOutOfRange { level: ..=0, .. } => LogLevel::Error,

        // Asciidoctor has no message of its own for these two, but the same
        // input fails there at least as severely: a recursive include runs
        // into the maximum include depth (an error), and an undecodable
        // include aborts the conversion.
        WarningKind::RecursiveInclude { .. } | WarningKind::IncludeFileNotDecodable { .. } => {
            LogLevel::Error
        }

        _ => match warning.severity {
            WarningSeverity::Debug => LogLevel::Debug,
            WarningSeverity::Info => LogLevel::Info,
            _ => LogLevel::Warn,
        },
    };

    Some(level)
}

/// The text `adoc` prints for a parser warning: the parser's own message,
/// except under `attribute-missing=drop-line`, where a missing reference drops
/// its line rather than being skipped and Asciidoctor words the message to
/// match.
fn warning_message(warning: &WarningKind, drop_line: bool) -> String {
    match warning {
        WarningKind::SkippingReferenceToMissingAttribute { name, .. } if drop_line => {
            format!("dropping line containing reference to missing attribute: {name}")
        }
        _ => warning.to_string(),
    }
}

/// Gathers the `-q`/`-v`/`--failure-level` options that govern how a parse's
/// warnings are reported, so every source's warnings are routed the same way.
struct WarningReporter {
    /// Whether `-q`/`--quiet` silences all warning output.
    quiet: bool,

    /// The lowest severity to print: `Debug` under `-v`/`--verbose`, otherwise
    /// `Warn`.
    display_level: LogLevel,

    /// The lowest severity that raises the exit code, from `--failure-level`.
    failure_level: LogLevel,
}

impl WarningReporter {
    /// Reads the reporting options off the parsed [`Cli`].
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error when `--failure-level`
    /// names an unrecognized level.
    fn from_cli(cli: &Cli) -> io::Result<Self> {
        Ok(Self {
            quiet: cli.quiet,
            display_level: if cli.verbose {
                LogLevel::Debug
            } else {
                LogLevel::Warn
            },
            failure_level: parse_failure_level(&cli.failure_level)?,
        })
    }

    /// Warns if the header of `document` asks for a doctype other than
    /// `article`, which has no effect. Returns whether that reached the failure
    /// level. ([`check_doctype`] rejects one from the command line.)
    ///
    /// # Errors
    ///
    /// Returns any [`io::Error`] raised while writing to `stderr`.
    fn report_doctype(
        &self,
        cli: &Cli,
        document: &Document,
        doc_name: &str,
        stderr: &mut dyn Write,
    ) -> io::Result<bool> {
        let locked = cli.doctype.is_some()
            || attribute_from_cli(cli, "doctype").is_some_and(|(_, locked)| locked);
        let Some(entry) = last_header_entry(document, "doctype").filter(|_| !locked) else {
            return Ok(false);
        };

        let name = entry.value().as_str().unwrap_or_default();
        if matches!(name, "" | "article") {
            return Ok(false);
        }

        if !self.quiet && LogLevel::Warn >= self.display_level {
            let (file, line) = span_location(document, entry.span(), doc_name);
            writeln!(
                stderr,
                "adoc: {label}: {file}: line {line}: {message}",
                label = LogLevel::Warn.label(),
                message = unsupported_doctype(name),
            )?;
        }
        Ok(LogLevel::Warn >= self.failure_level)
    }

    /// Prints `document`'s warnings — those at or above the display level,
    /// unless silenced by `-q` — to `stderr`, labeling each with `doc_name` and
    /// its origin line. Returns whether any warning (printed or not) reached
    /// the failure level.
    ///
    /// # Errors
    ///
    /// Returns any [`io::Error`] raised while writing to `stderr`.
    fn report(
        &self,
        document: &Document,
        doc_name: String,
        stderr: &mut dyn Write,
    ) -> io::Result<bool> {
        let drop_line = drops_lines_with_missing_attributes(document);
        let mut failure_reached = false;
        for warning in document.warnings() {
            let Some(severity) = warning_severity(warning, drop_line) else {
                continue;
            };

            // The failure code follows every diagnostic's severity, even one
            // that is kept off the screen — matching Asciidoctor, whose logger
            // still records the highest severity it saw. The exception is an
            // unresolved cross reference, which Asciidoctor does not even look
            // for unless the logger would show it.
            let detected = severity >= self.display_level
                || !matches!(warning.kind, WarningKind::PossibleInvalidReference { .. });
            if detected && severity >= self.failure_level {
                failure_reached = true;
            }

            if self.quiet || severity < self.display_level {
                continue;
            }

            let (file, line) = warning_location(document, warning, &doc_name);
            writeln!(
                stderr,
                "adoc: {label}: {file}: line {line}: {message}",
                label = severity.label(),
                message = warning_message(&warning.kind, drop_line),
            )?;
        }
        Ok(failure_reached)
    }

    /// Prints the `warnings` from rendering `document`, unless silenced by
    /// `-q`. Returns whether any reached the failure level.
    ///
    /// `output_dir` is the directory of the output file, if there is one.
    ///
    /// # Errors
    ///
    /// Returns any [`io::Error`] raised while writing to `stderr`.
    fn report_rendering(
        &self,
        document: &Document,
        warnings: &[RenderWarning],
        output_dir: Option<&Path>,
        stderr: &mut dyn Write,
    ) -> io::Result<bool> {
        let mut failure_reached = false;
        for warning in warnings {
            if output_dir.is_some_and(|dir| stylesheet_is_in_place(warning, dir)) {
                continue;
            }

            // Asciidoctor logs all of these as warnings.
            let level = LogLevel::Warn;
            failure_reached |= level >= self.failure_level;
            if self.quiet || level < self.display_level {
                continue;
            }

            writeln!(
                stderr,
                "adoc: {label}: {subject}{warning}",
                label = level.label(),
                subject = render_warning_subject(document, warning),
            )?;
        }
        Ok(failure_reached)
    }
}

/// What Asciidoctor puts in front of the text of `warning`: the path of the
/// document, for a stylesheet that can't be read.
///
/// For an SVG it is always `<stdin>`, even if the document is a file, because
/// Asciidoctor looks for the path in the attributes of the image.
fn render_warning_subject(document: &Document, warning: &RenderWarning) -> String {
    let docfile = match warning {
        RenderWarning::NotReadable {
            kind: RenderFileKind::Stylesheet,
            ..
        }
        | RenderWarning::StylesheetNotCopied { .. } => document.attribute_value("docfile"),

        RenderWarning::NotReadable {
            kind: RenderFileKind::Svg,
            ..
        } => return "<stdin>: ".to_string(),

        _ => return String::new(),
    };
    format!("{}: ", docfile.as_str().unwrap_or("<stdin>"))
}

/// Whether `warning` is about a stylesheet that need not be copied, because its
/// source is its destination in `output_dir`, or because the destination
/// exists. As in Asciidoctor, that is not worth a warning.
///
/// A path that climbs out of `output_dir`, or an absolute one elsewhere, is
/// worth a warning even if the file exists, again as in Asciidoctor.
fn stylesheet_is_in_place(warning: &RenderWarning, output_dir: &Path) -> bool {
    match warning {
        RenderWarning::StylesheetNotCopied { path, dest, .. } => {
            let dest = output_dir.join(dest);
            dest.is_file()
                || normalize_lexically(&dest)
                    .is_some_and(|dest| Some(dest) == normalize_lexically(path))
        }

        RenderWarning::StylesheetOutsideOutputDir { dest, .. } => {
            dest.is_absolute()
                && dest.is_file()
                && normalize_lexically(output_dir)
                    .zip(normalize_lexically(dest))
                    .is_some_and(|(dir, dest)| dest.starts_with(dir))
        }

        _ => false,
    }
}

/// Locks `mutex`, whether or not a panic interrupted an earlier use of it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Resolves the `(file, line)` a warning should be attributed to, matching
/// Asciidoctor's `<path>: line N` diagnostic prefix.
///
/// A warning that carries its own [`origin`](Warning::origin) — one raised
/// inside include-expanded content that never appears in the document source —
/// names its file and line directly. Otherwise the warning's source span is
/// resolved through the document's source map: an `include::`d file reports
/// that file's name, and the root document reports its base name, or
/// `<stdin>`. `doc_name` stands in for a location the map leaves unnamed.
fn warning_location(document: &Document, warning: &Warning<'_>, doc_name: &str) -> (String, usize) {
    if let Some(SourceLine { file, line, .. }) = &warning.origin {
        let file = file.clone().unwrap_or_else(|| doc_name.to_string());
        return (file, *line);
    }

    span_location(document, warning.location, doc_name)
}

/// Resolves the `(file, line)` that `span` starts at.
fn span_location(document: &Document, span: Span<'_>, doc_name: &str) -> (String, usize) {
    let origin = document.origin_of(span);
    let file = origin
        .file
        .map(str::to_string)
        .unwrap_or_else(|| doc_name.to_string());

    (file, origin.line)
}

/// Parses a `--failure-level` value (case-insensitive) into the [`LogLevel`]
/// threshold at or above which a diagnostic makes `adoc` exit non-zero.
///
/// Accepts `info`, `warning` (`warn`), `error`, and `fatal`, as well as any
/// unambiguous abbreviation of them — so `f`, `e`/`err`, and `w`/`warn` all
/// resolve — matching how Asciidoctor's `--failure-level` completes its option
/// list. The four canonical names begin with distinct letters, so every
/// non-empty prefix names exactly one level.
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error when `name` is empty or is
/// not a prefix of any level name.
fn parse_failure_level(name: &str) -> io::Result<LogLevel> {
    // The canonical level names, in the order Asciidoctor lists them; `warning`
    // carries the `warn`/`w` abbreviations too.
    const LEVELS: [(&str, LogLevel); 4] = [
        ("info", LogLevel::Info),
        ("warning", LogLevel::Warn),
        ("error", LogLevel::Error),
        ("fatal", LogLevel::Fatal),
    ];

    let lower = name.to_lowercase();
    if !lower.is_empty() {
        if let Some((_, level)) = LEVELS
            .iter()
            .find(|(canonical, _)| canonical.starts_with(&lower))
        {
            return Ok(*level);
        }
    }

    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("invalid failure level '{name}': expected info, warn, error, or fatal"),
    ))
}

/// Builds the conversion [`Options`] from attribute `specs` in the form that
/// `-a`/`--attribute` takes (see [`Cli::attribute_specs`]). A later spec for
/// the same attribute wins.
fn build_options(specs: &[String]) -> Options {
    specs
        .iter()
        .filter_map(|spec| AttributeSpec::parse(spec))
        .fold(Options::new(), |options, spec| spec.apply(options))
}

/// What an `-a` spec does to its attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Assignment<'a> {
    /// Unsets it (`name!` or `!name`).
    Unset,

    /// Sets it without a value (`name`).
    Set,

    /// Sets it to a value (`name=value`).
    Value(&'a str),
}

/// A parsed `-a` spec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AttributeSpec<'a> {
    /// The attribute's name, as it was typed.
    name: &'a str,

    /// What to do to the attribute.
    assignment: Assignment<'a>,

    /// Whether the document can override the assignment.
    soft: bool,
}

impl<'a> AttributeSpec<'a> {
    /// Parses `spec`, or returns `None` if it names no attribute (`-a ''`,
    /// `-a =value`, `-a '!'`), which Asciidoctor accepts and which has no
    /// effect.
    ///
    /// Whitespace at the end of the spec is dropped. The name is everything
    /// before the first `=`. One `@` at the end of the name, or otherwise at
    /// the end of the value, makes the assignment soft, and any other `@` is
    /// literal. A `!` at either end of the name unsets the attribute, and the
    /// value is then ignored (unless it is only an `@`).
    fn parse(spec: &'a str) -> Option<Self> {
        let spec = spec.trim_end_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
        let (key, value) = match spec.split_once('=') {
            Some((key, value)) => (key, Some(value)),
            None => (spec, None),
        };

        let (key, soft_key) = match key.strip_suffix('@') {
            Some(key) => (key, true),
            None => (key, false),
        };

        let unset = key.strip_prefix('!').or_else(|| key.strip_suffix('!'));
        let (name, assignment, soft) = match (unset, value) {
            (Some(name), value) => (name, Assignment::Unset, soft_key || value == Some("@")),
            (None, None) => (key, Assignment::Set, soft_key),
            (None, Some(value)) => match value.strip_suffix('@') {
                Some(value) if !soft_key => (key, Assignment::Value(value), true),
                _ => (key, Assignment::Value(value), soft_key),
            },
        };

        (!name.is_empty()).then_some(Self {
            name,
            assignment,
            soft,
        })
    }

    /// Records the assignment in `options`.
    fn apply(self, options: Options) -> Options {
        let Self { name, soft, .. } = self;

        let assignment = match self.assignment {
            // Asciidoctor's backend supplies the suffix when it is unset from
            // the command line, so links and the output name keep `.html`.
            Assignment::Unset if name.eq_ignore_ascii_case("outfilesuffix") => {
                Assignment::Value(DEFAULT_OUTPUT_SUFFIX)
            }
            assignment => assignment,
        };

        match (assignment, soft) {
            (Assignment::Unset, false) => options.unset_attribute(name),
            (Assignment::Unset, true) => options.unset_default(name),
            (Assignment::Set, false) => options.set_attribute(name),
            (Assignment::Set, true) => options.set_default(name),
            (Assignment::Value(value), false) => options.attribute(name, value),

            // The parser takes one `@` off the end of any value, so a literal
            // `@` there needs another one to protect it.
            (Assignment::Value(value), true) if value.ends_with('@') => {
                options.attribute_default(name, format!("{value}@"))
            }
            (Assignment::Value(value), true) => options.attribute_default(name, value),
        }
    }
}

/// Where the rendered HTML5 should be written.
#[derive(PartialEq)]
enum OutputTarget {
    /// A file on disk.
    File(PathBuf),

    /// Standard output.
    Stdout,
}

/// Decides where to write the HTML5 for the invocation's first input, mirroring
/// Asciidoctor's default behavior.
///
/// A convenience over [`output_target_for`] that reads the first input through
/// [`input_file`]; the multi-file conversion loop calls [`output_target_for`]
/// once per source instead. Used by the tests, which exercise `adoc`'s
/// single-input routing.
#[cfg(test)]
fn output_target(cli: &Cli) -> OutputTarget {
    let source = match input_file(cli) {
        Some(path) => InputSource::File(path.to_path_buf()),
        None => InputSource::Stdin,
    };
    let suffix = output_suffix(cli, &asciidoc_html5::load(""));
    output_target_for(cli, &source, &suffix).expect("a usable output name")
}

/// Decides where to write the HTML5 converted from `source`, mirroring
/// Asciidoctor's default behavior.
///
/// With `-o`/`--out-file`, the value names the destination directly, except
/// that the conventional `-` selects standard output. Without it, the output
/// file name is derived from the input by replacing its extension with `suffix`
/// (`.html` unless `outfilesuffix` changes it, see [`output_suffix`]), so
/// `adoc document.adoc` writes `document.html`, and each file in a multi-file
/// invocation lands in its own `.html`. When the source is standard input or a
/// lone pipe there is no name to derive from, so the HTML5 goes to standard
/// output.
///
/// The `-D`/`--destination-dir` directory, when given, holds the output: a
/// relative `-o` path (or a derived name) is placed inside it, while an
/// absolute `-o` path is used unchanged. Without `-D`, an `-o` path is taken as
/// given (a relative one relative to the current directory) and a derived name
/// is written alongside its input. Because the destination applies to whichever
/// `source` this is called for, `-D build` with several inputs writes each
/// derived name into `build`.
///
/// `-R`/`--source-dir` refines the destination per input: when the input file
/// lives under the source root, its subdirectory beneath that root is recreated
/// inside `-D` (see [`destination_dir_for`]), so the derived name (or a
/// relative `-o`) lands in the mirrored subdirectory rather than flat in `-D`.
///
/// # Errors
///
/// Returns an error when no output name can be derived with `suffix`; see
/// [`derive_output_path`].
fn output_target_for(cli: &Cli, source: &InputSource, suffix: &str) -> io::Result<OutputTarget> {
    let input = source.file();
    let dir = destination_dir_for(cli, input);
    let dir = dir.as_deref();
    Ok(match cli.output.as_deref() {
        Some(path) if path.as_os_str() == "-" => OutputTarget::Stdout,
        Some(path) => OutputTarget::File(resolve_in_dir(dir, path)),
        None => match source {
            InputSource::File(input) => OutputTarget::File(derive_output_path(input, dir, suffix)?),
            InputSource::Pipe(_) | InputSource::Stdin => OutputTarget::Stdout,
        },
    })
}

/// The destination directory to place this `input`'s output in, applying
/// `-D`/`--destination-dir` and `-R`/`--source-dir` together, mirroring
/// Asciidoctor's `-R` behavior.
///
/// Without `-D` there is no destination directory, so the result is `None` and
/// `-R` is inert (matching Asciidoctor, which only consults the source root
/// when a destination directory is set). With `-D` but no `-R`, the destination
/// is the `-D` directory as given.
///
/// With both, and an on-disk `input` located below the `-R` source root, the
/// input's subdirectory relative to that root is appended to the `-D`
/// directory, so `-R src -D out` sends `src/sub/index.adoc` to `out/sub`. An
/// input that is not under the source root (or a document read from standard
/// input, where `input` is `None`) keeps the plain `-D` directory.
fn destination_dir_for(cli: &Cli, input: Option<&Path>) -> Option<PathBuf> {
    let dest = cli.destination_dir.as_deref()?;

    // `-R` only recreates structure when both a source root and an on-disk
    // input are present; otherwise the destination is the `-D` directory
    // unchanged.
    match (cli.source_dir.as_deref(), input) {
        (Some(source_dir), Some(input)) => match relative_subdir(source_dir, input) {
            Some(subdir) => Some(dest.join(subdir)),
            None => Some(dest.to_path_buf()),
        },
        _ => Some(dest.to_path_buf()),
    }
}

/// The directory of `input` relative to `source_dir`, or `None` when `input` is
/// not located below `source_dir`.
///
/// Both paths are normalized to a lexical absolute form (see
/// [`normalize_lexically`]) — matching Asciidoctor's `File.expand_path`, which
/// collapses `.` and `..` purely textually without touching the filesystem —
/// before the input's parent directory is stripped of the source-root prefix.
/// Collapsing `..` first is what keeps an input like `src/../outside/doc.adoc`
/// (which resolves *out* of `src`) from being treated as living under the
/// source root. An input directly inside the source root yields an empty
/// relative path (joining it onto `-D` leaves the directory unchanged); an
/// input outside the root yields `None`.
fn relative_subdir(source_dir: &Path, input: &Path) -> Option<PathBuf> {
    let abs_source = normalize_lexically(source_dir)?;
    let abs_input = normalize_lexically(input)?;
    let abs_input_dir = abs_input.parent()?;
    abs_input_dir
        .strip_prefix(&abs_source)
        .ok()
        .map(Path::to_path_buf)
}

/// Resolves `path` to an absolute form with `.` and `..` collapsed purely
/// lexically, without consulting the filesystem — the same normalization
/// Asciidoctor's `File.expand_path` performs.
///
/// The path is first made absolute (prepending the current directory when it is
/// relative) via [`std::path::absolute`], which drops `.` components but leaves
/// `..` intact; each `..` is then resolved here by popping the preceding normal
/// component, and a `..` at the root is dropped (as `File.expand_path` treats
/// `/..` as `/`). Unlike [`Path::canonicalize`], symlinks are not resolved and
/// the path need not exist, so two spellings compare by their textual structure
/// alone.
///
/// Returns `None` only when the path cannot be made absolute (for example, an
/// empty path with no current directory available).
fn normalize_lexically(path: &Path) -> Option<PathBuf> {
    use std::path::Component;

    let absolute = std::path::absolute(path).ok()?;
    let mut normalized = Vec::new();
    for component in absolute.components() {
        // `std::path::absolute` has already dropped every `.`, so only `..`
        // needs collapsing; any other component is a root, prefix, or name to
        // keep.
        if component == Component::ParentDir {
            // Climb out of the preceding directory, but never past the root (or
            // a Windows prefix), where `..` is a no-op.
            if matches!(normalized.last(), Some(Component::Normal(_))) {
                normalized.pop();
            }
        } else {
            normalized.push(component);
        }
    }
    Some(normalized.iter().collect())
}

/// The suffix of a derived output name when nothing sets `outfilesuffix`.
const DEFAULT_OUTPUT_SUFFIX: &str = ".html";

/// The file-name suffix `adoc` derives a default output name with: the value of
/// the `outfilesuffix` attribute at the end of `document`'s header, as in
/// Asciidoctor. Links to other documents use the same attribute, so documents
/// converted together link to the files that were written.
///
/// The usual precedence applies: a `-a` assignment beats the header, which
/// beats a soft (`@`) assignment, which beats the default of `.html`. When the
/// same attribute is assigned more than once, the last one wins. An attribute
/// that is set without a value (or unset by the header) gives an empty suffix,
/// while unsetting it with `-a` restores the default.
///
/// The header entries are read directly because
/// [`Document::attribute_value`](asciidoc_parser::Document::attribute_value) reports the state at the end of the document,
/// which an entry in the body can have changed.
fn output_suffix(cli: &Cli, document: &Document) -> String {
    if !attribute_from_cli(cli, "outfilesuffix").is_some_and(|(_, locked)| locked) {
        if let Some(entry) = last_header_entry(document, "outfilesuffix") {
            return entry.value().as_str().unwrap_or_default().to_string();
        }
    }

    assumed_output_suffix(cli)
}

/// The suffix that [`output_suffix`] gives for a document that does not set
/// `outfilesuffix`.
fn assumed_output_suffix(cli: &Cli) -> String {
    attribute_from_cli(cli, "outfilesuffix")
        .and_then(|(value, _)| value)
        .unwrap_or_else(|| DEFAULT_OUTPUT_SUFFIX.to_string())
}

/// What the last `-a` spec for the attribute `name` gives it: its value, which
/// is `None` if the spec unsets it, and whether the spec locks it against the
/// document.
fn attribute_from_cli(cli: &Cli, name: &str) -> Option<(Option<String>, bool)> {
    let spec = cli
        .attribute
        .iter()
        .filter_map(|spec| AttributeSpec::parse(spec))
        .rfind(|spec| spec.name.eq_ignore_ascii_case(name))?;

    let value = match spec.assignment {
        Assignment::Unset => None,
        Assignment::Set => Some(String::new()),
        Assignment::Value(value) => Some(value.to_string()),
    };
    Some((value, !spec.soft))
}

/// The last entry for the attribute `name` in the header of `document`.
fn last_header_entry<'a>(document: &'a Document, name: &str) -> Option<&'a Attribute<'a>> {
    document
        .header()
        .attributes()
        .rfind(|entry| entry.name().data().eq_ignore_ascii_case(name))
}

/// Resolves an explicit `-o` output `file` against the `-D` destination `dir`:
/// a relative file lands inside the directory, while an absolute file (or the
/// absence of `-D`) is taken unchanged. So a bare relative `-o` with no `-D`
/// stays relative to the current working directory.
fn resolve_in_dir(dir: Option<&Path>, file: &Path) -> PathBuf {
    match dir {
        Some(dir) if file.is_relative() => dir.join(file),
        _ => file.to_path_buf(),
    }
}

/// Derives the default output path for `input` by replacing its extension with
/// `suffix` (see [`output_suffix`]), matching how `asciidoctor` names its
/// output file. The suffix is appended as it is given, so one without a leading
/// dot yields a name without an extension. With a `-D` destination `dir`, the
/// derived name is placed in that directory; otherwise it is written alongside
/// the input.
///
/// # Errors
///
/// Returns an [`io::ErrorKind::InvalidInput`] error when `suffix` contains a
/// path separator: it would name a file in another directory, and a document
/// can choose the suffix.
fn derive_output_path(input: &Path, dir: Option<&Path>, suffix: &str) -> io::Result<PathBuf> {
    if suffix.contains(std::path::is_separator) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "cannot name the output for {}: outfilesuffix '{suffix}' contains a path separator",
                input.display()
            ),
        ));
    }

    let mut name = input.file_stem().unwrap_or_default().to_os_string();
    name.push(suffix);
    Ok(match dir {
        Some(dir) => dir.join(name),
        None => input.with_file_name(name),
    })
}

/// Reads AsciiDoc source from `path`, or from `stdin` when `path` is `None` or
/// the conventional `-`.
///
/// The standard-input reader is passed in rather than taken from
/// [`io::stdin`] directly, so the stdin read path can be exercised in tests.
fn read_input(path: Option<&std::path::Path>, stdin: &mut dyn Read) -> io::Result<String> {
    match path {
        Some(path) if path.as_os_str() != "-" => fs::read_to_string(path)
            .map_err(|err| with_context(err, format!("cannot read {}", path.display()))),
        _ => {
            let mut buf = String::new();
            stdin
                .read_to_string(&mut buf)
                .map_err(|err| with_context(err, "cannot read standard input"))?;
            Ok(buf)
        }
    }
}

#[cfg(test)]
mod tests;
