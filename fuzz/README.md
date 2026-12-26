# Fuzz target for `asciidoc-html5`

This is a [cargo-fuzz] (libFuzzer) target for the renderer. The crate is kept
out of the main workspace (it declares its own `[workspace]`), so
`cargo test --workspace` and the rest of CI on stable never build it.

The one target, `convert`, loads a document, converts it to HTML and renders its
outline. The first two input bytes pick the options: the safe mode, standalone
or embedded output, `toc`, `sectnums`, `icons`, `stem`, `data-uri`, `docinfo`,
`source-highlighter`, `linkcss`, source locations and the `inline` doctype. The
rest is split on NUL: the first piece is the document and the others are the
files that an include, a docinfo file or an image can resolve to, chosen by a
hash of the name. A file whose content is just `!` resolves as not found.
Nothing is read from disk.

A panic, a stack overflow, an out-of-memory, or a timeout is a finding. The
target is built with debug assertions and overflow checks on, because some
mistakes only panic then.

## Setup

```sh
rustup toolchain install nightly
cargo install cargo-fuzz --locked
```

## Seed corpus

`seed_corpus.py` builds the seed corpus into `corpus/convert/` (which is not
checked in). It uses every `.adoc` file under `ref/` and `docs/`, and the string
literals that the library's own tests convert. Re-running it is safe: seeds are
named by content hash, so entries the fuzzer added are left alone.

```sh
cd fuzz
python3 seed_corpus.py
```

## Running

Run the target from the `fuzz/` directory, with the AsciiDoc token dictionary
and memory limits:

```sh
cargo +nightly fuzz run convert corpus/convert -- \
  -dict=asciidoc.dict -max_total_time=600 -timeout=10 \
  -rss_limit_mb=2048 -malloc_limit_mb=1024 -max_len=16384
```

`-timeout` turns conversion time that grows faster than the input into a
finding, so keep it short. Avoid high `-fork`/`-jobs` counts: each worker uses
several hundred megabytes under AddressSanitizer.

Findings are written to `artifacts/convert/`. To reproduce one, or to shrink it:

```sh
cargo +nightly fuzz run convert artifacts/convert/crash-…
cargo +nightly fuzz tmin convert artifacts/convert/crash-…
```

Most of the code that runs is `asciidoc-parser`, which has fuzz targets of its
own. A finding there belongs in that repository. A fixed finding gets a
regression test that cites its GitHub issue.

## Expected growth

Every `toc::[]` macro renders the whole table of contents, as in Asciidoctor, so
a document with many of them converts to output that grows with the square of its
size. `-max_len` keeps that within the limits above.

## CI

`.github/workflows/fuzz.yml` runs the target for five minutes every week, and on
demand from the Actions tab. It never runs on pull requests.

[cargo-fuzz]: https://rust-fuzz.github.io/book/cargo-fuzz.html
