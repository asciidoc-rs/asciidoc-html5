//! Filesystem-backed resolution of SVG images embedded inline (`opts=inline`),
//! anchored at a base directory and confined by the [safe mode](crate::SafeMode).
//!
//! An `opts=inline` SVG image embeds the SVG file's *contents* directly into
//! the output as an `<svg>` element. The two macro forms reach the filesystem
//! differently:
//!
//! * The **inline** form (`image:diagram.svg[opts=inline]`) is handled by
//!   `asciidoc-parser`, which parses the macro and prepares the embedded markup
//!   but delegates reading the SVG file to an [`SvgFileHandler`]. This module's
//!   [`FsSvgFileHandler`] supplies one.
//! * The **block** form (`image::diagram.svg[opts=inline]`) is rendered by this
//!   crate's own renderer, which reads the file through the shared
//!   [`FileReader::read_svg`] and prepares the contents with
//!   [`prepare_inline_svg`] — a hand port of Asciidoctor's `read_svg_contents`.
//!
//! Both paths resolve the target against the document's base directory (the
//! target already carries any `imagesdir` prefix) and, under the `safe` and
//! `server` safe modes, refuse to escape it — the same jail the
//! [include handler](crate::include_handler) enforces — and normalize the file
//! contents the way Asciidoctor's `read_contents` does (see
//! [`normalize_source`]).
//!
//! The parser only renders the `inline` (and `interactive`) SVG modes below
//! [`SafeMode::Secure`](crate::SafeMode::Secure); at `secure` an SVG image renders as an ordinary
//! `<img>` without consulting any handler, so this handler is only ever asked
//! to resolve a target under `unsafe`, `safe`, or `server`. When no handler is
//! registered, or it cannot read the file, the SVG degrades to its alt text
//! (`<span class="alt">…</span>`), matching Ruby Asciidoctor.

use asciidoc_parser::parser::{SvgContext, SvgFileHandler};

use crate::file_reader::FileReader;

/// Reads inline SVG images from the filesystem, anchored at a base directory
/// and honoring the safe mode's jail (the same one [`FsIncludeFileHandler`]
/// enforces).
///
/// The parser hands each resolved image target (`diagram.svg`,
/// `images/circle.svg`, …) to [`resolve_svg`], which reads it with
/// [`FileReader::read_svg`]. Under [`SafeMode::Safe`] and [`SafeMode::Server`]
/// an absolute or climbing target is recovered back inside the base directory,
/// so reads never escape it; under [`SafeMode::Unsafe`] there is no such
/// restriction.
///
/// [`FsIncludeFileHandler`]: crate::include_handler::FsIncludeFileHandler
/// [`resolve_svg`]: SvgFileHandler::resolve_svg
/// [`SafeMode::Safe`]: crate::SafeMode::Safe
/// [`SafeMode::Server`]: crate::SafeMode::Server
/// [`SafeMode::Unsafe`]: crate::SafeMode::Unsafe
#[derive(Debug)]
pub(crate) struct FsSvgFileHandler(pub(crate) FileReader);

impl SvgFileHandler for FsSvgFileHandler {
    fn resolve_svg(&self, context: &SvgContext<'_>) -> Option<String> {
        self.0.read_svg(context.target())
    }
}

