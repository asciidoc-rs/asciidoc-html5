#!/usr/bin/env python3
"""Builds the fuzz seed corpus from the repository's own AsciiDoc material.

Seeds come from two places:

* every `.adoc` file under `ref/` and `docs/`, and
* every string literal passed directly to a function that takes AsciiDoc
  source, such as `convert(...)`, in the library's own sources and tests.

Each seed starts with the two bytes that pick the conversion options, which vary
from seed to seed. It is written to `corpus/convert/` under a content-hash file
name, so re-running the script never disturbs entries the fuzzer has added
itself.

Usage, from the `fuzz/` directory:

    python3 seed_corpus.py
"""

import hashlib
import pathlib
import re
import sys

FUZZ_DIR = pathlib.Path(__file__).resolve().parent
REPO = FUZZ_DIR.parent
CORPUS = FUZZ_DIR / "corpus" / "convert"

# The opening of a string literal passed straight to a function that takes
# AsciiDoc source (or a test helper that does): a plain literal, or a raw
# literal with any number of hashes.
SOURCE_CALL = re.compile(r'\b(?:convert|embed|load|page|plan)\w*\(\s*(r(#*)"|")')

SIMPLE_ESCAPES = {
    "n": "\n",
    "r": "\r",
    "t": "\t",
    "0": "\0",
    "\\": "\\",
    '"': '"',
    "'": "'",
}


def read_plain_literal(src, start):
    """Decodes a non-raw Rust string literal whose body begins at `start`."""

    out = []
    i = start
    while i < len(src):
        ch = src[i]
        if ch == '"':
            return "".join(out)

        if ch != "\\":
            out.append(ch)
            i += 1
            continue

        esc = src[i + 1 : i + 2]
        if esc in SIMPLE_ESCAPES:
            out.append(SIMPLE_ESCAPES[esc])
            i += 2

        elif esc == "\n":
            # A line continuation skips the newline and any leading whitespace
            # on the next line.
            i += 2
            while i < len(src) and src[i] in " \t\r\n":
                i += 1

        elif esc == "u":
            close = src.index("}", i)
            out.append(chr(int(src[i + 3 : close].replace("_", ""), 16)))
            i = close + 1

        elif esc == "x":
            out.append(chr(int(src[i + 2 : i + 4], 16)))
            i += 4

        else:
            return None

    return None


def extract_source_literals(path):
    src = path.read_text(encoding="utf-8")
    for match in SOURCE_CALL.finditer(src):
        body_start = match.end()
        if match.group(1) == '"':
            literal = read_plain_literal(src, body_start)
        else:
            terminator = '"' + match.group(2)
            end = src.find(terminator, body_start)
            literal = None if end < 0 else src[body_start:end]

        if literal:
            yield literal


def collect_seeds():
    seeds = set()
    for directory in ("ref", "docs"):
        for path in sorted((REPO / directory).rglob("*.adoc")):
            # One of the vendored files is a link to a file that isn't here.
            if path.is_file():
                seeds.add(path.read_text(encoding="utf-8", errors="replace"))

    for path in sorted((REPO / "html5" / "src").rglob("*.rs")):
        seeds.update(extract_source_literals(path))

    return sorted(seeds)


def option_bytes(seed):
    """Picks the option bytes from the seed's own hash, so that they stay the
    same when other seeds come or go."""

    return hashlib.sha1(seed).digest()[:2]


def main():
    CORPUS.mkdir(parents=True, exist_ok=True)

    seeds = [seed.encode("utf-8") for seed in collect_seeds()]
    for seed in seeds:
        data = option_bytes(seed) + seed
        (CORPUS / hashlib.sha1(data).hexdigest()).write_bytes(data)

    print(f"wrote {len(seeds)} seeds to {CORPUS}", file=sys.stderr)


if __name__ == "__main__":
    main()
