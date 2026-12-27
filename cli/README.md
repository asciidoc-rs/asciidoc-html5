# adoc

[![CI](https://github.com/asciidoc-rs/asciidoc-html5/actions/workflows/ci.yml/badge.svg)](https://github.com/asciidoc-rs/asciidoc-html5/actions/workflows/ci.yml)
[![Latest Version](https://img.shields.io/crates/v/adoc.svg)](https://crates.io/crates/adoc)
[![Codecov](https://codecov.io/gh/asciidoc-rs/asciidoc-html5/graph/badge.svg)](https://codecov.io/gh/asciidoc-rs/asciidoc-html5)

A command-line [AsciiDoc](https://asciidoc.org) to HTML5 converter — the `adoc`
command. Reads AsciiDoc from a file (or standard input) and writes HTML5 that
aims to be compatible with [Asciidoctor](https://asciidoctor.org)'s default
`html5` backend.

`adoc` produces HTML5 only. Asciidoctor's other backends are out of scope; in
particular, **DocBook and man page output are not planned**, and `adoc` emits
HTML5 syntax only — **Asciidoctor's XHTML syntax (the `xhtml`/`xhtml5` backends)
is not supported.** `adoc` also never reads over the network: **fetching a
remote resource to embed it (for example, a remote stylesheet via
`allow-uri-read`) is not planned** — a remote reference is linked, never
inlined.

This is the **binary** crate of the
[`asciidoc-html5` workspace](https://github.com/asciidoc-rs/asciidoc-html5). It
is a thin front end over the [`asciidoc-html5`](../html5/) library: read
AsciiDoc, call the library, write HTML5.

## Installation

```sh
cargo install adoc
```

## Usage

```sh
adoc input.adoc               # writes input.html (name derived from input)
adoc input.adoc -o out.html   # write to a named file
adoc input.adoc -o -          # write HTML5 to stdout
cat input.adoc | adoc         # read from stdin, write to stdout
adoc -D site 'docs/**/*.adoc' # convert many files into a directory
```

The options follow those of the `asciidoctor` command. These are the most common:

| Option                    | Description                                                     |
| ------------------------- | --------------------------------------------------------------- |
| `-o`, `--out-file`        | Output file (`-` for stdout). Default: derived from the input.  |
| `-D`, `--destination-dir` | Output directory. Default: the directory of the input.          |
| `-a`, `--attribute`       | Set a document attribute: `name`, `name=value` or `name!`.      |
| `-S`, `--safe-mode`       | `unsafe` (the default), `safe`, `server` or `secure`.           |
| `-e`, `--embedded`        | Write only the body, without the `<html>` element around it.    |
| `-n`, `--section-numbers` | Number the section titles.                                      |

Run `adoc -h` for a summary of all options, or `adoc --help` for the full
description. `adoc --help manpage | man -l -` shows the manual page, and
[adoc(1)](https://github.com/asciidoc-rs/asciidoc-html5/blob/main/docs/modules/cli/pages/man1/adoc.adoc)
tells you how to install it. [CLI Options](https://github.com/asciidoc-rs/asciidoc-html5/blob/main/docs/modules/cli/pages/options.adoc)
compares them with those of `asciidoctor`. The output is meant to match
that of Asciidoctor 2.0.26.
[Differences from Asciidoctor](https://github.com/asciidoc-rs/asciidoc-html5/blob/main/docs/modules/ROOT/pages/differences.adoc)
lists where it deliberately does not.

## Security: converting untrusted input

**The default safe mode is `unsafe`,** as for the `asciidoctor` command: a document
can include any file that you can read, and write a stylesheet outside the output
directory. For a document that you do not trust, use `-S secure`.

**The output is not sanitized,** whatever the safe mode. AsciiDoc lets a document put
raw HTML into the output, so run the HTML of a document that you do not trust through
an HTML sanitizer before you serve it.

See [Safe Modes](https://github.com/asciidoc-rs/asciidoc-html5/blob/main/docs/modules/ROOT/pages/safe-modes.adoc) for what
each mode allows, and for limits on time and memory. To report a vulnerability, see
the [security policy](https://github.com/asciidoc-rs/asciidoc-html5/blob/main/SECURITY.md).

## Stability

After 1.0, a breaking change to the command line needs a new major version, but the HTML
for a given document can change in any release, to bring it closer to that of
Asciidoctor. See [Stability and versioning](https://github.com/asciidoc-rs/asciidoc-html5#stability-and-versioning)
for what the version number covers.

## Development

To run from a checkout of the workspace:

```sh
cargo run --bin adoc -- input.adoc -o out.html
```

## Why this exists

See the [workspace README](../README.md) for the motivation and the projects
this is meant to enable.

## License

Licensed under either of [Apache License, Version 2.0](../LICENSE-APACHE) or
[MIT license](../LICENSE-MIT) at your option.
