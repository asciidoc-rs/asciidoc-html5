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

## 🚧 Status: placeholder, not ready for use 🚧

**As of July 2026 this crate is a placeholder and does nothing useful yet.** The
public API is sketched out, but the renderer itself is unimplemented: calling
[`convert`] or [`convert_document`] will panic with a `todo!()`. The surface
described below documents *intended* behavior, not what ships today. Do not
depend on this crate for anything real — the API, and everything it produces, is
expected to change without notice.

## Intended API

```rust
// Once implemented — today this panics with `todo!()`.
let html = asciidoc_html5::convert("= Hello\n\nWorld.");
println!("{html}");
```

- `convert(source: &str) -> String` — parse AsciiDoc source with a default
  parser and render it to a complete HTML5 document.
- `convert_file(path) -> Result<String, Error>` — read an AsciiDoc file from disk
  and render it, the file-based counterpart to `convert`.
- `convert_document(document: &Document) -> String` — render an already-parsed
  `Document`, for callers that want to inspect or transform it first.

The `Document` that `load` returns, and the file handlers that `Options` accepts,
use types from [`asciidoc-parser`](https://crates.io/crates/asciidoc-parser).
This crate re-exports it as `asciidoc_html5::asciidoc_parser`, which is always
the matching version.

The plan is byte-for-byte parity with Asciidoctor's `html5` backend for the
constructs that are supported, filled in incrementally. See the crate-level
documentation for the running list of what the renderer aims to emit.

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
