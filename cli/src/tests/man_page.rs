//! Coverage for `man_page.rs`: the manual page that `adoc --help manpage`
//! prints.

use clap::{Arg, Command, CommandFactory as _};

use crate::{man_page::render, requests_help_topic, Cli};

fn page() -> String {
    render(Cli::command())
}

#[test]
fn recognizes_the_manpage_topic_in_every_form() {
    for argv in [
        ["adoc", "--help", "manpage"].as_slice(),
        ["adoc", "-h", "manpage"].as_slice(),
        ["adoc", "--help=manpage"].as_slice(),
        ["adoc", "-hmanpage"].as_slice(),
    ] {
        let args: Vec<_> = argv.iter().map(std::ffi::OsString::from).collect();
        assert!(requests_help_topic(&args, "manpage"), "{argv:?}");
        assert!(!requests_help_topic(&args, "syntax"), "{argv:?}");
    }
}

#[test]
fn has_the_usual_sections() {
    let page = page();
    let sections: Vec<&str> = page
        .lines()
        .filter_map(|line| line.strip_prefix(".SH "))
        .collect();
    assert_eq!(
        sections,
        [
            "NAME",
            "SYNOPSIS",
            "DESCRIPTION",
            "OPTIONS",
            "EXAMPLES",
            "ENVIRONMENT",
            "EXIT STATUS"
        ]
    );

    assert!(page.starts_with(&format!(
        ".TH ADOC 1 \"\" \"adoc {}\" \"adoc Manual\"\n",
        env!("CARGO_PKG_VERSION")
    )));
    assert!(page.contains("\nadoc \\- Convert an AsciiDoc document to HTML5\n"));
    assert!(page.contains("\n\\fBadoc\\fR [\\fIOPTION\\fR]... [\\fIFILE\\fR]...\n"));
}

#[test]
fn lists_every_spelling_of_an_option() {
    let page = page();
    for entry in [
        "\\fB\\-o\\fR \\fIFILE\\fR, \\fB\\-\\-out\\-file\\fR=\\fIFILE\\fR, \
         \\fB\\-\\-output\\fR=\\fIFILE\\fR",
        "\\fB\\-e\\fR, \\fB\\-s\\fR, \\fB\\-\\-embedded\\fR, \\fB\\-\\-no\\-header\\-footer\\fR",
        "\\fB\\-\\-failure\\-level\\fR=\\fILEVEL\\fR",
        "\\fB\\-h\\fR, \\fB\\-\\-help\\fR",
    ] {
        assert!(page.contains(&format!("\n.TP\n{entry}\n")), "{entry}");
    }

    // `adoc` rejects `--template-dir`, so the help hides it.
    assert!(!page.contains("\\-\\-template"));
}

#[test]
fn turns_the_end_of_the_help_into_entries() {
    let page = page();
    assert!(page.contains(
        "\n.TP\n\\fBcat document.adoc | adoc\\fR\n\
         Convert AsciiDoc from stdin; write to stdout\n"
    ));
    assert!(page.contains("\n.TP\n\\fB0\\fR\nSuccess\n.TP\n\\fB1\\fR\nAn option is unknown"));
}

// Roff takes a line that starts with a period or an apostrophe as a request, so
// the only such lines are those that the renderer writes.
#[test]
fn has_no_stray_requests() {
    let page = page();
    assert!(page.is_ascii());
    for line in page.lines().filter(|line| line.starts_with(['.', '\''])) {
        let request = line.split(' ').next().unwrap_or_default();
        assert!(
            [".TH", ".SH", ".TP", ".PP", ".IP", ".nh", ".ad"].contains(&request),
            "{line}"
        );
    }
}

#[test]
fn escapes_what_roff_interprets() {
    let command = Command::new("tool")
        .about("A tool")
        .long_about("'tis a\\b ~^\n.TH `x-y` \u{2014} \u{1F600}")
        .arg(Arg::new("name").long("name").help(".name"));
    let page = render(command);

    assert!(
        page.contains(
            "\n.SH DESCRIPTION\n\\(aqtis a\\eb \\(ti\\(ha .TH \\fBx\\-y\\fR \\[u2014] \\[u1F600]\n"
        ),
        "{page}"
    );
    assert!(page.contains("\n\\&.name\n"), "{page}");
}
