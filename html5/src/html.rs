//! Small helpers for assembling HTML output.
//!
//! The parser has already applied inline substitutions to block *content* and
//! *titles* (see [`crate`] module docs), so those strings are emitted verbatim.
//! These helpers only cover the text that this crate itself places into markup:
//! attribute values (ids, class lists) and the occasional literal that has not
//! passed through the parser's substitution pipeline.

/// Escapes `value` for inclusion inside a double-quoted HTML attribute.
///
/// Only the `"` is escaped, because it is the only character that can end the
/// attribute. The parser has already escaped `&`, `<` and `>` in a value that
/// comes from an attribute entry, so escaping them here would do that twice and
/// break a URL such as `http://example.org/?a=1&b=2`. A value that the author
/// writes directly in a block or macro has not been escaped. Its `&`, `<` and
/// `>` stay as they are, as in Asciidoctor, which escapes nothing here.
pub(crate) fn escape_quote(value: &str) -> String {
    value.replace('"', "&quot;")
}

/// Removes the HTML tags from `value`, keeping the text between them.
///
/// Equivalent to replacing Asciidoctor's `XmlSanitizeRx` (`/<[^>]+>/`) with
/// nothing: a `<` with no `>` after it, and an empty `<>`, are kept.
pub(crate) fn strip_tags(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;

    while let Some(start) = rest.find('<') {
        let (text, tag) = rest.split_at(start);
        out.push_str(text);

        match tag.find('>') {
            None => {
                rest = tag;
                break;
            }
            Some(1) => {
                out.push_str("<>");
                rest = &tag[2..];
            }
            Some(end) => rest = &tag[end + 1..],
        }
    }

    out.push_str(rest);
    out
}

/// Builds the ` id="…"` fragment for a block wrapper, or an empty string when
/// the block has no id. The leading space is included so call sites can splice
/// the result directly into an opening tag.
pub(crate) fn id_attribute(id: Option<&str>) -> String {
    match id {
        Some(id) => format!(" id=\"{}\"", escape_quote(id)),
        None => String::new(),
    }
}

/// Builds the ` data-source-line="…"` fragment for a block wrapper, or an empty
/// string when source-location annotation is disabled
/// ([`Options::source_locations`](crate::Options::source_locations), off by
/// default) or the caller passes `None`. The leading space is included so call
/// sites can splice the result directly into an opening tag, matching
/// [`id_attribute`].
pub(crate) fn source_line_attribute(line: Option<usize>) -> String {
    match line {
        Some(line) => format!(" data-source-line=\"{line}\""),
        None => String::new(),
    }
}

/// Builds the ` class="…"` fragment from a base class plus any author-supplied
/// roles, matching Asciidoctor's convention of appending roles as extra
/// classes (e.g. `class="paragraph lead"`). Passing no base and no roles yields
/// an empty string.
pub(crate) fn class_attribute(base: &str, roles: &[&str]) -> String {
    if base.is_empty() && roles.is_empty() {
        return String::new();
    }

    let mut classes = String::new();
    if !base.is_empty() {
        classes.push_str(base);
    }
    for role in roles {
        if !classes.is_empty() {
            classes.push(' ');
        }
        classes.push_str(&escape_quote(role));
    }

    format!(" class=\"{classes}\"")
}

#[cfg(test)]
mod tests {
    use super::{class_attribute, escape_quote, id_attribute, source_line_attribute, strip_tags};

    #[test]
    fn strip_tags_removes_tags_only() {
        assert_eq!(strip_tags("plain &lt;b&gt;"), "plain &lt;b&gt;");
        assert_eq!(
            strip_tags("<a href=\"x\">Ze <b>é</b></a> team"),
            "Ze é team"
        );

        // As with `/<[^>]+>/`, these are not tags.
        assert_eq!(strip_tags("a < b"), "a < b");
        assert_eq!(strip_tags("a <> <i>b</i> > c"), "a <> b > c");
    }

    #[test]
    fn escape_quote_escapes_only_the_quote_character() {
        assert_eq!(
            escape_quote("a &amp; b &lt; c &gt; d \" e"),
            "a &amp; b &lt; c &gt; d &quot; e"
        );
        assert_eq!(escape_quote("plain"), "plain");
    }

    #[test]
    fn id_attribute_formats_present_and_absent() {
        assert_eq!(id_attribute(Some("goals")), " id=\"goals\"");
        assert_eq!(id_attribute(None), "");
    }

    #[test]
    fn source_line_attribute_formats_present_and_absent() {
        assert_eq!(source_line_attribute(Some(42)), " data-source-line=\"42\"");
        assert_eq!(source_line_attribute(None), "");
    }

    #[test]
    fn class_attribute_combines_base_and_roles() {
        assert_eq!(class_attribute("paragraph", &[]), " class=\"paragraph\"");
        assert_eq!(
            class_attribute("paragraph", &["lead", "big"]),
            " class=\"paragraph lead big\""
        );
        assert_eq!(class_attribute("", &["only"]), " class=\"only\"");
        assert_eq!(class_attribute("", &[]), "");
    }
}
