//! Support for the tests of the attributes that hold the built-in labels.

use crate::{convert_with, Options};

/// Checks that each label shows up in the output with its default value, and
/// with another value if its attribute is set.
///
/// A case is the name of the attribute, the default value, a document that uses
/// the label, and the HTML expected, in which `{}` stands for the label.
pub(super) fn check_labels(cases: &[(&str, &str, &str, &str)]) {
    for (name, default, source, expected) in cases {
        let options = Options::new().standalone(true);

        let html = convert_with(source, &options);
        assert!(html.contains(&expected.replace("{}", default)), "{name}");

        let html = convert_with(source, &options.attribute(*name, "Größe 大小"));
        assert!(
            html.contains(&expected.replace("{}", "Größe 大小")),
            "{name}"
        );
    }
}

/// The admonitions, whose labels all work in the same way.
pub(super) const ADMONITIONS: [(&str, &str, &str, &str); 5] = [
    (
        "caution-caption",
        "Caution",
        "CAUTION: a",
        "<div class=\"title\">{}</div>",
    ),
    (
        "important-caption",
        "Important",
        "IMPORTANT: a",
        "<div class=\"title\">{}</div>",
    ),
    (
        "note-caption",
        "Note",
        "NOTE: a",
        "<div class=\"title\">{}</div>",
    ),
    (
        "tip-caption",
        "Tip",
        "TIP: a",
        "<div class=\"title\">{}</div>",
    ),
    (
        "warning-caption",
        "Warning",
        "WARNING: a",
        "<div class=\"title\">{}</div>",
    ),
];

/// The labels in front of a title or in a cross reference.
pub(super) const TITLES_AND_REFERENCES: [(&str, &str, &str, &str); 6] = [
    (
        "appendix-caption",
        "Appendix",
        "[appendix]\n== a",
        ">{} A: a</h2>",
    ),
    (
        "appendix-refsig",
        "Appendix",
        ":xrefstyle: short\n\n<<a>>\n\n[appendix#a]\n== b",
        "<a href=\"#a\">{} A</a>",
    ),
    (
        "example-caption",
        "Example",
        ".a\n====\nb\n====",
        "<div class=\"title\">{} 1. a</div>",
    ),
    (
        "figure-caption",
        "Figure",
        ".a\nimage::b.png[]",
        "<div class=\"title\">{} 1. a</div>",
    ),
    (
        "section-refsig",
        "Section",
        ":sectnums:\n:xrefstyle: full\n\n<<a>>\n\n[#a]\n== b",
        "<a href=\"#a\">{} 1, &#8220;b&#8221;</a>",
    ),
    (
        "table-caption",
        "Table",
        ".a\n|===\n|b\n|===",
        "<caption class=\"title\">{} 1. a</caption>",
    ),
];

/// The labels of the page.
pub(super) const PAGE: [(&str, &str, &str, &str); 5] = [
    (
        "last-update-label",
        "Last updated",
        "a",
        "<div id=\"footer-text\">\n{} ",
    ),
    (
        "toc-title",
        "Table of Contents",
        ":toc:\n\n== a",
        "<div id=\"toctitle\">{}</div>",
    ),
    ("untitled-label", "Untitled", "a", "<title>{}</title>"),
    (
        "version-label",
        "Version",
        "= a\n:revnumber: 2",
        "<div id=\"footer-text\">\n{} 2<br>",
    ),
    (
        "version-label",
        "Version",
        "= a\nb\nv2, 2026-01-01",
        "<div id=\"footer-text\">\n{} 2<br>",
    ),
];

/// The attribute for listings has no default value.
pub(super) fn check_listing_caption() {
    let source = ".a\n----\nb\n----";
    let html = convert_with(source, &Options::new());
    assert!(html.contains("<div class=\"title\">a</div>"));

    let html = convert_with(
        source,
        &Options::new().attribute("listing-caption", "Größe"),
    );
    assert!(html.contains("<div class=\"title\">Größe 1. a</div>"));
}
