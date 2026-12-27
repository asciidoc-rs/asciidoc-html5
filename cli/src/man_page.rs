//! The `adoc(1)` manual page that `adoc --help manpage` prints.
//!
//! The page is built from the same definition of the command line that clap
//! parses with and prints `--help` from, so the options that it lists are
//! always those that this version of `adoc` accepts.

use std::fmt::Write as _;

use clap::{builder::StyledStr, Arg, Command};

/// Renders the manual page for `command` in the roff format that `man` reads.
pub(crate) fn render(mut command: Command) -> String {
    // This adds the options that clap provides, such as `--help`.
    command.build();

    let name = command.get_name();
    let mut page = format!(
        ".TH {} 1 \"\" \"{} {}\" \"{} Manual\"\n",
        name.to_uppercase(),
        name,
        escape(command.get_version().unwrap_or_default()),
        name
    );

    // Align text to the left and don't hyphenate, so that option names and
    // examples keep the form in which they are typed.
    page.push_str(".nh\n.ad l\n.SH NAME\n");

    let about = plain(command.get_about());
    page.push_str(&format!(
        "{name} \\- {}\n",
        inline(about.trim_end_matches('.'))
    ));

    page.push_str(&format!(".SH SYNOPSIS\n\\fB{name}\\fR [\\fIOPTION\\fR]...",));
    for operand in command.get_positionals() {
        let _ = write!(page, " [\\fI{}\\fR]...", escape(&value_name(operand)));
    }
    page.push_str("\n.SH DESCRIPTION\n");
    paragraphs(&mut page, &plain(command.get_long_about()), ".PP");

    for operand in command.get_positionals() {
        let _ = writeln!(page, ".TP\n\\fI{}\\fR", escape(&value_name(operand)));
        paragraphs(&mut page, &help(operand), ".IP");
    }

    page.push_str(".SH OPTIONS\n");
    for option in listed_options(&command) {
        let value = value_name(option);
        let names: Vec<String> = option_names(option)
            .iter()
            .map(|name| match (value.is_empty(), name.starts_with("--")) {
                (true, _) => format!("\\fB{}\\fR", escape(name)),
                (_, true) => format!("\\fB{}\\fR=\\fI{}\\fR", escape(name), escape(&value)),
                (_, false) => format!("\\fB{}\\fR \\fI{}\\fR", escape(name), escape(&value)),
            })
            .collect();
        let _ = writeln!(page, ".TP\n{}", names.join(", "));
        paragraphs(&mut page, &help(option), ".IP");
    }

    page.push_str(".PP\n");
    after_help(&mut page, &plain(command.get_after_long_help()));
    page
}

/// The options that the help lists, in its order.
pub(crate) fn listed_options(command: &Command) -> impl Iterator<Item = &Arg> {
    command
        .get_arguments()
        .filter(|arg| !arg.is_positional() && !arg.is_hide_set())
}

/// Every documented spelling of `option`, with its dashes: the short names,
/// then the long ones.
pub(crate) fn option_names(option: &Arg) -> Vec<String> {
    let short = option.get_short_and_visible_aliases().unwrap_or_default();
    let long = option.get_long_and_visible_aliases().unwrap_or_default();

    short
        .iter()
        .map(|name| format!("-{name}"))
        .chain(long.iter().map(|name| format!("--{name}")))
        .collect()
}

/// The placeholder for the value of `arg`, which is empty if it takes none.
pub(crate) fn value_name(arg: &Arg) -> String {
    if !arg.get_action().takes_values() {
        return String::new();
    }

    let names = arg.get_value_names().unwrap_or_default();
    names.iter().map(|name| name.as_str()).collect()
}

/// The full description of `arg`.
fn help(arg: &Arg) -> String {
    plain(arg.get_long_help().or_else(|| arg.get_help()))
}

fn plain(text: Option<&StyledStr>) -> String {
    text.map(ToString::to_string).unwrap_or_default()
}

/// Appends `text`, whose paragraphs are separated by blank lines, with the
/// macro `separator` between them.
fn paragraphs(page: &mut String, text: &str, separator: &str) {
    for (index, paragraph) in text.split("\n\n").enumerate() {
        if index > 0 {
            page.push_str(separator);
            page.push('\n');
        }
        page.push_str(&inline(paragraph));
        page.push('\n');
    }
}

/// Appends the text that follows the options in the help.
///
/// A line that ends with a colon starts a section. A line in it that is
/// indented by two spaces is an entry: a term, at least two spaces, and a
/// description, which goes on in the lines that are indented further.
fn after_help(page: &mut String, text: &str) {
    for line in text.lines().filter(|line| !line.is_empty()) {
        if let Some(entry) = line.strip_prefix("  ") {
            match entry.split_once("  ") {
                Some((term, description)) if !term.is_empty() => {
                    let _ = writeln!(
                        page,
                        ".TP\n\\fB{}\\fR\n{}",
                        escape(term),
                        inline(description.trim_start())
                    );
                }
                _ => {
                    let _ = writeln!(page, "{}", inline(entry.trim_start()));
                }
            }
        } else if let Some(title) = line.strip_suffix(':') {
            let _ = writeln!(page, ".SH {}", escape(&title.to_uppercase()));
        } else {
            let _ = writeln!(page, "{}", inline(line));
        }
    }
}

/// Escapes `text` and sets what is between backticks in bold.
fn inline(text: &str) -> String {
    let mut result = String::new();
    for (index, part) in text.split('`').enumerate() {
        if index % 2 == 0 {
            result.push_str(&escape(part));
        } else {
            let _ = write!(result, "\\fB{}\\fR", escape(part));
        }
    }

    // At the start of a line, these would make it a request.
    if result.starts_with(['.', '\'']) {
        result.insert_str(0, "\\&");
    }
    result
}

/// Escapes the characters of `text` that roff would interpret or replace, and
/// those that are not ASCII, whose encoding it would have to guess.
fn escape(text: &str) -> String {
    let mut result = String::new();
    for character in text.chars() {
        match character {
            '\\' => result.push_str("\\e"),
            '-' => result.push_str("\\-"),
            '\'' => result.push_str("\\(aq"),
            '^' => result.push_str("\\(ha"),
            '~' => result.push_str("\\(ti"),

            // A line break in the source would allow a request after it.
            '\n' => result.push(' '),
            _ if character.is_ascii() => result.push(character),
            _ => {
                let _ = write!(result, "\\[u{:04X}]", u32::from(character));
            }
        }
    }
    result
}
