use clap::CommandFactory as _;

use crate::{
    man_page::{listed_options, option_names, render},
    tests::sdd::*,
    Cli,
};

track_file!("ref/asciidoctor/docs/modules/cli/pages/options.adoc");

// Asciidoctor's "CLI Options" page only refers to the option catalog in the
// `asciidoctor(1)` man page. The `adoc(1)` manual page has the catalog of this
// crate's command.

non_normative!(
    r#"
= CLI Options

"#
);

#[test]
fn the_manual_page_has_the_options() {
    verifies!(
        r#"
See xref:man1/asciidoctor.adoc#options[`asciidoctor` options].
"#
    );

    let page = render(Cli::command());
    let (_, options) = page.split_once("\n.SH OPTIONS\n").expect("the options");
    for option in listed_options(&Cli::command()) {
        for name in option_names(option) {
            let name = name.replace('-', "\\-");
            assert!(options.contains(&format!("\\fB{name}\\fR")), "{name}");
        }
    }
}
