//! Resolution of the `copycss` behavior: deciding which stylesheet (if any)
//! should be copied next to the rendered HTML, and gathering its contents.
//!
//! Under Asciidoctor, `copycss` is a pure *file side effect* that runs after
//! rendering, only when the output is written to a file: it never changes the
//! HTML. When the stylesheet is *linked* (rather than embedded), `copycss`
//! writes the linked stylesheet file into the output directory so the HTML's
//! `<link>` resolves. The default stylesheet is written under the public name
//! `asciidoctor.css`; a custom stylesheet mirrors its `stylesdir` web path.
//!
//! `copycss` is set by default under the `unsafe` and `safe` modes, so a copy
//! happens there unless a document `:!copycss:` (or an API unset) disables it.
//! Under `server` it is locked unset unless the caller sets it through the API,
//! so a document cannot trigger the copy. Under `secure` the stylesheet is
//! linked but never copied, matching Asciidoctor, which copies only when
//! converting below `secure`. When the `stylesheet` attribute is unset
//! outright, `linkcss` and `copycss` are both ignored.
//!
//! This module produces the *plan* — a destination path relative to the output
//! directory and the CSS to write there. Performing the write is the caller's
//! job, through an [`AssetWriter`](crate::AssetWriter); the library never
//! chooses the output directory.

use std::path::{Component, Path, PathBuf};

use asciidoc_parser::{document::InterpretedValue, SafeMode};

use crate::{
    attributes::Attributes,
    include_handler,
    options::Options,
    renderer::{
        attribute_str, custom_stylesheet_value, links_stylesheet, looks_like_uri, resolve_web_path,
        stylesheet_disabled, DEFAULT_STYLESHEET, DEFAULT_STYLESHEET_NAME,
    },
};

/// A stylesheet the converter should copy next to the HTML it produces, under
/// the `copycss` attribute.
pub(crate) struct StylesheetCopy {
    /// Where to write the stylesheet, relative to the output directory — the
    /// same location the HTML's `<link>` references.
    pub(crate) dest: StylesheetDest,

    /// The CSS to write there: the embedded default stylesheet, or a custom
    /// stylesheet read from disk.
    pub(crate) content: String,
}

/// The destination of a [`StylesheetCopy`].
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum StylesheetDest {
    /// A relative path that stays within the output directory.
    Inside(PathBuf),

    /// An absolute path, or a relative one that climbs out of the output
    /// directory. Only planned under the `unsafe` safe mode.
    Outside(PathBuf),
}

/// Computes the [`StylesheetCopy`] the document calls for, or `None` when no
/// stylesheet should be copied.
///
/// A copy happens only when converting below the `secure` safe mode, with the
/// stylesheet *linked*, `copycss` enabled, and the `stylesheet` attribute not
/// disabled — matching Asciidoctor. A custom stylesheet that is a URI (or lives
/// under a URI `stylesdir`), or whose source cannot be read, yields `None`. So
/// does a destination outside the output directory, except under `unsafe`.
pub(crate) fn stylesheet_copy(
    attributes: &Attributes<'_>,
    options: &Options,
) -> Option<StylesheetCopy> {
    // Asciidoctor copies the stylesheet only when converting below `secure`;
    // under `secure` the stylesheet is linked but never copied. This safe-mode
    // gate — not the attribute — is what keeps `secure` from copying, even when
    // the API sets `copycss`.
    if options.safe_mode_or_default() >= SafeMode::Secure {
        return None;
    }

    // A disabled stylesheet ignores `linkcss`/`copycss` entirely; otherwise the
    // copy is gated on the stylesheet being linked and `copycss` being enabled.
    if stylesheet_disabled(attributes)
        || !links_stylesheet(attributes)
        || !copycss_enabled(attributes)
    {
        return None;
    }

    let stylesdir = attribute_str(attributes, "stylesdir").unwrap_or_default();

    match custom_stylesheet_value(attributes) {
        // The default stylesheet: write the embedded `asciidoctor.css` at the
        // same `stylesdir` web path the head links it under (so with no
        // `stylesdir` it lands at the output root as `asciidoctor.css`).
        None => Some(StylesheetCopy {
            dest: stylesheet_dest(options, DEFAULT_STYLESHEET_NAME, &stylesdir)?,
            // Match Asciidoctor's `Stylesheets#primary_stylesheet_data`, which
            // `rstrip`s the embedded CSS, so the copied `asciidoctor.css` has
            // no trailing newline — mirroring the `<style>` embed path.
            content: DEFAULT_STYLESHEET.trim_end().to_string(),
        }),

        // A custom stylesheet: mirror its web path and read its bytes.
        Some(stylesheet) => custom_stylesheet_copy(attributes, options, &stylesheet, &stylesdir),
    }
}

