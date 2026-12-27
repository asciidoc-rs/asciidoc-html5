# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.6.1](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.6.0...asciidoc-html5-v0.6.1)
_27 December 2026_

### Added

* *(html5)* Let Options map image targets to URLs ([#498](https://github.com/asciidoc-rs/asciidoc-html5/pull/498))

### Updated dependencies

* Bump asciidoc-parser to 0.37.2 ([#500](https://github.com/asciidoc-rs/asciidoc-html5/pull/500))
* Bump asciidoc-parser to 0.37.1 ([#497](https://github.com/asciidoc-rs/asciidoc-html5/pull/497))

## [0.6.0](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.5.0...asciidoc-html5-v0.6.0)
_27 December 2026_

### Breaking changes

This release settles the library's API and the `adoc` command line before 1.0, and moves to asciidoc-parser 0.37.0.

#### Rust API

The compiler points out all of these, except for the two marked **(silent)**. To move from 0.5.x:

* **Rust 1.97 is required** ([#490](https://github.com/asciidoc-rs/asciidoc-html5/pull/490)). The minimum was 1.88. This applies to `adoc` too.
* **The `load*` functions return `asciidoc_html5::Document`** ([#475](https://github.com/asciidoc-rs/asciidoc-html5/pull/475)). This is a new type that holds an `asciidoc_parser::Document` and the `Options` it was loaded with. It dereferences to the parser's type, so methods such as `warnings()` and `attribute_value()` work as before. Where you name the parser's type, take `&asciidoc_parser::Document`, or use the new type. A generic function over `IsBlock` needs `&*document`. To render a document from your own `Parser`, wrap it: `convert_document(&Document::from(parsed))`. The parser crate itself is now available as `asciidoc_html5::asciidoc_parser`.
* **Documents render under the options they were loaded with (silent)** ([#475](https://github.com/asciidoc-rs/asciidoc-html5/pull/475)). `convert_document` returns a complete page if the document was loaded with `standalone(true)`; it used to return only the body. `convert_document_with` and `convert_document_with_writer` take only `standalone`, `stylesheet_content`, `source_locations` and `render_warning_handler` from their `options`. Set everything else, including the safe mode, base directory and attributes, when you load the document.
* **`load_deferred` takes no options** ([#475](https://github.com/asciidoc-rs/asciidoc-html5/pull/475)). Replace `load_deferred(source, &options)` with `load_deferred_with(source, &options)`.
* **Some `Options` methods were renamed, removed or changed** ([#475](https://github.com/asciidoc-rs/asciidoc-html5/pull/475)):

  | 0.5.x | 0.6.0 |
  |---|---|
  | `set("linkcss")` | `set_attribute("linkcss")` |
  | `unset("webfonts")` | `unset_attribute("webfonts")` |
  | `embedded(true)` | `standalone(false)` |
  | `doctype("inline")` | `doctype(Doctype::Inline)` |

* **Functions that read or write files return `Result<_, asciidoc_html5::Error>`** ([#475](https://github.com/asciidoc-rs/asciidoc-html5/pull/475)) instead of `io::Result<_>`. The error names the file. It converts to `io::Error`, so `?` still works in a function that returns `io::Result`. Elsewhere, use `error.io_error()` to get the cause.
* **`AssetWriter::write_asset` takes an `Asset`** ([#475](https://github.com/asciidoc-rs/asciidoc-html5/pull/475)). It still returns `io::Result<()>`.

  ```rust
  // 0.5.x
  fn write_asset(&mut self, path: &Path, content: &[u8]) -> io::Result<()> { … }

  // 0.6.0: use asset.path() and asset.content()
  fn write_asset(&mut self, asset: &Asset<'_>) -> io::Result<()> { … }
  ```

* **asciidoc-parser moves from 0.34 to 0.37** ([#463](https://github.com/asciidoc-rs/asciidoc-html5/pull/463), [#491](https://github.com/asciidoc-rs/asciidoc-html5/pull/491), [#495](https://github.com/asciidoc-rs/asciidoc-html5/pull/495)). If you also depend on it directly, use the same version. `WarningKind::EmptyAttributeValue` was removed. **(silent)** `WarningSeverity` has a new `Info` level, so `Warning as i32` is now 2 instead of 1. See the [asciidoc-parser changelog](https://github.com/asciidoc-rs/asciidoc-parser/blob/main/CHANGELOG.md#0370).

#### Library behavior

The compiler does not point these out:

* **Relative includes resolve against `Options::base_dir`** ([#464](https://github.com/asciidoc-rs/asciidoc-html5/pull/464)) when you set one, instead of the directory of the input file. This applies to `include::` directives in the input file itself; those in an included file are still relative to that file. Without `base_dir`, nothing changes.
* **`IncludeContext::source` gives the base name of the input file** ([#464](https://github.com/asciidoc-rs/asciidoc-html5/pull/464)) instead of its absolute path, and `<stdin>` instead of `None` for a directive in a source string. This matters if you have your own `IncludeFileHandler`. Input paths also keep symbolic links instead of resolving them.
* **The returned HTML no longer ends with a line feed** ([#474](https://github.com/asciidoc-rs/asciidoc-html5/pull/474)).
* **`Document::warnings()` has different entries.** It can now include `Debug` and `Info` entries for unknown block macros and dropped includes ([#495](https://github.com/asciidoc-rs/asciidoc-html5/pull/495)), and no longer reports that a document tried to set an attribute locked by `Options` ([#457](https://github.com/asciidoc-rs/asciidoc-html5/pull/457)). If you treat any warning as a failure, keep only those with `severity >= WarningSeverity::Warning`.
* **Under `SafeMode::Server`, a document can no longer turn on `copycss`** ([#458](https://github.com/asciidoc-rs/asciidoc-html5/pull/458)). Set it through `Options` if you want the stylesheet copied.

#### The `adoc` command

These changes can affect scripts:

* **Usage errors exit with status 1** ([#466](https://github.com/asciidoc-rs/asciidoc-html5/pull/466)) instead of 2.
* **`-a doctype=` and `-a backend=` reject unsupported values** ([#466](https://github.com/asciidoc-rs/asciidoc-html5/pull/466)). For example, `-a doctype=book` is now an error, as `-d book` already was. It used to be ignored.
* **`--failure-level` can fail or pass different builds.** Problems such as a missing include are now `ERROR` instead of `WARNING` ([#457](https://github.com/asciidoc-rs/asciidoc-html5/pull/457), [#482](https://github.com/asciidoc-rs/asciidoc-html5/pull/482)). Images to embed and stylesheets that can't be read, and paths outside the base or output directory, now give a `WARNING` ([#476](https://github.com/asciidoc-rs/asciidoc-html5/pull/476), [#479](https://github.com/asciidoc-rs/asciidoc-html5/pull/479)). At `INFO`, an undefined cross reference counts only with `-v` ([#466](https://github.com/asciidoc-rs/asciidoc-html5/pull/466)).
* **`-B` also applies to relative includes in the input file** ([#464](https://github.com/asciidoc-rs/asciidoc-html5/pull/464)), which used to resolve beside that file.
* **Some output files get a different name** ([#459](https://github.com/asciidoc-rs/asciidoc-html5/pull/459)). `:outfilesuffix:` in the document header now counts, and the suffix is used exactly as given: `-a outfilesuffix=htm` turns `a.adoc` into `ahtm`, so write `.htm`.
* **Nothing is converted if any input is missing** ([#459](https://github.com/asciidoc-rs/asciidoc-html5/pull/459)). The inputs before the missing one used to be converted. Wildcards that `adoc` expands also skip files whose name starts with a dot.
* **A linked stylesheet can be copied outside the output directory** ([#458](https://github.com/asciidoc-rs/asciidoc-html5/pull/458)) in the default `unsafe` mode, if `stylesdir` or `stylesheet` points there. It used to be skipped. If the copy fails, `adoc` exits with status 1. For documents you don't trust, use `-S secure`.
* **Dates and times are in the local time zone** ([#469](https://github.com/asciidoc-rs/asciidoc-html5/pull/469)) instead of UTC. To keep UTC, set `TZ=UTC`. With `SOURCE_DATE_EPOCH`, the output is still in UTC.

The HTML for a given document can change in other ways too, each of them to match Asciidoctor more closely. If you compare output with saved copies, expect to update them. See *Fixed* below.

### Added

* Raise the minimum supported Rust version to 1.97 ([#490](https://github.com/asciidoc-rs/asciidoc-html5/pull/490))
* Warn about paths outside the base or output directory ([#479](https://github.com/asciidoc-rs/asciidoc-html5/pull/479))
* Report files that cannot be read while rendering ([#476](https://github.com/asciidoc-rs/asciidoc-html5/pull/476))
* *(html5)* [**breaking**] Make documents carry the options they were loaded with ([#475](https://github.com/asciidoc-rs/asciidoc-html5/pull/475))
* *(cli)* Give dates and times in the local time zone ([#469](https://github.com/asciidoc-rs/asciidoc-html5/pull/469))
* *(cli)* Add a man page for `adoc` ([#492](https://github.com/asciidoc-rs/asciidoc-html5/pull/492))

### Documented

* Document the remaining differences from Asciidoctor ([#494](https://github.com/asciidoc-rs/asciidoc-html5/pull/494))
* Say what the version number promises after 1.0 ([#489](https://github.com/asciidoc-rs/asciidoc-html5/pull/489))
* Port the remaining Asciidoctor documentation pages ([#488](https://github.com/asciidoc-rs/asciidoc-html5/pull/488))
* Link Rust types to docs.rs ([#487](https://github.com/asciidoc-rs/asciidoc-html5/pull/487))
* Refresh status text and document security ([#480](https://github.com/asciidoc-rs/asciidoc-html5/pull/480))
* List safe mode and warning differences from Asciidoctor ([#478](https://github.com/asciidoc-rs/asciidoc-html5/pull/478))

### Fixed

* *(html5)* Match Asciidoctor on empty and unset author attributes ([#493](https://github.com/asciidoc-rs/asciidoc-html5/pull/493))
* *(html5)* Do not escape attribute values twice ([#473](https://github.com/asciidoc-rs/asciidoc-html5/pull/473))
* Match Asciidoctor's trailing newline ([#474](https://github.com/asciidoc-rs/asciidoc-html5/pull/474))
* *(html5)* Embed inline images under data-uri ([#471](https://github.com/asciidoc-rs/asciidoc-html5/pull/471))
* *(html5)* Escape the remaining attribute values in the output ([#470](https://github.com/asciidoc-rs/asciidoc-html5/pull/470))
* Name and locate the input file as Asciidoctor does ([#464](https://github.com/asciidoc-rs/asciidoc-html5/pull/464))
* *(html5)* Match Asciidoctor in the page head, header and footer ([#468](https://github.com/asciidoc-rs/asciidoc-html5/pull/468))
* *(html5)* Match Asciidoctor in list and table edge cases ([#465](https://github.com/asciidoc-rs/asciidoc-html5/pull/465))
* *(cli)* [**breaking**] Match Asciidoctor's handling of command-line options ([#466](https://github.com/asciidoc-rs/asciidoc-html5/pull/466))
* *(html5)* Match Asciidoctor in block and media edge cases ([#467](https://github.com/asciidoc-rs/asciidoc-html5/pull/467))
* *(html5)* Leave the tests out of the published crate ([#462](https://github.com/asciidoc-rs/asciidoc-html5/pull/462))
* *(html5)* Apply attribute entries in the body from where they appear ([#460](https://github.com/asciidoc-rs/asciidoc-html5/pull/460))
* Copy linked stylesheets where Asciidoctor does ([#458](https://github.com/asciidoc-rs/asciidoc-html5/pull/458))
* Ship license files in published crates and run doc tests in CI ([#461](https://github.com/asciidoc-rs/asciidoc-html5/pull/461))
* *(html5)* Keep non-ASCII blank lines and fix quadratic verbatim and stem rendering ([#456](https://github.com/asciidoc-rs/asciidoc-html5/pull/456))
* *(cli)* Report diagnostics at Asciidoctor's log levels ([#457](https://github.com/asciidoc-rs/asciidoc-html5/pull/457))
* *(html5)* Match Asciidoctor's author meta tag ([#381](https://github.com/asciidoc-rs/asciidoc-html5/pull/381))
* *(html5)* Escape markup from author attribute entries in the byline ([#378](https://github.com/asciidoc-rs/asciidoc-html5/pull/378))
* *(cli)* Report an unknown table format as an error ([#482](https://github.com/asciidoc-rs/asciidoc-html5/pull/482))
* *(cli)* Match Asciidoctor in choosing input and output files ([#459](https://github.com/asciidoc-rs/asciidoc-html5/pull/459))

### Other

* Add panic lints and a fuzz target ([#481](https://github.com/asciidoc-rs/asciidoc-html5/pull/481))

### Updated dependencies

* [**breaking**] Bump asciidoc-parser to 0.37.0 ([#495](https://github.com/asciidoc-rs/asciidoc-html5/pull/495))
* [**breaking**] Bump asciidoc-parser to 0.36.0 ([#491](https://github.com/asciidoc-rs/asciidoc-html5/pull/491))
* *(deps)* Bump asciidoc-parser to 0.35.1 ([#477](https://github.com/asciidoc-rs/asciidoc-html5/pull/477))
* [**breaking**] Bump asciidoc-parser to 0.35.0 ([#463](https://github.com/asciidoc-rs/asciidoc-html5/pull/463))
* *(deps)* Bump asciidoc-parser to 0.34.1 ([#455](https://github.com/asciidoc-rs/asciidoc-html5/pull/455))

## [0.5.0](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.4.0...asciidoc-html5-v0.5.0)
_22 December 2026_

### Updated dependencies

* [**breaking**] Bump asciidoc-parser to 0.34.0 ([#376](https://github.com/asciidoc-rs/asciidoc-html5/pull/376))

## [0.4.0](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.3.0...asciidoc-html5-v0.4.0)
_19 December 2026_

### Breaking changes

This release moves to asciidoc-parser 0.33.0, which finishes that crate's API cleanup before 1.0. `asciidoc-html5`'s own functions and `Options` builder keep their signatures, but several of them hand you asciidoc-parser types (`Document`, `Parser` and the file-handler traits are re-exported or accepted directly), so code that uses those types needs updating. Most of the changes are renames or signature changes that the compiler points out. To move from 0.3.x:

* **`SvgFileHandler::resolve_svg` takes an `SvgContext`.** A handler passed to `Options::svg_file_handler` now implements `fn resolve_svg(&self, context: &SvgContext<'_>) -> Option<String>` instead of `fn resolve_svg(&self, target: &str, context: &RenderContext) -> Option<String>`. Read the target with `context.target()`; the context also offers `attribute_value`, `has_attribute`, `is_attribute_set` and `safe_mode`.

  ```rust
  // 0.3.x
  fn resolve_svg(&self, target: &str, _context: &RenderContext) -> Option<String> { … }

  // 0.4.0
  fn resolve_svg(&self, context: &SvgContext<'_>) -> Option<String> { … }
  ```

* **`attribute_value` returns `Cow<'_, InterpretedValue>`.** This applies to the `Document` returned by `load`, `load_with`, `load_deferred`, `load_file` and `load_file_with`, to `Parser`, and to the `IncludeContext` and `DocinfoContext` that handlers passed to `Options::include_file_handler` and `Options::docinfo_file_handler` receive. Match with `match &*value { … }`, call `.into_owned()` to keep the value, or use the new `InterpretedValue::as_str()` and `InterpretedValue::is_set()`.
* **Attribute names are `&str`.** `attribute_value`, `has_attribute` and `is_attribute_set` take `name: &str` instead of a generic `N: AsRef<str>`. Pass `&name` where you passed a `String`.
* **Read a parsed document's attributes from `Document`, not `Parser`.** `Parser`'s attribute accessors now report only the configured baseline. Use `Document::attribute_value` and the new `Document::apply_substitutions`.
* **Renamed accessors on `Document` and its blocks.** `IsBlock::rendered_html_content()` → `rendered_content()`, `Content::rendered_html()` → `rendered()`, `type_()` → `kind()` on `Break`, `ListBlock`, `MediaBlock` and `QuoteBlock`, and `BuiltInContext::from_str` → `from_name`. `QuoteBlock::blocks()` is no longer public; use `child_blocks()`. `ChildBlocks` now has two lifetimes (`ChildBlocks<'_, '_>`).
* **`WarningType` is now `WarningKind`, with named fields.** Code that inspects `Document::warnings()` must rename the type, and every variant that carries data is now a `#[non_exhaustive]` struct variant, so patterns take `{ .. }` (for example `WarningKind::DuplicateId { id, .. }`).
* **More `#[non_exhaustive]` types.** A `match` on `SectionType`, `SimpleBlockStyle`, `ContentModel`, `ListItemMarker`, `StemNotation`, `CalloutGuard`, `Fidelity` or `RawOrigin` needs a `_ =>` arm; `ReferenceWarning` and several `InlineNode`, `UiKind` and `ListItemMarker` struct variants need `..` in patterns.
* **`IsBlock::title()` on a `Document` returns the header's title** instead of always `None`.
* **`Document`'s `Catalog` is no longer `UnwindSafe`/`RefUnwindSafe`.** Wrap it in `std::panic::AssertUnwindSafe` to pass it to `catch_unwind`.

See the [asciidoc-parser 0.33.0 changelog](https://github.com/asciidoc-rs/asciidoc-parser/blob/main/CHANGELOG.md#0330) for the full list, including the `InlineRenderer` and `ImageFileHandler` changes that matter only if you use asciidoc-parser directly. That release also brings parsing fixes (CRLF normalization, blank-line stripping in verbatim and raw blocks, Asciidoctor-style indentation stripping, among others) that can change rendered HTML for affected input, bringing it closer to Asciidoctor.

### Updated dependencies

* [**breaking**] Bump asciidoc-parser to 0.33.0 ([#371](https://github.com/asciidoc-rs/asciidoc-html5/pull/371))

## [0.3.0](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.2.3...asciidoc-html5-v0.3.0)
_18 December 2026_

### Fixed

* *(html5)* Resolve nested includes with a separate base directory ([#360](https://github.com/asciidoc-rs/asciidoc-html5/pull/360))

### Other

* Pin actions to commit SHAs and fix formatting ([#365](https://github.com/asciidoc-rs/asciidoc-html5/pull/365))

### Updated dependencies

* [**breaking**] Bump asciidoc-parser to 0.32.0 ([#369](https://github.com/asciidoc-rs/asciidoc-html5/pull/369))
* *(deps)* Bump codspeed-criterion-compat from 5.0.1 to 6.1.0 ([#357](https://github.com/asciidoc-rs/asciidoc-html5/pull/357))

## [0.2.3](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.2.2...asciidoc-html5-v0.2.3)
_13 September 2026_

### Fixed

* *(html5)* Pin the reference time in options equivalence tests ([#344](https://github.com/asciidoc-rs/asciidoc-html5/pull/344))

## [0.2.2](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.2.1...asciidoc-html5-v0.2.2)
_07 September 2026_

### Added

* *(html5)* Add opt-in data-source-line block annotations ([#340](https://github.com/asciidoc-rs/asciidoc-html5/pull/340))
* *(html5)* Let Options carry custom file handlers ([#338](https://github.com/asciidoc-rs/asciidoc-html5/pull/338))

## [0.2.1](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.2.0...asciidoc-html5-v0.2.1)
_06 September 2026_

### Added

* *(html5)* Add load_deferred for multi-document reference resolution ([#332](https://github.com/asciidoc-rs/asciidoc-html5/pull/332))

### Documented

* *(html5)* Escape literal <<id>> example in catalog-assets.adoc ([#335](https://github.com/asciidoc-rs/asciidoc-html5/pull/335))

### Fixed

* *(html5)* Neutralize the clock in the get-started file/string comparison ([#333](https://github.com/asciidoc-rs/asciidoc-html5/pull/333))

### Other

* *(html5)* Verify forward xref freezing in section titles now that asciidoc-parser 0.31.0 ships it ([#336](https://github.com/asciidoc-rs/asciidoc-html5/pull/336))

## [0.2.0](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.8...asciidoc-html5-v0.2.0)
_06 September 2026_

### Added

* [**breaking**] Land the released inline-ast asciidoc-parser (0.31.0) ([#326](https://github.com/asciidoc-rs/asciidoc-html5/pull/326))

### Fixed

* Neutralize the clock in the stdin-routing comparison ([#328](https://github.com/asciidoc-rs/asciidoc-html5/pull/328))

## [0.1.8](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.7...asciidoc-html5-v0.1.8)
_25 August 2026_

### Documented

* Revise usage of em and en dashes ([#323](https://github.com/asciidoc-rs/asciidoc-html5/pull/323))

### Updated dependencies

* *(deps)* Bump asciidoc-parser from 0.29.19 to 0.30.0 ([#324](https://github.com/asciidoc-rs/asciidoc-html5/pull/324))

## [0.1.7](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.6...asciidoc-html5-v0.1.7)
_09 August 2026_

### Added

* *(html5)* Support the :catalog_assets API option ([#315](https://github.com/asciidoc-rs/asciidoc-html5/pull/315))
* *(html5)* Support the favicon attribute ([#314](https://github.com/asciidoc-rs/asciidoc-html5/pull/314))

### Documented

* Mark broader include-encoding coverage as not planned for 1.0 ([#309](https://github.com/asciidoc-rs/asciidoc-html5/pull/309))
* *(html5)* Refresh stale #250 comments now that MathJax docinfo ships ([#308](https://github.com/asciidoc-rs/asciidoc-html5/pull/308))

### Fixed

* *(html5)* Escape the quote character in document-attribute-driven head values ([#321](https://github.com/asciidoc-rs/asciidoc-html5/pull/321))
* Resolve nested includes relative to their own containing file ([#320](https://github.com/asciidoc-rs/asciidoc-html5/pull/320))
* *(bench)* Match safe mode in the bulk-conversion benchmark ([#319](https://github.com/asciidoc-rs/asciidoc-html5/pull/319))
* *(html5)* Sanitize the <title> doctitle and drop stale parser-gate notes ([#310](https://github.com/asciidoc-rs/asciidoc-html5/pull/310))

### Other

* *(html5)* Port document_test.rb to SDD coverage ([#307](https://github.com/asciidoc-rs/asciidoc-html5/pull/307))
* *(html5)* Verify include-aware inter-document xref resolution ([#127](https://github.com/asciidoc-rs/asciidoc-html5/pull/127)) ([#316](https://github.com/asciidoc-rs/asciidoc-html5/pull/316))
* *(html5,cli)* Cover the remaining html-backend reference pages (SDD) ([#312](https://github.com/asciidoc-rs/asciidoc-html5/pull/312))

## [0.1.6](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.5...asciidoc-html5-v0.1.6)
_07 August 2026_

### Added

* *(html5)* Render STEM expressions via client-side MathJax ([#304](https://github.com/asciidoc-rs/asciidoc-html5/pull/304))
* *(html5)* Support the data-uri attribute for image embedding ([#51](https://github.com/asciidoc-rs/asciidoc-html5/pull/51)) ([#291](https://github.com/asciidoc-rs/asciidoc-html5/pull/291))
* *(html5)* Lock the icons attribute against the document under SECURE ([#286](https://github.com/asciidoc-rs/asciidoc-html5/pull/286))
* *(html5)* Implement inline SVG embedding (opts=inline) for images ([#288](https://github.com/asciidoc-rs/asciidoc-html5/pull/288))
* *(html5)* Support inline SVG images (opts=inline) honoring the safe mode ([#285](https://github.com/asciidoc-rs/asciidoc-html5/pull/285))
* *(html5)* Emit the Font Awesome stylesheet link for icons=font ([#284](https://github.com/asciidoc-rs/asciidoc-html5/pull/284))
* *(html5)* Support the max-width attribute ([#282](https://github.com/asciidoc-rs/asciidoc-html5/pull/282))
* *(html5)* Port the AsciiDoc macros module pages (all 29; SDD coverage + admonition icons + URL imagesdir fix) ([#273](https://github.com/asciidoc-rs/asciidoc-html5/pull/273))
* *(html5)* Port the AsciiDoc verbatim module pages (SDD coverage + source-language promotion) ([#267](https://github.com/asciidoc-rs/asciidoc-html5/pull/267))

### Documented

* Record that server-side syntax highlighting is not planned ([#295](https://github.com/asciidoc-rs/asciidoc-html5/pull/295))
* *(html5)* Drop the stale icons mention from the reference-safe-mode page ([#289](https://github.com/asciidoc-rs/asciidoc-html5/pull/289))

### Fixed

* *(html5)* Resolve an in-jail absolute include path ([#132](https://github.com/asciidoc-rs/asciidoc-html5/pull/132)) ([#301](https://github.com/asciidoc-rs/asciidoc-html5/pull/301))
* Process an include:: directive nested inside an ifdef bracket ([#133](https://github.com/asciidoc-rs/asciidoc-html5/pull/133)) ([#299](https://github.com/asciidoc-rs/asciidoc-html5/pull/299))
* *(html5)* Preserve a wrapped list-item principal's hanging indent ([#237](https://github.com/asciidoc-rs/asciidoc-html5/pull/237)) ([#293](https://github.com/asciidoc-rs/asciidoc-html5/pull/293))
* Complete the tables_test.rb port ([#164](https://github.com/asciidoc-rs/asciidoc-html5/pull/164)) ([#292](https://github.com/asciidoc-rs/asciidoc-html5/pull/292))
* *(html5)* Make include end_to_end temp dirs robust to leftover state ([#290](https://github.com/asciidoc-rs/asciidoc-html5/pull/290))
* Port the AsciiDoc sections module pages (SDD coverage) ([#270](https://github.com/asciidoc-rs/asciidoc-html5/pull/270))
* *(html5)* Port the AsciiDoc toc module pages (SDD coverage + embeddable TOC fix) ([#269](https://github.com/asciidoc-rs/asciidoc-html5/pull/269))
* Add SDD coverage for the asciidoc-lang text module pages ([#264](https://github.com/asciidoc-rs/asciidoc-html5/pull/264))
* *(cli)* Detect a hard-linked output on Windows in the collision guard ([#169](https://github.com/asciidoc-rs/asciidoc-html5/pull/169)) ([#297](https://github.com/asciidoc-rs/asciidoc-html5/pull/297))

### Other

* *(html5)* Complete the blocks_test.rb port ([#121](https://github.com/asciidoc-rs/asciidoc-html5/pull/121)) ([#305](https://github.com/asciidoc-rs/asciidoc-html5/pull/305))
* *(html5)* Cover the syntax-highlighting documentation module ([#298](https://github.com/asciidoc-rs/asciidoc-html5/pull/298))
* *(html5)* Add SDD coverage for the AsciiDoc syntax-quick-reference page ([#287](https://github.com/asciidoc-rs/asciidoc-html5/pull/287))
* *(html5)* Add SDD coverage for four asciidoc-lang ROOT pages ([#281](https://github.com/asciidoc-rs/asciidoc-html5/pull/281))
* *(html5)* Port the AsciiDoc docinfo module page (SDD coverage) ([#272](https://github.com/asciidoc-rs/asciidoc-html5/pull/272))
* *(html5)* Port the AsciiDoc tables module pages (SDD coverage + docs) ([#266](https://github.com/asciidoc-rs/asciidoc-html5/pull/266))

## [0.1.5](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.4...asciidoc-html5-v0.1.5)
_02 August 2026_

### Added

* *(html5)* Transcode a non-UTF-8 include file per the encoding attribute ([#138](https://github.com/asciidoc-rs/asciidoc-html5/pull/138)) ([#246](https://github.com/asciidoc-rs/asciidoc-html5/pull/246))
* *(html5)* Copy and link the CodeRay stylesheet when highlighting source ([#247](https://github.com/asciidoc-rs/asciidoc-html5/pull/247))
* *(html5)* Render the cellbgcolor document attribute on table cells ([#245](https://github.com/asciidoc-rs/asciidoc-html5/pull/245))
* Wire document date/time attributes and SOURCE_DATE_EPOCH through adoc ([#248](https://github.com/asciidoc-rs/asciidoc-html5/pull/248))
* *(html5)* Render the cell-local #footnotes block for AsciiDoc cells ([#235](https://github.com/asciidoc-rs/asciidoc-html5/pull/235))

### Documented

* *(html5)* Document that :parse has no counterpart ([#244](https://github.com/asciidoc-rs/asciidoc-html5/pull/244))

### Fixed

* Port the AsciiDoc lists module pages (reference coverage + docs) ([#263](https://github.com/asciidoc-rs/asciidoc-html5/pull/263))
* Port asciidoc-lang directives pages for SDD coverage ([#262](https://github.com/asciidoc-rs/asciidoc-html5/pull/262))
* Port 19 attributes-module spec pages for SDD coverage ([#261](https://github.com/asciidoc-rs/asciidoc-html5/pull/261))
* Port the asciidoc-lang pass module pages and fix related issues ([#260](https://github.com/asciidoc-rs/asciidoc-html5/pull/260))
* *(html5)* Chomp the trailing newline from the copied asciidoctor.css ([#249](https://github.com/asciidoc-rs/asciidoc-html5/pull/249))
* *(html5)* Preserve a list-attached literal paragraph's leading indent ([#168](https://github.com/asciidoc-rs/asciidoc-html5/pull/168)) ([#236](https://github.com/asciidoc-rs/asciidoc-html5/pull/236))
* Close the CLI output-collision TOCTOU window by binding the check to the opened file ([#243](https://github.com/asciidoc-rs/asciidoc-html5/pull/243))

### Other

* *(html5)* Add SDD coverage for five asciidoc-lang ROOT pages ([#258](https://github.com/asciidoc-rs/asciidoc-html5/pull/258))
* *(html5)* Port Asciidoctor api_test.rb for SDD coverage ([#255](https://github.com/asciidoc-rs/asciidoc-html5/pull/255))
* *(html5)* Port Asciidoctor attributes_test.rb (SDD) ([#241](https://github.com/asciidoc-rs/asciidoc-html5/pull/241))

## [0.1.4](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.3...asciidoc-html5-v0.1.4)
_30 July 2026_

### Added

* *(html5)* Distinguish an unreadable include file from a missing one ([#146](https://github.com/asciidoc-rs/asciidoc-html5/pull/146)) ([#234](https://github.com/asciidoc-rs/asciidoc-html5/pull/234))
* *(html5)* Render block images (image:: block macro) ([#224](https://github.com/asciidoc-rs/asciidoc-html5/pull/224))
* *(html5)* Add renderer performance benchmarks with CodSpeed CI ([#228](https://github.com/asciidoc-rs/asciidoc-html5/pull/228))
* *(html5)* Render source blocks with a client-side syntax highlighter ([#225](https://github.com/asciidoc-rs/asciidoc-html5/pull/225))
* *(html5)* Render video and audio blocks (video::, audio::) ([#226](https://github.com/asciidoc-rs/asciidoc-html5/pull/226))
* *(html5)* Render STEM blocks ([stem]/[latexmath]/[asciimath]) ([#222](https://github.com/asciidoc-rs/asciidoc-html5/pull/222))
* *(html5)* Render the table of contents (:toc:), all placements ([#220](https://github.com/asciidoc-rs/asciidoc-html5/pull/220))
* *(html5)* Render AsciiDoc callout lists (colist) ([#214](https://github.com/asciidoc-rs/asciidoc-html5/pull/214))
* *(cli)* Add `--help syntax` topic printing an AsciiDoc crib sheet ([#232](https://github.com/asciidoc-rs/asciidoc-html5/pull/232))
* *(cli)* Print usage at a terminal when no input file is given ([#212](https://github.com/asciidoc-rs/asciidoc-html5/pull/212))
* *(cli)* Add -t/--timings to report conversion time ([#209](https://github.com/asciidoc-rs/asciidoc-html5/pull/209))

### Documented

* *(html5)* Point stale footnote-cell markers at asciidoc-parser#975 ([#210](https://github.com/asciidoc-rs/asciidoc-html5/pull/210))

### Fixed

* *(html5)* Pass a non-numbering ordered-list style through, matching Asciidoctor ([#227](https://github.com/asciidoc-rs/asciidoc-html5/pull/227))
* *(html5)* Render [,lang] source-block shorthand with the <code> wrapper ([#221](https://github.com/asciidoc-rs/asciidoc-html5/pull/221))
* *(html5)* Render an empty inline passthrough paragraph as <p></p> ([#203](https://github.com/asciidoc-rs/asciidoc-html5/pull/203))

### Other

* *(html5)* Verify example block caption and counter model ([#113](https://github.com/asciidoc-rs/asciidoc-html5/pull/113)) ([#219](https://github.com/asciidoc-rs/asciidoc-html5/pull/219))
* *(html5)* Verify the remote include:: link fallback under a non-secure safe mode ([#136](https://github.com/asciidoc-rs/asciidoc-html5/pull/136)) ([#218](https://github.com/asciidoc-rs/asciidoc-html5/pull/218))
* *(html5)* Cover delimited source block <code> wrapper ([#159](https://github.com/asciidoc-rs/asciidoc-html5/pull/159)) ([#208](https://github.com/asciidoc-rs/asciidoc-html5/pull/208))
* *(cli)* Port Asciidoctor options_test.rb ([#233](https://github.com/asciidoc-rs/asciidoc-html5/pull/233))

## [0.1.3](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.2...asciidoc-html5-v0.1.3)
_26 July 2026_

### Added

* *(html5)* Render section-heading anchors for sectanchors and sectlinks ([#197](https://github.com/asciidoc-rs/asciidoc-html5/pull/197))
* *(html5)* Assign document-title id and roles to standalone <body> ([#196](https://github.com/asciidoc-rs/asciidoc-html5/pull/196))
* *(html5)* Render description lists (dlist) ([#192](https://github.com/asciidoc-rs/asciidoc-html5/pull/192))
* *(cli)* Surface parser warnings to stderr with -q/-v/-w/--failure-level ([#185](https://github.com/asciidoc-rs/asciidoc-html5/pull/185))
* *(html5)* Render collapsible example blocks and port the spec page ([#173](https://github.com/asciidoc-rs/asciidoc-html5/pull/173))
* *(html5)* Render unordered and ordered lists ([#158](https://github.com/asciidoc-rs/asciidoc-html5/pull/158))
* *(html5)* Caption titled listing blocks via listing-caption ([#172](https://github.com/asciidoc-rs/asciidoc-html5/pull/172))
* *(html5)* Render AsciiDoc tables ([#165](https://github.com/asciidoc-rs/asciidoc-html5/pull/165))
* *(html5)* Normalize verbatim block content and render passthrough blocks ([#153](https://github.com/asciidoc-rs/asciidoc-html5/pull/153))
* Render sidebar and example blocks and the inline doctype ([#101](https://github.com/asciidoc-rs/asciidoc-html5/pull/101))
* *(html5)* Render source/open/quote/verse/admonition blocks and port paragraphs_test.rb ([#93](https://github.com/asciidoc-rs/asciidoc-html5/pull/93))
* Honor an explicit docdir attribute as a piped include base directory ([#90](https://github.com/asciidoc-rs/asciidoc-html5/pull/90))
* Honor notitle as the inverse of showtitle for the embedded title ([#88](https://github.com/asciidoc-rs/asciidoc-html5/pull/88))
* Match Asciidoctor's embedded/standalone output defaults and add -e/--embedded ([#76](https://github.com/asciidoc-rs/asciidoc-html5/pull/76))
* Add convert_outline API and port the generate-html-toc page ([#72](https://github.com/asciidoc-rs/asciidoc-html5/pull/72))
* *(html5)* Honor the safe mode for the doctype attribute ([#67](https://github.com/asciidoc-rs/asciidoc-html5/pull/67))
* Implement the docfile/docdir/docname/docfilesuffix attributes ([#65](https://github.com/asciidoc-rs/asciidoc-html5/pull/65))
* Add native load/load_file API and port the convert-files page ([#64](https://github.com/asciidoc-rs/asciidoc-html5/pull/64))
* *(html5)* Honor the safe mode for the backend attribute ([#63](https://github.com/asciidoc-rs/asciidoc-html5/pull/63))
* *(html5)* Implement copycss stylesheet copying ([#57](https://github.com/asciidoc-rs/asciidoc-html5/pull/57))
* *(cli)* Add -n/--section-numbers to set the sectnums attribute ([#195](https://github.com/asciidoc-rs/asciidoc-html5/pull/195))
* *(cli)* Accept -d/--doctype for compatibility, error on non-article ([#190](https://github.com/asciidoc-rs/asciidoc-html5/pull/190))
* *(cli)* Accept -b/--backend for compatibility, error on non-html5 ([#184](https://github.com/asciidoc-rs/asciidoc-html5/pull/184))
* *(cli)* Add -R/--source-dir to preserve input structure under -D ([#182](https://github.com/asciidoc-rs/asciidoc-html5/pull/182))
* *(cli)* Convert multiple files and expand globs in one invocation ([#83](https://github.com/asciidoc-rs/asciidoc-html5/pull/83))

### Documented

* *(html5)* Clean up dangling "tables not rendered" references ([#174](https://github.com/asciidoc-rs/asciidoc-html5/pull/174))
* *(html5)* Mark compat-mode as permanently out of scope (won't-do) ([#171](https://github.com/asciidoc-rs/asciidoc-html5/pull/171))
* Port the API Options page ([#100](https://github.com/asciidoc-rs/asciidoc-html5/pull/100))
* Port the sourcemap API page ([#81](https://github.com/asciidoc-rs/asciidoc-html5/pull/81))
* Port the reference-safe-mode page ([#84](https://github.com/asciidoc-rs/asciidoc-html5/pull/84))
* *(safe-modes)* Drop docinfo from the not-yet-surfaced list ([#80](https://github.com/asciidoc-rs/asciidoc-html5/pull/80))
* Port the docinfo relocation stub and add a Docinfo Files page ([#78](https://github.com/asciidoc-rs/asciidoc-html5/pull/78))
* Port the find-blocks API page ([#75](https://github.com/asciidoc-rs/asciidoc-html5/pull/75))
* Port the convert-strings API page ([#69](https://github.com/asciidoc-rs/asciidoc-html5/pull/69))
* Port the CLI Options page ([#92](https://github.com/asciidoc-rs/asciidoc-html5/pull/92))
* Port the output-file CLI page and add -D/--destination-dir ([#82](https://github.com/asciidoc-rs/asciidoc-html5/pull/82))
* Port the io-piping CLI page ([#70](https://github.com/asciidoc-rs/asciidoc-html5/pull/70))

### Other

* *(html5)* Port Asciidoctor's substitutions_test.rb ([#199](https://github.com/asciidoc-rs/asciidoc-html5/pull/199))
* *(html5)* Port sections_test.rb and render section numbers/appendix captions ([#194](https://github.com/asciidoc-rs/asciidoc-html5/pull/194))
* *(html5)* Verify ulist/olist assertions inside AsciiDoc table cells ([#161](https://github.com/asciidoc-rs/asciidoc-html5/pull/161)) ([#181](https://github.com/asciidoc-rs/asciidoc-html5/pull/181))
* *(html5)* Port helpers_test.rb Ruby test suite ([#180](https://github.com/asciidoc-rs/asciidoc-html5/pull/180))
* *(html5)* Cover passthrough blocks and raw-block blank-line stripping ([#118](https://github.com/asciidoc-rs/asciidoc-html5/pull/118)) ([#176](https://github.com/asciidoc-rs/asciidoc-html5/pull/176))
* *(html5)* Verify utf8 encoding html-backend tests now that lists render ([#175](https://github.com/asciidoc-rs/asciidoc-html5/pull/175))
* *(html5)* Port reader_test.rb, verifying document-visible preprocessor behavior ([#135](https://github.com/asciidoc-rs/asciidoc-html5/pull/135))
* *(html5)* Verify verse escaped-brace subs after asciidoc-parser 0.27.1 ([#143](https://github.com/asciidoc-rs/asciidoc-html5/pull/143))
* *(html5)* Verify leading-period block title now that parser recognizes it ([#144](https://github.com/asciidoc-rs/asciidoc-html5/pull/144))
* *(html5)* Port links_test.rb ([#123](https://github.com/asciidoc-rs/asciidoc-html5/pull/123))
* *(html5)* Port the front half of blocks_test.rb ([#122](https://github.com/asciidoc-rs/asciidoc-html5/pull/122))
* *(html5)* Port text_test.rb inline-substitution suite ([#119](https://github.com/asciidoc-rs/asciidoc-html5/pull/119))
* *(html5)* Track paths_test.rb as non-normative ([#109](https://github.com/asciidoc-rs/asciidoc-html5/pull/109))
* *(html5)* Track parser-internal and out-of-scope Asciidoctor suites as non-normative ([#108](https://github.com/asciidoc-rs/asciidoc-html5/pull/108))
* *(html5)* Track the migrate module pages as non-normative ([#98](https://github.com/asciidoc-rs/asciidoc-html5/pull/98))
* *(html5)* Add HTML-output assertion harness and port preamble_test.rb ([#85](https://github.com/asciidoc-rs/asciidoc-html5/pull/85))
* *(cli)* Verify -b html5 backend selection in invoker port ([#193](https://github.com/asciidoc-rs/asciidoc-html5/pull/193))
* *(cli)* Port invoker_test.rb ([#145](https://github.com/asciidoc-rs/asciidoc-html5/pull/145))
* *(cli)* Track the asciidoctor(1) man page as non-normative ([#91](https://github.com/asciidoc-rs/asciidoc-html5/pull/91))

### Updated dependencies

* *(deps)* Bump asciidoc-parser from 0.19.2 to 0.20.0 ([#62](https://github.com/asciidoc-rs/asciidoc-html5/pull/62))

## [0.1.2](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.1...asciidoc-html5-v0.1.2)
_11 July 2026_

### Added

* *(html5)* Support linking and embedding custom stylesheets ([#53](https://github.com/asciidoc-rs/asciidoc-html5/pull/53))
* Support docinfo files (head/header/footer injection) ([#55](https://github.com/asciidoc-rs/asciidoc-html5/pull/55))
* Resolve includes and add the `-B`/`--base-dir` CLI option ([#54](https://github.com/asciidoc-rs/asciidoc-html5/pull/54))
* Implement safe mode and gate default-stylesheet embedding ([#43](https://github.com/asciidoc-rs/asciidoc-html5/pull/43))
* Pass document attributes into the API and CLI ([#41](https://github.com/asciidoc-rs/asciidoc-html5/pull/41))
* *(html5)* Embed Asciidoctor's default stylesheet and web fonts ([#35](https://github.com/asciidoc-rs/asciidoc-html5/pull/35))
* *(html5)* Sketch baseline renderer architecture ([#17](https://github.com/asciidoc-rs/asciidoc-html5/pull/17))

### Documented

* Port the Asciidoctor HTML backend page ([#34](https://github.com/asciidoc-rs/asciidoc-html5/pull/34))
* Track Asciidoctor tooling index page as non-normative ([#33](https://github.com/asciidoc-rs/asciidoc-html5/pull/33))
* Port the Asciidoctor API index page ([#28](https://github.com/asciidoc-rs/asciidoc-html5/pull/28))
* Port the Asciidoctor get-started page ([#25](https://github.com/asciidoc-rs/asciidoc-html5/pull/25))
* Add crate introduction page and verify baseline conversion ([#21](https://github.com/asciidoc-rs/asciidoc-html5/pull/21))
* Port the Asciidoctor CLI overview page ([#29](https://github.com/asciidoc-rs/asciidoc-html5/pull/29))

## [0.1.1](https://github.com/asciidoc-rs/asciidoc-html5/compare/asciidoc-html5-v0.1.0...asciidoc-html5-v0.1.1)
_04 July 2026_

### Added

* Add placeholder READMEs for the html5 and cli crates

## [0.1.0](https://github.com/asciidoc-rs/asciidoc-html5/releases/tag/asciidoc-html5-v0.1.0)
_04 July 2026_

### Added

* Initial placeholder projects for HTML5 renderer and CLI wrapper
