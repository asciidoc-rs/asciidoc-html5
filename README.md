<p align="center">
  <a href="https://asciidoc-rs.org"><img src="https://raw.githubusercontent.com/asciidoc-rs/asciidoc-html5/main/docs/images/asciidoc-rs-wordmark.png" alt="asciidoc-rs.org" width="557"></a>
</p>

# asciidoc-html5

[![CI](https://github.com/asciidoc-rs/asciidoc-html5/actions/workflows/ci.yml/badge.svg)](https://github.com/asciidoc-rs/asciidoc-html5/actions/workflows/ci.yml)
[![asciidoc-html5 on crates.io](https://img.shields.io/crates/v/asciidoc-html5.svg?label=asciidoc-html5)](https://crates.io/crates/asciidoc-html5)
[![adoc on crates.io](https://img.shields.io/crates/v/adoc.svg?label=adoc)](https://crates.io/crates/adoc)
[![Codecov](https://codecov.io/gh/asciidoc-rs/asciidoc-html5/graph/badge.svg)](https://codecov.io/gh/asciidoc-rs/asciidoc-html5)

A Rust HTML5 renderer for [AsciiDoc](https://asciidoc.org), built on the [`asciidoc-parser`](https://crates.io/crates/asciidoc-parser) crate and aiming for output compatible with [Asciidoctor](https://asciidoctor.org)'s default `html5` backend. The workspace ships a lean [`asciidoc-html5`](html5/) library — with no CLI dependencies, so other tools can embed it — and the [`adoc`](cli/) command-line front end: running `cargo install adoc` gives you the `adoc` command (much as installing ripgrep gives you `rg`), letting you convert an AsciiDoc file to HTML5 with `adoc input.adoc -o output.html`.

## Status of this project

The renderer handles every kind of block and inline markup of an AsciiDoc article, and its output is meant to match that of Asciidoctor 2.0.26. [Differences from Asciidoctor](docs/modules/ROOT/pages/differences.adoc) lists where it deliberately does not. It has not reached 1.0, so a new minor version (0.x) can change the API of the library; see [Stability and versioning](#stability-and-versioning). I am building this based on [`asciidoc-parser`](https://github.com/asciidoc-rs/asciidoc-parser).

This project targets HTML5 output only. Asciidoctor's other backends are out of scope; in particular, **DocBook and man page output are not planned**, and the renderer emits HTML5 syntax only — **Asciidoctor's XHTML syntax (the `xhtml`/`xhtml5` backends) is not supported.** If you need to generate DocBook, man pages, or XHTML from AsciiDoc, use [Asciidoctor](https://asciidoctor.org) itself. Neither the library nor the `adoc` CLI reads over the network: **fetching a remote resource to embed it (for example, a remote stylesheet via `allow-uri-read`) is not planned** — a remote reference is linked, never inlined.

The renderer supports the two *client-side* syntax highlighters Asciidoctor ships — `highlight.js` and `prettify` — which tokenize in the browser, so honoring them is just a matter of CSS classes on each source block plus a CDN `<link>`/`<script>` pair. **Asciidoctor's server-side syntax highlighters — CodeRay, Pygments, and Rouge, which tokenize the source into `<span>` markup at conversion time — are not planned.** Delivering them would mean either pulling a heavy in-process highlighter (such as [`syntect`](https://crates.io/crates/syntect)) into a library constrained to depend only on `asciidoc-parser`, or shelling out to an external tool — and neither an in-process highlighter can reproduce those tools' markup byte-for-byte, nor a subprocess dependency fits this project. A source block that requests a server-side highlighter renders in its default, unhighlighted shape, and no highlighter stylesheet (such as Asciidoctor's `coderay-asciidoctor.css`) is linked or copied.

**An extension mechanism is not planned for 1.0**, but may be considered for a later version. Asciidoctor exposes an [extension API](https://docs.asciidoctor.org/asciidoctor/latest/extensions/) with a range of extension points (preprocessors, tree processors, postprocessors, block and macro processors, and more); this renderer does not implement any of them yet, and none is part of the 1.0 scope.

The `include::` directive's `encoding` attribute is honored only for two legacy single-byte encodings, ISO-8859-1 and windows-1252; a file in any other non-UTF-8 encoding is dropped with a warning rather than transcoded. **Broader include-encoding coverage — more single-byte code pages, or general multi-byte transcoding via a crate such as [`encoding_rs`](https://crates.io/crates/encoding_rs) — is not planned for 1.0.** Adding it would mean taking on this library's first runtime dependency beyond `asciidoc-parser`, a trade-off deferred past 1.0 (see [#252](https://github.com/asciidoc-rs/asciidoc-html5/issues/252)).

## Security: rendering untrusted input

**If you serve HTML that comes from AsciiDoc you do not trust, run it through an HTML sanitizer (such as [`ammonia`](https://crates.io/crates/ammonia)) first.** The output of this project is not sanitized. AsciiDoc lets a document put raw HTML into the output, with a passthrough for example, and no safe mode changes that. Asciidoctor does the same.

The [safe mode](docs/modules/ROOT/pages/safe-modes.adoc) limits the files that a document can read and write. As in Asciidoctor, **the library and the command have different defaults**:

| | Default | What a document can read | What a document can write |
|---|---|---|---|
| Library | `secure` | Nothing | Nothing |
| `adoc` | `unsafe` | Any file that the process can read | A copy of a stylesheet, to any place |

In between, `safe` and `server` keep a document to the base directory, which is normally the one that the document is in. [Safe Modes](docs/modules/ROOT/pages/safe-modes.adoc) lists the kinds of files and the few exceptions. Neither the library nor the command reads over the network in any mode.

So for input that you do not trust:

* Use `secure`: the default of the library, and `-S secure` for `adoc`. Besides opening up the file system, `unsafe` removes the limit of 4096 bytes on the value of an attribute, without which a short document can use up all memory.
* Limit the size of the input, and the time and memory that a conversion may take. Even under `secure`, a short document can have a long output. Each `toc::[]` macro repeats the whole table of contents, for example.
* Lower the limits of the parser if you need to, with `Options::attribute` or `-a`: `max-attribute-value-size` and `max-attribute-expansion-size`, for example. A document cannot change them.

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Stability and versioning

This project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). Until 1.0.0, a breaking change increments the minor version (0.x.0) and anything else increments the patch version (0.x.y). From 1.0.0 on, the rules below apply. The `asciidoc-html5` library and the `adoc` command always have the same version, and [`CHANGELOG.md`](CHANGELOG.md) covers both.

The goal is to produce the HTML that [Asciidoctor](https://asciidoctor.org) does. Most releases fix a difference from Asciidoctor for some input, so the promise covers the _Rust API_ and the _command line_, not the exact HTML for a particular document. The documentation describes the release that it comes with.

**Covered by semver (a breaking change needs a major version):**

* **The public Rust API,** as defined by the [Cargo SemVer reference](https://doc.rust-lang.org/cargo/reference/semver.html). Enums marked `#[non_exhaustive]` can gain variants in a minor version, and enum variants marked that way can gain fields.
* **The defaults of the library:** `SafeMode::Secure`, standalone output from the `convert_file` functions, and embedded output from everything else, including a document that you load from a file and then convert.
* **The command line of `adoc`:** the names, short flags and meaning of its options, `unsafe` as the default safe mode, the rules for naming the output file, and the exit status (0 for success, 1 for failure).
* **The limits of the safe modes.** No mode will let a document read or write more than [Safe Modes](docs/modules/ROOT/pages/safe-modes.adoc) describes. A mode can become stricter in a minor version.
* **Attributes:** `asciidoc-html5-version` is available to documents, and a document cannot change `backend` or `doctype`.
* **`data-source-line`:** the name of the attribute that `Options::source_locations` adds, and its meaning.

**Not covered by semver:**

* **The HTML for a given input.** It can change in a patch release if the change brings it closer to Asciidoctor. A change to one of the deliberate [differences from Asciidoctor](docs/modules/ROOT/pages/differences.adoc) is made in a minor version. If you compare output with saved copies, expect to update them. The `generator` element of a standalone page contains the version, so it changes in every release.
* **The default stylesheet.** It is a copy of Asciidoctor's, and changes with the Asciidoctor version.
* **Warnings.** A document can start or stop producing a warning in a patch release, which can change the exit status of `adoc --failure-level`.
* **Text for people:** the wording of warnings, errors, help, the manual page and timing reports.
* **Shortened option names.** A new option can make an abbreviation ambiguous, so write long options in full in scripts.
* **The line numbers in `data-source-line`,** which depend on how the parser preprocesses the source.

**Security fixes.** A security fix can break any of these rules in any release. The changelog will say so.

**`asciidoc-parser`.** The API includes types from [`asciidoc-parser`](https://crates.io/crates/asciidoc-parser), such as the contents of a `Document`. Each major version of this project uses one major version of the parser, whose own [stability rules](https://github.com/asciidoc-rs/asciidoc-parser#stability-and-versioning) apply to those types. A parser update can change the HTML even if the version of this project stays the same. To get the dependency versions that a release of `adoc` was published with, install it with `cargo install --locked adoc`.

**Asciidoctor version.** The project tracks one Asciidoctor release (currently 2.0.26, reported as the `asciidoctor-version` attribute). Moving to a newer 2.x release is a minor version change. Moving to a new major version of Asciidoctor is a major version change.

**Minimum supported Rust version (MSRV).** It is set by `rust-version` in [`Cargo.toml`](Cargo.toml) and tested in CI. After 1.0.0, raising it is a minor version change, never a patch, and the new one will be at least two minor versions behind the current stable release of Rust.

## Why do this?

Most of all this is a fun project that exercises different architectural and project design skills from my [day job](https://opensource.contentauthenticity.org). As part of that work, I write [technical standards for the Creator Assertions Working Group](https://cawg.io/specs/) in Asciidoc and [Antora](https://antora.org).

Once the parser is sufficiently built out, I have a few projects I’d like to build out that depend on it:

* A version of Antora that highlights differences between versions of a spec/document, as in version to version or proposed updates in a pull request.
* A version of Antora or similar that shows what portions of a spec are tested/completed/known good. (See the following section on “spec-driven development.”)
* A version of [Zola](https://getzola.org), the static site generator that I use for most of my web sites, that accepts Asciidoc formatted text as input. (See [Project proposal: Asciidoc support in Zola](https://zola.discourse.group/t/project-proposal-asciidoc-support-in-zola/2867).)

For now I’m focused on driving the rendering library to being complete enough for those projects to start.

## Spec-driven coverage

If you know me from other projects, you know that I value high code coverage. I’m building this renderer under the same discipline that carried [`asciidoc-parser`](https://github.com/asciidoc-rs/asciidoc-parser) to extremely high coverage.

With this project, as with the parser, I’m continuing an experiment in what I call **“spec-driven development.”** Since I started, that phrase has taken on a different and now more widely used meaning — [writing a structured specification up front so that an AI coding agent can implement it](https://github.blog/ai-and-ml/generative-ai/spec-driven-development-with-ai-get-started-with-a-new-open-source-toolkit/), as popularized by tooling such as [GitHub’s Spec Kit](https://github.com/github/spec-kit). That is _not_ what I mean here. In my sense the specification already exists — it’s the AsciiDoc language description — and I’m driving the implementation _toward_ it: not only am I monitoring [coverage of the _code_](https://app.codecov.io/gh/asciidoc-rs/asciidoc-html5) but also [coverage of the _spec_](https://app.codecov.io/gh/asciidoc-rs/asciidoc-html5/tree/main/ref%2Fasciidoc-lang%2Fdocs%2Fmodules).

That spec coverage is generated by a small [`sdd`](sdd/) tool that reads spec markers in the test suites of both crates in this workspace and maps them back to two sets of sources: the AsciiDoc language description under [`ref/asciidoc-lang`](ref/asciidoc-lang), and the [Asciidoctor](https://asciidoctor.org) reference test suite under [`ref/asciidoctor`](ref/asciidoctor) that this renderer is validated against. As I read page-by-page, line-by-line and write tests to verify that the implementation matches the specification(\*), those tests light up the corresponding spec lines as covered. As with the parser, I expect this to slow progress considerably, in exchange for an implementation I can trust.

(\*) Yes, I’m aware that the Asciidoc language authors consider this a “language description,” not a specification. I’m splitting the difference here.

## Documentation

The documentation suite lives under [`docs/`](docs/) as an [Antora](https://antora.org) component. It covers the [API](docs/modules/api/pages/index.adoc), the [CLI](docs/modules/cli/pages/index.adoc), and the HTML that they produce, and will eventually become part of a larger `asciidoc-rs.org` site. To preview it locally you need [Node.js](https://nodejs.org); then, from the repository root:

```sh
npm install
npm run docs   # builds with antora-playbook-local.yml
```

Open `build/site/index.html` in your browser.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

### License for reference materials

This dual license applies to the `asciidoc-html5` and `adoc` crates and to
everything in this repository **except** the [`ref/`](ref) folder, which holds
verbatim, pinned copies of upstream materials kept as references for
spec-driven development. Each subfolder of `ref/` carries its own upstream
license, distinct from this repository's `MIT OR Apache-2.0` dual license.

[`ref/asciidoctor/`](ref/asciidoctor) contains a verbatim copy of documentation
and test materials from the [Asciidoctor](https://asciidoctor.org) project,
taken at the `v2.0.26` release tag. Those materials are the work of the
Asciidoctor authors and remain under Asciidoctor's own license — the **MIT
License**, Copyright (C) 2012-present Dan Allen, Sarah White, Ryan Waldron, and
the individual contributors to Asciidoctor. See
[`ref/asciidoctor/README.md`](ref/asciidoctor/README.md) and
[`ref/asciidoctor/LICENSE`](ref/asciidoctor/LICENSE) for details.

[`ref/asciidoc-lang/`](ref/asciidoc-lang) contains a pinned snapshot of the
documentation site from the [AsciiDoc Language](https://gitlab.eclipse.org/eclipse/asciidoc-lang/asciidoc-lang)
project (the Eclipse Foundation's official AsciiDoc language description), kept
here as the spec to develop and measure coverage against. That documentation is
licensed **CC-BY-4.0** and the project as a whole under **EPL-2.0**, separate
from this repository's dual license. See
[`ref/asciidoc-lang/README.md`](ref/asciidoc-lang/README.md) and
[`ref/asciidoc-lang/docs/LICENSE`](ref/asciidoc-lang/docs/LICENSE) for details.
