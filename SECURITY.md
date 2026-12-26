# Security policy

## Reporting a vulnerability

**Please do not report security vulnerabilities through public GitHub issues, pull requests, or discussions.**

Instead, report them privately through GitHub's private vulnerability reporting: open the repository's [**Security** tab](https://github.com/asciidoc-rs/asciidoc-html5/security) and choose **Report a vulnerability**. If that link doesn't work for you, go to [this direct form](https://github.com/asciidoc-rs/asciidoc-html5/security/advisories/new).

Helpful details to include:

* The version (or commit) of `asciidoc-html5` or `adoc` that you tested.
* The safe mode, and any options or attributes that you set.
* A minimal AsciiDoc input that reproduces the problem, and the output or behavior you observed.
* What you think the impact is.

This is a personal project maintained on a best-effort basis. I'll acknowledge your report, keep you informed as I work on a fix, and credit you in the published advisory unless you'd prefer otherwise. Please give me a reasonable chance to release a fix before disclosing the issue publicly.

If the problem is in [`asciidoc-parser`](https://github.com/asciidoc-rs/asciidoc-parser), which handles inline markup, you can report it there or here.

## Supported versions

Until 1.0, security fixes are made on the latest release only; there are no backports to older 0.x minor versions. Please upgrade to the newest published version of [`asciidoc-html5`](https://crates.io/crates/asciidoc-html5) or [`adoc`](https://crates.io/crates/adoc) before reporting.

## What counts as a vulnerability

[Safe Modes](docs/modules/ROOT/pages/safe-modes.adoc) describes what a document can read and write in each safe mode. Examples of issues that are in scope:

* **Access to files that the safe mode should prevent**: under `safe` or `server`, a read outside the base directory or a write outside the output directory; under `secure`, any access that the page above does not list.
* **Access to the network** in any safe mode.
* **Less escaping than Asciidoctor**: input that becomes live HTML here but not in the output of Asciidoctor 2.0.26.
* **A document that changes what only the caller may set**, such as the safe mode, `allow-uri-read`, or the limits of the parser (`max-attribute-value-size` and so on).
* **Denial of service on untrusted input**: a panic, a process abort, or super-linear time or memory use triggered by a small document. Known performance problems are tracked in public issues; please check those before reporting.

## What is not a vulnerability

These behaviors are intentional and documented:

* **Raw HTML from passthroughs, attribute references and inline SVG images.** The output is not sanitized, and no safe mode changes that. If you serve HTML rendered from untrusted input, you must sanitize it; see [Security: rendering untrusted input](README.md#security-rendering-untrusted-input) in the README.
* **What `unsafe` allows.** It is the default of the `adoc` command, as it is for `asciidoctor`, and it lets a document read any file that the process can read. Use another mode for untrusted input.
* **A change to the files during a conversion.** The check that a file is in the base directory comes before the file is opened. Someone who can put a symbolic link in its place between the two can get around the check.
* **The size of the files that are read.** Stylesheets, docinfo files, SVG images and embedded images have no size limit.
* **Behavior that matches Asciidoctor in the same safe mode**, such as a table of contents that is repeated by each `toc::[]` macro, which can make the output of a document much larger than its source.