/// Normalizes the `content` of an SVG or docinfo file the way Asciidoctor's
/// `read_contents` with `normalize: true` does: strip a leading UTF-8 BOM, drop
/// trailing whitespace from every line (Ruby's `rstrip`, which also folds
/// `\r\n` to `\n`), and join the lines with `\n` — leaving no trailing newline.
///
/// This keeps the embedded `<svg>` free of the trailing newline a real file
/// carries (which the parser and [`prepare_inline_svg`] do not strip on their
/// own), so the output matches Asciidoctor for both inline and block images.
pub(crate) fn normalize_source(content: &str) -> String {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    content
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Prepares SVG file `svg` contents for embedding inline in a *block* image
/// (`image::…[opts=inline]`), porting Asciidoctor's `read_svg_contents`.
///
/// The **inline** `image:` form needs none of this — `asciidoc-parser` does the
/// equivalent preparation itself before embedding what [`FileReader::read_svg`]
/// returns. Block images are rendered by this crate instead, so the renderer
/// calls this. Returns `None` for empty contents (so the caller falls back to
/// the alt text). Otherwise:
///
/// * any preamble before the opening `<svg>` tag (an XML declaration or
///   doctype) is stripped, unless the content already starts with `<svg`; and
/// * when the macro supplied a `width` and/or `height`, the opening `<svg>`
///   tag's own `width`, `height`, and `style` attributes are removed and the
///   requested dimensions appended in their place (a unitless HTML value is
///   assumed to be pixels, so it passes straight through).
pub(crate) fn prepare_inline_svg(
    mut svg: String,
    width: Option<&str>,
    height: Option<&str>,
) -> Option<String> {
    if svg.is_empty() {
        return None;
    }

    // Strip anything preceding the opening `<svg>` tag (e.g. `<?xml … ?>` or a
    // `<!DOCTYPE …>`), but only when the content does not already start with
    // the tag, matching Asciidoctor's `SvgPreambleRx` guard.
    if !svg.starts_with("<svg") {
        if let Some(without_preamble) = strip_svg_preamble(&svg) {
            svg = without_preamble.to_string();
        }
    }

    // Rewrite the opening tag's dimensions only when at least one was supplied.
    if let Some((tag, rest)) =
        split_svg_start_tag(&svg).filter(|_| width.is_some() || height.is_some())
    {
        // Drop the tag's existing width/height/style, then close it with the
        // requested dimensions appended (width before height, each when given).
        let mut new_tag = strip_svg_dimension_attrs(tag);

        if let Some(width) = width {
            new_tag.push_str(&format!(r#" width="{width}""#));
        }

        if let Some(height) = height {
            new_tag.push_str(&format!(r#" height="{height}""#));
        }

        svg = format!("{new_tag}>{rest}");
    }

    Some(svg)
}

/// Returns `svg` from its first `<svg` opening tag on — a `<svg` immediately
/// followed by whitespace or `>` — or `None` when the content has none.
///
/// Everything before that tag is the preamble that Asciidoctor's
/// `SvgPreambleRx` (`/\A.*?(?=<svg[\s>])/`) matches.
fn strip_svg_preamble(svg: &str) -> Option<&str> {
    svg.match_indices("<svg")
        .filter_map(|(index, _)| svg.get(index..))
        .find(|rest| {
            rest.strip_prefix("<svg").is_some_and(|after_name| {
                after_name.starts_with(|c: char| c == '>' || c.is_whitespace())
            })
        })
}

/// Splits `svg` around the `>` that ends the opening `<svg …>` tag at its very
/// start, or returns `None` when the content does not begin with one.
///
/// Ports Asciidoctor's `SvgStartTagRx` (`/\A<svg(?:\s[^>]*)?>/`): the tag is
/// `<svg` followed either directly by `>` or by whitespace, then the run of
/// attribute characters up to the first `>`.
fn split_svg_start_tag(svg: &str) -> Option<(&str, &str)> {
    svg.split_once('>').filter(|(tag, _)| {
        tag.strip_prefix("<svg")
            .is_some_and(|attrs| attrs.is_empty() || attrs.starts_with(char::is_whitespace))
    })
}

/// Removes every `width`, `height`, and `style` attribute (each with its
/// leading whitespace and quoted value) from an SVG opening `tag`.
///
/// Ports Asciidoctor's `DimensionAttributeRx` gsub
/// (`/\s(?:width|height|style)=(["'])CC_ANY*?\1/`): a single leading whitespace
/// character, the attribute name, `=`, and a single- or double-quoted value up
/// to its matching closing quote.
fn strip_svg_dimension_attrs(tag: &str) -> String {
    let mut result = String::with_capacity(tag.len());
    let mut chars = tag.chars();

    loop {
        if let Some(rest) = strip_dimension_attr(chars.as_str()) {
            chars = rest.chars();
        } else if let Some(ch) = chars.next() {
            result.push(ch);
        } else {
            return result;
        }
    }
}

/// If `tag` begins with a ` width="…"`, ` height="…"`, or ` style="…"`
/// attribute (single- or double-quoted), returns what follows its closing
/// quote; otherwise `None`.
fn strip_dimension_attr(tag: &str) -> Option<&str> {
    // Exactly one leading whitespace character, matching the regex's `\s`.
    let attr = tag.strip_prefix(char::is_whitespace)?;

    // One of the dimension attribute names, immediately followed by `=`.
    let value = ["width=", "height=", "style="]
        .into_iter()
        .find_map(|name| attr.strip_prefix(name))?;

    // A quote, then everything up to its next occurrence (the lazy `CC_ANY*?`).
    let (_, rest) = ['"', '\'']
        .into_iter()
        .find_map(|quote| value.strip_prefix(quote)?.split_once(quote))?;
    Some(rest)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        sync::{
            atomic::{AtomicU64, Ordering},
            Arc,
        },
    };

    use asciidoc_parser::SafeMode;

    use crate::file_reader::FileReader;

    /// Writes `files` (name → content) into a fresh temp directory and returns
    /// its canonical path, so the handler's jail comparisons share one absolute
    /// form with the paths it resolves.
    ///
    /// The directory name is made unique with a process-wide atomic counter
    /// (the process id keeps it distinct across concurrent test binaries), so
    /// callers passing the same `files` do not collide.
    fn scratch(files: &[(&str, &str)]) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);

        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("adoc-svg-{}-{unique}", std::process::id()));
        fs::create_dir_all(&dir).expect("create scratch dir");
        for (name, content) in files {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create subdir");
            }
            fs::write(path, content).expect("write scratch file");
        }
        dir.canonicalize().expect("canonicalize scratch dir")
    }

    /// Resolves `target` the way [`FsSvgFileHandler`] anchored at `dir` under
    /// `safe` would.
    ///
    /// [`SvgFileHandler::resolve_svg`] takes an
    /// [`SvgContext`](asciidoc_parser::parser::SvgContext), which is built
    /// from a [`RenderContext`](asciidoc_parser::parser::RenderContext) that
    /// only the parser can construct, so these tests drive the reading path the
    /// impl delegates to instead. The impl is that delegation and nothing
    /// else; the wiring itself is covered end to end by the inline-SVG
    /// rendering tests.
    ///
    /// [`FsSvgFileHandler`]: super::FsSvgFileHandler
    /// [`SvgFileHandler::resolve_svg`]:
    ///     asciidoc_parser::parser::SvgFileHandler::resolve_svg
    fn resolve_svg(dir: &std::path::Path, safe: SafeMode, target: &str) -> Option<String> {
        FileReader::new(Some(dir.to_path_buf()), safe, false, Arc::default()).read_svg(target)
    }

    #[test]
    fn reads_an_svg_from_the_base_directory_verbatim() {
        let dir = scratch(&[("circle.svg", "<svg><circle/></svg>")]);

        let got = resolve_svg(&dir, SafeMode::Server, "circle.svg");

        assert_eq!(got.as_deref(), Some("<svg><circle/></svg>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_an_svg_under_an_imagesdir_prefix() {
        // The target the parser passes is already `imagesdir`-prefixed, so a
        // subdirectory in the target resolves under the base directory.
        let dir = scratch(&[("images/circle.svg", "<svg/>")]);

        let got = resolve_svg(&dir, SafeMode::Server, "images/circle.svg");

        assert_eq!(got.as_deref(), Some("<svg/>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_resolves_to_none() {
        let dir = scratch(&[]);

        let got = resolve_svg(&dir, SafeMode::Server, "absent.svg");

        assert_eq!(got, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_jailed_climbing_target_is_clamped_to_the_base() {
        // Under `server`, a target that tries to climb out with `..` has the
        // climb clamped at the base directory: `../../circle.svg` folds to
        // `circle.svg` inside the base, so the in-base file is read.
        let dir = scratch(&[("circle.svg", "<svg/>")]);

        let got = resolve_svg(&dir, SafeMode::Server, "../../circle.svg");

        assert_eq!(got.as_deref(), Some("<svg/>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_jailed_absolute_target_cannot_escape_the_base() {
        // Under `server`, an absolute target pointing outside the base is
        // recovered relative to the base (never read as-is), so the outside
        // file is not reachable.
        let base = scratch(&[]);
        let other = scratch(&[("secret.svg", "<svg/>")]);

        let got = resolve_svg(
            &base,
            SafeMode::Server,
            other.join("secret.svg").to_str().unwrap(),
        );

        assert_eq!(got, None);
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn an_unsafe_absolute_target_is_honored() {
        // Without a jail (`unsafe`), an absolute target is used as-is, so a
        // file outside the base directory is read.
        let base = scratch(&[]);
        let other = scratch(&[("secret.svg", "<svg>OUTSIDE</svg>")]);

        let got = resolve_svg(
            &base,
            SafeMode::Unsafe,
            other.join("secret.svg").to_str().unwrap(),
        );

        assert_eq!(got.as_deref(), Some("<svg>OUTSIDE</svg>"));
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&other);
    }

    // A real on-disk SVG carries a trailing newline; normalization drops it, so
    // the embedded `<svg>` matches Asciidoctor whichever macro form read it.
    #[test]
    fn reads_normalize_the_trailing_newline_away() {
        let dir = scratch(&[("circle.svg", "<svg><circle/></svg>\n")]);

        let got = resolve_svg(&dir, SafeMode::Server, "circle.svg");

        assert_eq!(got.as_deref(), Some("<svg><circle/></svg>"));
        let _ = fs::remove_dir_all(&dir);
    }

    // A file that is empty (or only whitespace) after normalization resolves to
    // `None`, so the SVG falls back to its alt text rather than embedding "".
    #[test]
    fn an_empty_file_resolves_to_none() {
        let dir = scratch(&[("blank.svg", "   \n")]);

        let got = resolve_svg(&dir, SafeMode::Server, "blank.svg");

        assert_eq!(got, None);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Coverage of the block-image content preparation (Asciidoctor's
    /// `read_svg_contents`): preamble stripping, dimension rewriting, and the
    /// regex-free helpers that back them.
    mod prepare {
        use super::super::{
            normalize_source, prepare_inline_svg, split_svg_start_tag, strip_dimension_attr,
            strip_svg_dimension_attrs, strip_svg_preamble,
        };

        const SAMPLE: &str = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            "\n",
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500" style="fill:red" viewBox="0 0 500 500"><circle cx="250" cy="250" r="200"/></svg>"#,
        );

        // `normalize_source` drops a leading BOM, `rstrip`s each line, folds
        // CRLF to LF, and leaves no trailing newline — Asciidoctor's
        // `normalize: true`.
        #[test]
        fn normalize_source_matches_asciidoctor() {
            assert_eq!(
                normalize_source("\u{feff}<?xml?>  \r\n<svg>x</svg>\n"),
                "<?xml?>\n<svg>x</svg>"
            );
            assert_eq!(normalize_source(""), "");
            assert_eq!(normalize_source("\n"), "");
        }

        // Empty contents yield `None`, so the block image falls back to its alt
        // text (Asciidoctor's `return if svg.empty?`).
        #[test]
        fn empty_contents_are_none() {
            assert_eq!(prepare_inline_svg(String::new(), None, None), None);
        }

        // With no dimensions supplied, only the XML preamble is stripped; the
        // opening tag (width/height/style/viewBox) is preserved verbatim.
        #[test]
        fn no_dimensions_strips_only_the_preamble() {
            let out = prepare_inline_svg(SAMPLE.to_string(), None, None).unwrap();
            assert_eq!(
                out,
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="500" height="500" style="fill:red" viewBox="0 0 500 500"><circle cx="250" cy="250" r="200"/></svg>"#
            );
        }

        // A supplied width strips the tag's width/height/style and appends the
        // requested width, preserving the required viewBox.
        #[test]
        fn width_replaces_the_tag_dimensions() {
            let out = prepare_inline_svg(SAMPLE.to_string(), Some("300"), None).unwrap();
            assert_eq!(
                out,
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 500 500" width="300"><circle cx="250" cy="250" r="200"/></svg>"#
            );
        }

        // A width and height both append after the stripped dimensions, in
        // order.
        #[test]
        fn width_and_height_both_append() {
            let out = prepare_inline_svg(SAMPLE.to_string(), Some("300"), Some("200")).unwrap();
            assert_eq!(
                out,
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 500 500" width="300" height="200"><circle cx="250" cy="250" r="200"/></svg>"#
            );
        }

        // Content already starting with `<svg` is not preamble-stripped, and a
        // lone height is honored just like a lone width.
        #[test]
        fn height_only_and_no_preamble() {
            let svg = r#"<svg width="10" viewBox="0 0 4 4"><rect/></svg>"#.to_string();
            let out = prepare_inline_svg(svg, None, Some("7")).unwrap();
            assert_eq!(out, r#"<svg viewBox="0 0 4 4" height="7"><rect/></svg>"#);
        }

        #[test]
        fn strip_svg_preamble_finds_the_opening_tag() {
            assert_eq!(strip_svg_preamble("<?xml?>\n<svg >"), Some("<svg >"));
            assert_eq!(strip_svg_preamble("<svg>"), Some("<svg>"));
            // A `<svgfoo` that is not a real tag is skipped for a later one.
            assert_eq!(strip_svg_preamble("<svgfoo><svg>"), Some("<svg>"));
            assert_eq!(strip_svg_preamble("no tag here"), None);
        }

        #[test]
        fn split_svg_start_tag_matches_the_opening_tag() {
            assert_eq!(split_svg_start_tag("<svg>rest"), Some(("<svg", "rest")));
            assert_eq!(
                split_svg_start_tag(r#"<svg a="1">rest"#),
                Some((r#"<svg a="1""#, "rest"))
            );
            // `<svgfoo>` is not an opening `<svg>` tag (no whitespace or `>`).
            assert_eq!(split_svg_start_tag("<svgfoo>"), None);
            assert_eq!(split_svg_start_tag("nope"), None);
        }

        #[test]
        fn strip_svg_dimension_attrs_removes_dimensions_only() {
            assert_eq!(
                strip_svg_dimension_attrs(
                    r#"<svg width="1" viewBox="0 0 2 2" height='3' style="x">"#
                ),
                r#"<svg viewBox="0 0 2 2">"#
            );
            // Nothing to strip leaves the tag untouched.
            assert_eq!(
                strip_svg_dimension_attrs(r#"<svg viewBox="0 0 2 2">"#),
                r#"<svg viewBox="0 0 2 2">"#
            );
        }

        #[test]
        fn strip_dimension_attr_boundaries() {
            // Strips the leading ` width="1"` and nothing after it.
            assert_eq!(
                strip_dimension_attr(r#" width="1" x="2""#),
                Some(r#" x="2""#)
            );
            // A non-dimension attribute does not match.
            assert_eq!(strip_dimension_attr(r#" x="2""#), None);
            // Without leading whitespace, no match.
            assert_eq!(strip_dimension_attr(r#"width="1""#), None);
            // An opening quote with no closing quote does not match (the value
            // scan runs off the end), so a malformed tag is left intact rather
            // than swallowing the rest of the string.
            assert_eq!(strip_dimension_attr(r#" width="unclosed"#), None);
            // A value character that is not a quote after `name=` does not
            // match.
            assert_eq!(strip_dimension_attr(r#" width=bare"#), None);
        }

        // A malformed opening tag whose `width` has no closing quote is left
        // untouched by the strip: no attribute matches, so nothing is removed.
        #[test]
        fn strip_svg_dimension_attrs_leaves_an_unterminated_value() {
            let tag = r#"<svg width="oops>"#;
            assert_eq!(strip_svg_dimension_attrs(tag), tag);
        }
    }
}
