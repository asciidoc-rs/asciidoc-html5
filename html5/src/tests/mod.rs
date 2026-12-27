//! Tests that live under `src/tests` so the workspace's `sdd` spec-coverage
//! tool can discover their spec markers (see `sdd/README.md`).
//!
//! Behavioral unit tests for an individual module stay next to that module's
//! code. This tree holds the tests that are tied to a tracked specification or
//! documentation file, plus the shared no-op coverage markers in [`sdd`]. The
//! exceptions are [`page_frame`] and [`render_warnings`], whose subjects span
//! several modules.

mod asciidoc_lang;
mod asciidoctor;
mod asciidoctor_rb;
mod assert_html;
mod docs;
mod labels;
mod neutralize_datetime;
mod page_frame;
mod render_warnings;
mod sdd;