/// Whether `copycss` is enabled: set (with or without a value) rather than
/// unset. A `copycss=<path>` value counts as enabled — the path additionally
/// names where the stylesheet is read from (see [`read_override`]). A bare
/// `:copycss!:`, or `copycss` never set, is disabled.
fn copycss_enabled(attributes: &Attributes<'_>) -> bool {
    matches!(
        &*attributes.value("copycss"),
        InterpretedValue::Set | InterpretedValue::Value(_)
    )
}

/// The plan for copying a *custom* linked stylesheet: its destination web path
/// (relative to the output directory) paired with the CSS read from its source.
fn custom_stylesheet_copy(
    attributes: &Attributes<'_>,
    options: &Options,
    stylesheet: &str,
    stylesdir: &str,
) -> Option<StylesheetCopy> {
    // A URI stylesheet (or styles directory) is a complete remote reference,
    // not a local file to copy — matching Asciidoctor, which skips it.
    if looks_like_uri(stylesheet) || looks_like_uri(stylesdir) {
        return None;
    }

    let dest = stylesheet_dest(options, stylesheet, stylesdir)?;

    // The source defaults to `stylesheet` itself, resolved against the base
    // directory, but `copycss=<path>` overrides where the bytes are read from.
    // As in Asciidoctor, `stylesdir` plays no part: it names where the copy
    // goes, not where it comes from. (An *embedded* stylesheet, by contrast, is
    // read from `stylesdir`.)
    let target = read_override(attributes).unwrap_or_else(|| stylesheet.to_string());
    let content = read_source(options, &target)?;

    Some(StylesheetCopy { dest, content })
}

/// The read-from path a `copycss=<path>` value names, or `None` for a bare
/// `copycss` (set with no value). This lets a document copy a stylesheet from
/// one location while linking it under another — Asciidoctor's "copy/link
/// split".
fn read_override(attributes: &Attributes<'_>) -> Option<String> {
    match attributes.value("copycss").into_owned() {
        InterpretedValue::Value(path) if !path.is_empty() => Some(path),
        _ => None,
    }
}

/// Reads the stylesheet source at `target`, resolving it against the base
/// directory and confining the read to the safe mode's jail — the same
/// machinery that reads an `include::` target or an embedded stylesheet.
/// Returns `None` when there is no base directory to anchor the read or the
/// file cannot be read.
fn read_source(options: &Options, target: &str) -> Option<String> {
    let base_dir = options.effective_base_dir()?;
    let safe = options.safe_mode_or_default();

    let path = include_handler::resolve(&base_dir, safe, None, target);

    // A stylesheet source only needs its content; a missing, unreadable, or
    // non-UTF-8 file is simply unavailable here.
    match include_handler::read_confined(&base_dir, safe, &path) {
        include_handler::ReadOutcome::Read(content) => Some(content),
        include_handler::ReadOutcome::NotFound
        | include_handler::ReadOutcome::NotReadable
        | include_handler::ReadOutcome::NotDecodable => None,
    }
}

/// Where to copy `stylesheet`: the path the head links to, relative to the
/// output directory.
///
/// Returns `None` when the stylesheet is remote, or when its path is absolute
/// or climbs out of the output directory and the safe mode confines writes to
/// it. Asciidoctor follows such a path only under `unsafe`; in its other modes
/// it relocates the copy to somewhere the HTML does not link to, which is not
/// worth reproducing.
///
/// The link holds the value as the parser gives it, with the special characters
/// of an attribute entry escaped, and a browser decodes them. So they are
/// decoded here as well. Asciidoctor does not do that, so with
/// `:stylesdir: a&b` its page does not find the copy.
fn stylesheet_dest(options: &Options, stylesheet: &str, stylesdir: &str) -> Option<StylesheetDest> {
    if looks_like_uri(stylesheet) || looks_like_uri(stylesdir) {
        return None;
    }

    let stylesheet = unescape_specialchars(stylesheet);
    let stylesdir = unescape_specialchars(stylesdir);

    match classify_path(&stylesheet, &stylesdir)? {
        StylesheetDest::Outside(_) if include_handler::jailed(options.safe_mode_or_default()) => {
            None
        }
        dest => Some(dest),
    }
}

