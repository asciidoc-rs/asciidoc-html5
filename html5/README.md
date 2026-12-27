# asciidoc-html5

[![CI](https://github.com/asciidoc-rs/asciidoc-html5/actions/workflows/ci.yml/badge.svg)](https://github.com/asciidoc-rs/asciidoc-html5/actions/workflows/ci.yml)
[![Latest Version](https://img.shields.io/crates/v/asciidoc-html5.svg)](https://crates.io/crates/asciidoc-html5)
[![docs.rs](https://img.shields.io/docsrs/asciidoc-html5)](https://docs.rs/asciidoc-html5/)
[![Codecov](https://codecov.io/gh/asciidoc-rs/asciidoc-html5/graph/badge.svg)](https://codecov.io/gh/asciidoc-rs/asciidoc-html5)

A Rust HTML5 renderer for [AsciiDoc](https://asciidoc.org), built on the
[`asciidoc-parser`](https://crates.io/crates/asciidoc-parser) crate and aiming
for output compatible with [Asciidoctor](https://asciidoctor.org)'s default
`html5` backend.

This is the **library** crate of the
[`asciidoc-html5` workspace](https://github.com/asciidoc-rs/asciidoc-html5). It
is kept deliberately lean — it depends only on `asciidoc-parser` and the
standard library, with no CLI, argument-parsing, or I/O-framework dependencies —
so that other tools can embed it as one step of a larger pipeline. For the
command-line front end, see the [`adoc`](../cli/) crate.

## Status

This crate renders every kind of block and inline markup of an AsciiDoc article:
sections, lists, tables, admonitions, source blocks, images, footnotes, tables of
contents and so on. The output is meant to match that of Asciidoctor 2.0.26.
[Differences from Asciidoctor](https://github.com/asciidoc-rs/asciidoc-html5/blob/main/docs/modules/ROOT/pages/differences.adoc)
lists where it deliberately does not.

The crate has not reached 1.0, so a new minor version (0.x) can change the API.

## Usage

`convert` renders AsciiDoc to the body of an HTML page, without the `<html>` element
around it:

```rust
let html = asciidoc_html5::convert("= Hello\n\nWorld.");
assert!(html.contains("<p>World.</p>"));
```

`convert_file` reads a file and returns a complete HTML document:

```rust,no_run
fn main() -> Result<(), asciidoc_html5::Error> {
    let html = asciidoc_html5::convert_file("document.adoc")?;
    println!("{html}");
    Ok(())
}
```

To choose the safe mode, set attributes and so on, pass `Options` to the `_with`
version of a function:

```rust
use asciidoc_html5::{convert_with, Options, SafeMode};

let options = Options::new()
    .safe_mode(SafeMode::Server)
    .standalone(true)
    .set_attribute("sectnums");
let html = convert_with("= Hello\n\n== World", &options);
assert!(html.contains("<h2 id=\"_world\">1. World</h2>"));
```

To look at a document before you render it, load it first:

```rust
let doc = asciidoc_html5::load("= Hello\n\nWorld.");
assert_eq!(doc.doctitle(), Some("Hello"));
let html = asciidoc_html5::convert_document(&doc);
```

`load_file` does the same for a file, `load_deferred` leaves the cross references
between several documents for later, and `convert_outline` renders only the table of
contents. See the [API documentation](https://docs.rs/asciidoc-html5) for all of the
functions and options.

The `Document` that `load` returns, and the file handlers that `Options` accepts,
use types from [`asciidoc-parser`](https://crates.io/crates/asciidoc-parser).
This crate re-exports it as `asciidoc_html5::asciidoc_parser`, which is always
the matching version.

## Security: rendering untrusted input

**The output is not sanitized.** AsciiDoc lets a document put raw HTML into the
output, and no safe mode changes that. Before you serve the HTML of a document that
you do not trust, run it through an HTML sanitizer, such as
[`ammonia`](https://crates.io/crates/ammonia).

The default safe mode of this crate is `SafeMode::Secure`, under which a document
cannot read or write files. (The default of the `adoc` command is `unsafe`.) See
[Safe Modes](https://github.com/asciidoc-rs/asciidoc-html5/blob/main/docs/modules/ROOT/pages/safe-modes.adoc) for what
each mode allows, and for limits on time and memory. To report a vulnerability, see
the [security policy](https://github.com/asciidoc-rs/asciidoc-html5/blob/main/SECURITY.md).

## Stability

After 1.0, a breaking change to the Rust API needs a new major version, but the HTML
for a given document can change in any release, to bring it closer to that of
Asciidoctor. See [Stability and versioning](https://github.com/asciidoc-rs/asciidoc-html5#stability-and-versioning)
for what the version number covers.

## Scope

This crate renders HTML5 only. Asciidoctor's other backends are out of scope;
in particular, **DocBook and man page output are not planned**, and the renderer
emits HTML5 syntax only — **Asciidoctor's XHTML syntax (the `xhtml`/`xhtml5`
backends) is not supported.** The renderer also never reads over the network:
**fetching a remote resource to embed it (for example, a remote stylesheet via
`allow-uri-read`) is not planned** — a remote reference is linked, never
inlined.

## Why this exists

See the [workspace README](../README.md) for the motivation and the projects
this is meant to enable.

## License

Licensed under either of [Apache License, Version 2.0](../LICENSE-APACHE) or
[MIT license](../LICENSE-MIT) at your option.
