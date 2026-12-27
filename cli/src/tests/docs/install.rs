use crate::{tests::sdd::*, Cli};

track_file!("docs/modules/ROOT/pages/install.adoc");

// This crate's "Install and Update" page. The instructions run Cargo, which the
// tests can't do here, so they are non-normative. What can be checked is the
// version of Rust that the page asks for, and what `adoc --version` prints.

non_normative!(
    r#"
= Install and Update
:navtitle: Install and Update
:description: How to install the adoc command and how to add the asciidoc-html5 library to a project.

The `adoc` command and the `asciidoc-html5` library are published on
https://crates.io[crates.io], the package registry of Rust.

[NOTE]
====
The instructions on this page are non-normative documentation. The required version
of Rust and the output of `adoc --version` are normative: they are verified against
the implementation.
====

== Requirements

"#
);

#[test]
fn required_rust_version() {
    verifies!(
        r#"
You need Rust 1.97.0 or later, with its package manager Cargo. The
"#
    );

    assert_eq!(env!("CARGO_PKG_RUST_VERSION"), "1.97.0");
}

non_normative!(
    r#"
https://www.rust-lang.org/tools/install[Rust website] explains how to install both.
Once `adoc` is installed, it runs without them.

Every change is tested on Linux, macOS and Windows.

== Install the command

To install `adoc`, open a terminal and type:

 $ cargo install adoc

Cargo puts the command in the `.cargo/bin` directory of your home directory, which
the Rust installer adds to your PATH. To confirm that the command is available, type:

 $ adoc --version

"#
);

#[test]
fn prints_its_version() {
    verifies!(
        r#"
It prints `adoc` and the version that you have installed.

"#
    );

    // Clap gives the text for `--version` as an error to print and exit with.
    let error = <Cli as clap::Parser>::try_parse_from(["adoc", "--version"])
        .expect_err("prints the version");
    assert_eq!(error.kind(), clap::error::ErrorKind::DisplayVersion);
    assert_eq!(
        error.to_string(),
        format!("adoc {}\n", env!("CARGO_PKG_VERSION"))
    );
}

non_normative!(
    r#"
Cargo does not install the manual page. To make `man adoc` work, see
xref:cli:man1/adoc.adoc#install[Install the manual page].

Next, xref:convert-your-first-file.adoc[convert your first file].

== Update the command

To update `adoc` to the latest version, install it again:

 $ cargo install adoc

== Uninstall the command

 $ cargo uninstall adoc

== Add the library to a project

To use the library in a Rust project, type this in the directory of the project:

 $ cargo add asciidoc-html5

Then see xref:api:index.adoc[Use the API].

The library has not reached 1.0, so a new minor version (0.x) can change its API.
`cargo update` does not cross to such a version by itself.
"#
);
