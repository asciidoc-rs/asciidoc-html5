//! Converts arbitrary UTF-8 input to HTML under fuzzer-chosen options.
//!
//! Input layout: the first two bytes pick the options (see [`options`]). The
//! rest must be UTF-8 and is split on NUL characters. The first piece is the
//! document, and the others are the files that an include, a docinfo file or an
//! image may resolve to. Each file name is mapped to one of them by a hash, so
//! the fuzzer can steer a particular name to a particular file. A file whose
//! content is exactly `!` resolves as not found.
//!
//! Nothing is read from disk, so a finding does not depend on the machine.

#![no_main]

use std::sync::Arc;

use asciidoc_html5::{
    asciidoc_parser::parser::{
        DocinfoContext, DocinfoFileHandler, ImageContext, ImageFileHandler, IncludeContent,
        IncludeContext, IncludeFileHandler, IncludeResolution, SvgContext, SvgFileHandler,
    },
    convert_document, convert_outline, load_with, Doctype, Options, ReferenceTime, SafeMode,
};
use libfuzzer_sys::fuzz_target;

#[derive(Clone, Debug)]
struct FuzzFiles(Arc<[String]>);

impl FuzzFiles {
    fn get(&self, name: &str) -> Option<String> {
        let hash = name.bytes().fold(0usize, |acc, b| {
            acc.wrapping_mul(31).wrapping_add(usize::from(b))
        });

        let index = hash.checked_rem(self.0.len())?;
        self.0.get(index).filter(|file| *file != "!").cloned()
    }
}

impl IncludeFileHandler for FuzzFiles {
    fn resolve_target(&self, context: &IncludeContext<'_>) -> IncludeResolution {
        self.get(context.target())
            .map_or(IncludeResolution::NotFound, |file| {
                IncludeContent::new(file).into()
            })
    }
}

impl DocinfoFileHandler for FuzzFiles {
    fn resolve_docinfo(&self, context: &DocinfoContext<'_>) -> Option<String> {
        self.get(context.file_name())
    }
}

impl SvgFileHandler for FuzzFiles {
    fn resolve_svg(&self, context: &SvgContext<'_>) -> Option<String> {
        self.get(context.target())
    }
}

impl ImageFileHandler for FuzzFiles {
    fn resolve_image(&self, context: &ImageContext<'_>) -> Option<Vec<u8>> {
        self.get(context.target()).map(String::into_bytes)
    }
}

/// Builds the options that the two leading input bytes ask for.
///
/// The attributes are soft-set, so the document can still change them.
fn options(first: u8, second: u8, files: FuzzFiles) -> Options {
    let flag = |byte: u8, bit: u8| byte & (1 << bit) != 0;

    let safe_mode = match first % 4 {
        0 => SafeMode::Unsafe,
        1 => SafeMode::Safe,
        2 => SafeMode::Server,
        _ => SafeMode::Secure,
    };

    // The parser's default include budget (10000 includes and 64 MiB) bounds
    // the expansion too, but a run that spends all of it takes long enough to
    // read as a timeout.
    let mut options = Options::new()
        .safe_mode(safe_mode)
        .standalone(flag(first, 2))
        .source_locations(flag(second, 0))
        .reference_time(ReferenceTime::from_unix_timestamp(0))
        .input_mtime(ReferenceTime::from_unix_timestamp(0))
        .attribute("max-include-count", "200")
        .attribute("max-include-size", "1048576")
        .include_file_handler(files.clone())
        .docinfo_file_handler(files.clone())
        .svg_file_handler(files.clone())
        .image_file_handler(files)
        .render_warning_handler(|warning| {
            let _ = format!("{warning} {warning:?}");
        });

    if flag(first, 3) {
        options = options.set_default("toc");
    }

    if flag(first, 4) {
        options = options.set_default("sectnums");
    }

    if flag(first, 5) {
        let icons = if flag(second, 1) { "font" } else { "image" };
        options = options.attribute_default("icons", icons);
    }

    if flag(first, 6) {
        options = options.set_default("stem");
    }

    if flag(first, 7) {
        options = options.set_default("data-uri");
    }

    if flag(second, 2) {
        options = options.attribute_default("docinfo", "shared,private");
    }

    if flag(second, 3) {
        let highlighter = if flag(second, 4) {
            "highlight.js"
        } else {
            "prettify"
        };
        options = options.attribute_default("source-highlighter", highlighter);
    }

    if flag(second, 5) {
        options = options.set_default("linkcss");
    }

    // An `inline` document has a single block, so make it the rare case.
    if second >> 6 == 3 {
        options = options.doctype(Doctype::Inline);
    }

    options
}

fuzz_target!(|data: &[u8]| {
    let [first, second, text @ ..] = data else {
        return;
    };

    let Ok(text) = std::str::from_utf8(text) else {
        return;
    };

    let mut pieces = text.split('\0');
    let source = pieces.next().unwrap_or_default();
    let files = FuzzFiles(pieces.map(str::to_owned).collect());

    let doc = load_with(source, &options(*first, *second, files));
    let _ = convert_document(&doc);
    let _ = convert_outline(&doc);
});