/// Reverses the parser's `specialcharacters` substitution.
fn unescape_specialchars(value: &str) -> String {
    // `&amp;` comes last, so that `&amp;lt;` gives `&lt;`.
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Classifies `stylesheet` in the directory `stylesdir` by whether it stays
/// within the output directory, or returns `None` when the path is empty.
///
/// This is the path the head links to, except that the link encodes spaces and
/// keeps repeated slashes. A Windows drive path (`C:/…`) looks relative, so
/// that is checked for separately.
fn classify_path(stylesheet: &str, stylesdir: &str) -> Option<StylesheetDest> {
    let resolved = resolve_web_path(stylesheet, stylesdir);

    // A leading `//` names a host (in a UNC path).
    let (root, rest) = if let Some(rest) = resolved.strip_prefix("//") {
        ("//", rest)
    } else if let Some(rest) = resolved.strip_prefix('/') {
        ("/", rest)
    } else {
        ("", resolved.strip_prefix("./").unwrap_or(&resolved))
    };

    let segments: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();

    let path = PathBuf::from(format!("{root}{}", segments.join("/")));
    if !root.is_empty() || segments.first() == Some(&"..") {
        return Some(StylesheetDest::Outside(path));
    }

    if segments.is_empty() {
        return None;
    }

    Some(if has_drive_prefix(&path) {
        StylesheetDest::Outside(path)
    } else {
        StylesheetDest::Inside(path)
    })
}

/// Whether `path` begins with a Windows drive or other path prefix. Always
/// `false` on other platforms, where `C:` is an ordinary directory name.
fn has_drive_prefix(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(_)))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::{
        attributes::Attributes,
        copycss::{stylesheet_copy, StylesheetDest},
        options::Options,
        renderer::DEFAULT_STYLESHEET,
        SafeMode,
    };

    /// Parses `source` under `options` and returns the copy plan as
    /// `(dest-with-forward-slashes, content)`, so expectations read the same on
    /// every platform.
    fn plan(source: &str, options: &Options) -> Option<(String, String)> {
        // Only a standalone document has a stylesheet by default.
        let options = &options.clone().standalone(true);
        let mut parser = options.apply(asciidoc_parser::Parser::default());
        let document = parser.parse(source);
        stylesheet_copy(&Attributes::of(&document), options).map(|copy| {
            let (StylesheetDest::Inside(dest) | StylesheetDest::Outside(dest)) = copy.dest;
            (dest.to_string_lossy().replace('\\', "/"), copy.content)
        })
    }

    // With `linkcss` and `copycss` set, the default stylesheet is copied as
    // `asciidoctor.css` with the embedded default CSS as its content.
    // Asciidoctor `rstrip`s that CSS, so the copy carries no trailing
    // newline.
    #[test]
    fn default_stylesheet_is_copied_as_asciidoctor_css() {
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss")
            .set_attribute("copycss");
        let (dest, content) = plan("= Doc\n\nBody.", &options).expect("a copy");
        assert_eq!(dest, "asciidoctor.css");
        assert_eq!(content, DEFAULT_STYLESHEET.trim_end());
        assert!(!content.ends_with('\n'));
    }

    // The default stylesheet is copied under `stylesdir`, mirroring the web
    // path the head links it at (`./css/asciidoctor.css` ->
    // `css/asciidoctor.css`).
    #[test]
    fn default_stylesheet_honors_stylesdir() {
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss")
            .set_attribute("copycss")
            .attribute("stylesdir", "css");
        let (dest, content) = plan("= Doc\n\nBody.", &options).expect("a copy");
        assert_eq!(dest, "css/asciidoctor.css");
        assert_eq!(content, DEFAULT_STYLESHEET.trim_end());
    }

    // The parser escapes the special characters of an attribute entry, and the
    // link holds the escaped value. The copy goes where a browser looks for it.
    #[test]
    fn copy_goes_where_the_escaped_link_points() {
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss")
            .set_attribute("copycss");
        let dest = |header: &str, options: &Options| {
            plan(&format!("= Doc\n{header}\n\nBody."), options).map(|(dest, _)| dest)
        };

        assert_eq!(
            dest(":stylesdir: a&b", &options).as_deref(),
            Some("a&b/asciidoctor.css")
        );
        assert_eq!(
            dest(":stylesdir: <a>", &options).as_deref(),
            Some("<a>/asciidoctor.css")
        );

        // A value that the document itself escapes is decoded once only.
        assert_eq!(
            dest(":stylesdir: a&lt;b", &options).as_deref(),
            Some("a&lt;b/asciidoctor.css")
        );

        // A value set through the API reaches the link unescaped.
        assert_eq!(
            dest("", &options.attribute("stylesdir", "a&b")).as_deref(),
            Some("a&b/asciidoctor.css")
        );
    }

    // Under `secure` the stylesheet is linked but never copied, even though the
    // parser sets `copycss` by default and `linkcss` is on — the safe-mode
    // gate, not the attribute, is what suppresses the copy.
    #[test]
    fn no_copy_under_secure() {
        let options = Options::new().safe_mode(SafeMode::Secure);
        assert!(plan("= Doc\n\nBody.", &options).is_none());
    }

    // Without `linkcss` (the stylesheet is embedded), nothing is copied even
    // when `copycss` is set.
    #[test]
    fn no_copy_when_the_stylesheet_is_embedded() {
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("copycss");
        assert!(plan("= Doc\n\nBody.", &options).is_none());
    }

    // A document `:!copycss:` disables the copy even under a linking safe mode.
    #[test]
    fn document_can_disable_copycss() {
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss");
        assert!(plan("= Doc\n:!copycss:\n\nBody.", &options).is_none());
    }

    // An unset `stylesheet` makes `linkcss`/`copycss` inert: no copy.
    #[test]
    fn no_copy_when_the_stylesheet_is_disabled() {
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss")
            .set_attribute("copycss");
        assert!(plan("= Doc\n:stylesheet!:\n\nBody.", &options).is_none());
    }

    // A custom stylesheet is copied to its `stylesdir` web path, but read from
    // beside the document: `stylesdir` names only the destination.
    #[test]
    fn custom_stylesheet_is_read_from_beside_the_document() {
        let dir = scratch(
            "custom",
            &[
                ("theme.css", "body { color: red; }"),
                ("css/theme.css", "body { color: green; }"),
                ("css/nested.css", "body { color: blue; }"),
            ],
        );
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .base_dir(dir.clone())
            .set_attribute("linkcss")
            .attribute("stylesdir", "css");

        let theme = options.clone().attribute("stylesheet", "theme.css");
        let (dest, content) = plan("= Doc\n\nBody.", &theme).expect("a copy");
        assert_eq!(dest, "css/theme.css");
        assert_eq!(content, "body { color: red; }");

        // A file that exists only inside `stylesdir` is not found.
        let nested = options.attribute("stylesheet", "nested.css");
        assert!(plan("= Doc\n\nBody.", &nested).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Under `server` a document cannot trigger the copy or direct it, but a
    // caller can still ask for it.
    #[test]
    fn server_mode_locks_copycss_against_the_document() {
        let dir = scratch("server", &[("custom.css", "body { color: red; }")]);
        let options = Options::new()
            .safe_mode(SafeMode::Server)
            .base_dir(dir.clone());

        assert!(plan("= Doc\n:linkcss:\n\nBody.", &options).is_none());
        assert!(plan("= Doc\n:linkcss:\n:copycss:\n\nBody.", &options).is_none());
        assert!(plan(
            "= Doc\n:linkcss:\n:stylesheet: other.adoc\n:copycss: custom.css\n\nBody.",
            &options
        )
        .is_none());
        assert!(plan(
            "= Doc\n:linkcss:\n:copycss:\n\nBody.",
            &options.clone().unset_attribute("copycss")
        )
        .is_none());

        let (dest, _) = plan(
            "= Doc\n:linkcss:\n\nBody.",
            &options.clone().set_attribute("copycss"),
        )
        .expect("a copy");
        assert_eq!(dest, "asciidoctor.css");

        // The path a caller chooses wins over the document's.
        let (dest, content) = plan(
            "= Doc\n:linkcss:\n:stylesheet: theme.css\n:copycss: other.css\n\nBody.",
            &options.attribute("copycss", "custom.css"),
        )
        .expect("a copy");
        assert_eq!(dest, "theme.css");
        assert_eq!(content, "body { color: red; }");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A `stylesdir` outside the output directory is a copy target only under
    // `unsafe`; the other modes keep the copy inside the output directory.
    #[test]
    fn only_unsafe_mode_copies_outside_the_output_directory() {
        for (stylesdir, expected) in [
            ("../up", "../up/asciidoctor.css"),
            ("/abs/css", "/abs/css/asciidoctor.css"),
        ] {
            let options = Options::new()
                .set_attribute("linkcss")
                .set_attribute("copycss")
                .attribute("stylesdir", stylesdir);

            let (dest, _) = plan(
                "= Doc\n\nBody.",
                &options.clone().safe_mode(SafeMode::Unsafe),
            )
            .expect("a copy");
            assert_eq!(dest, expected);

            for mode in [SafeMode::Safe, SafeMode::Server, SafeMode::Secure] {
                assert!(plan("= Doc\n\nBody.", &options.clone().safe_mode(mode)).is_none());
            }
        }
    }

    // A URI `stylesdir` is remote, so the default stylesheet is not copied
    // under it, even under `unsafe`.
    #[test]
    fn no_copy_for_a_uri_stylesdir() {
        let options = Options::new()
            .safe_mode(SafeMode::Unsafe)
            .set_attribute("linkcss")
            .attribute("stylesdir", "https://example.org/css");
        assert!(plan("= Doc\n\nBody.", &options).is_none());
    }

    // A custom stylesheet whose source file is missing yields no copy: the read
    // comes back empty (`read_source` -> `None`), so there is nothing to write.
    #[test]
    fn no_copy_when_the_custom_stylesheet_source_is_missing() {
        let dir = scratch("missing-source", &[]);
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .base_dir(dir.clone())
            .set_attribute("linkcss")
            .set_attribute("copycss")
            .attribute("stylesheet", "absent.css");
        assert!(plan("= Doc\n\nBody.", &options).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A `copycss=<path>` value reads the stylesheet from that path but still
    // writes it to the `stylesheet` destination (the copy/link split).
    #[test]
    fn copycss_path_overrides_the_read_location() {
        let dir = scratch("override", &[("source.css", "body { color: blue; }")]);
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .base_dir(dir.clone())
            .set_attribute("linkcss")
            .attribute("copycss", "source.css")
            .attribute("stylesheet", "published.css");
        let (dest, content) = plan("= Doc\n\nBody.", &options).expect("a copy");
        assert_eq!(dest, "published.css");
        assert_eq!(content, "body { color: blue; }");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A custom stylesheet given as a URI is a complete remote reference, so
    // there is nothing to copy.
    #[test]
    fn no_copy_for_a_uri_stylesheet() {
        let options = Options::new()
            .safe_mode(SafeMode::Safe)
            .set_attribute("linkcss")
            .set_attribute("copycss")
            .attribute("stylesheet", "https://example.org/theme.css");
        assert!(plan("= Doc\n\nBody.", &options).is_none());
    }

    // `classify_path` reports an absolute or climbing path as outside the
    // output directory.
    #[test]
    fn classify_path_separates_contained_targets() {
        use super::classify_path;

        let inside = |path| Some(StylesheetDest::Inside(PathBuf::from(path)));
        let outside = |path| Some(StylesheetDest::Outside(PathBuf::from(path)));

        assert_eq!(
            classify_path("theme.css", "./css/"),
            inside("css/theme.css")
        );
        assert_eq!(
            classify_path("../my theme.css", "a//b"),
            inside("a/my theme.css")
        );
        assert_eq!(
            classify_path("theme.css", "css//.."),
            inside("css/theme.css")
        );
        assert_eq!(classify_path("theme.css", ".//"), inside("theme.css"));
        assert_eq!(
            classify_path("theme.css", "css/..//x"),
            outside("/x/theme.css")
        );
        assert_eq!(classify_path("..", "css"), None);
        assert_eq!(classify_path("../up.css", "."), outside("../up.css"));
        assert_eq!(
            classify_path("../../up.css", ".."),
            outside("../../../up.css")
        );
        assert_eq!(
            classify_path("/x/../../abs.css", "css"),
            outside("/abs.css")
        );
        assert_eq!(
            classify_path("//host/a.css", "css"),
            outside("//host/a.css")
        );
    }

    // A drive path is outside the output directory on Windows.
    #[cfg(windows)]
    #[test]
    fn classify_path_recognizes_a_drive_path() {
        use super::classify_path;

        assert_eq!(
            classify_path("C:/css/theme.css", ""),
            Some(StylesheetDest::Outside(PathBuf::from("C:/css/theme.css")))
        );
    }

    /// Creates a fresh temp directory named after `tag`, populated with `files`
    /// (relative name → content), for a copy test to read a source from.
    fn scratch(tag: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("adoc-copycss-{}-{tag}", std::process::id()));
        for (name, content) in files {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create scratch subdir");
            }
            std::fs::write(path, content).expect("write scratch file");
        }
        dir
    }
}
