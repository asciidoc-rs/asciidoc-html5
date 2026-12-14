//! A helper for comparing the output of two separate standalone conversions.

/// Replaces the timestamp in the footer's "Last updated" line of `html` with a
/// fixed placeholder.
///
/// That line is stamped from the real clock, so two otherwise identical
/// standalone conversions differ whenever they straddle a second boundary.
/// Pass both documents through this function before comparing them.
pub(crate) fn neutralize_datetime(html: &str) -> String {
    const PREFIX: &str = "Last updated ";

    let Some(start) = html.find(PREFIX).map(|index| index + PREFIX.len()) else {
        return html.to_string();
    };

    let end = html[start..]
        .find('\n')
        .map_or(html.len(), |offset| start + offset);

    format!("{}[datetime]{}", &html[..start], &html[end..])
}

#[test]
fn replaces_only_the_timestamp() {
    assert_eq!(
        neutralize_datetime("<p>a</p>\nLast updated 2026-12-14 01:30:52 UTC\n</div>\n"),
        "<p>a</p>\nLast updated [datetime]\n</div>\n"
    );
}

#[test]
fn leaves_html_without_a_timestamp_unchanged() {
    assert_eq!(neutralize_datetime("<p>a</p>\n"), "<p>a</p>\n");
}
