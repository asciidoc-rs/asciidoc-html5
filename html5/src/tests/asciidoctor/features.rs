use crate::{
    convert, convert_document, convert_file, convert_with, load,
    tests::{assert_html::assert_css, sdd::*},
    Options, SafeMode,
};

track_file!("ref/asciidoctor/docs/modules/ROOT/pages/features.adoc");

// Asciidoctor's page of features. Verified here are the ones that this crate
// has as well: HTML with a stylesheet and the usual integrations, docinfo,
// highlight.js, and an API that loads and converts in separate steps. The rest
// is about Ruby, other formats, extensions and the ecosystem, and is
// non-normative. `docs/modules/ROOT/pages/features.adoc` says what this project
// does and does not have.

non_normative!(
    r#"
= Features
:description: This page highlights the features of Asciidoctor that make it a great choice for processing and publishing your AsciiDoc content.

{description}

== Readily available with no dependencies

Asciidoctor is written in Ruby, which means it must be run on a Ruby language runtime (including JRuby).
But that's its only requirement.
Asciidoctor is packaged and distributed as a gem named {url-rubygems}/asciidoctor[asciidoctor^] to the package repository at {url-rubygems}[RubyGems.org^].
The gem can be installed on *any operating system* that Ruby supports using Ruby's package management tools (gem or bundle).
Asciidoctor itself has no dependencies.

But what if you aren't familiar with Ruby or, for whatever reason, prefer not to install it?
No problem!
Thanks to xref:asciidoctorj::index.adoc[AsciidoctorJ] and xref:asciidoctor.js::index.adoc[Asciidoctor.js], you can run the same exact version of Asciidoctor on a Java Virtual Machine (JVM) or JavaScript runtime, respectively.
That means you don't need a Ruby runtime installed on your machine after all.
AsciidoctorJ uses JRuby internally, whereas Asciidoctor.js relies on a Ruby-like runtime written in JavaScript.

Whether you're working in Ruby, Java, or JavaScript, Asciidoctor is readily available for you to start using.
Only when you get into add-on converters and extensions do you need to install dependencies.

== Quick wins

"#
);

#[test]
fn html_out_of_the_box() {
    verifies!(
        r#"
Asciidoctor provides a nice out-of-the-box xref:html-backend:index.adoc[HTML experience], complete with a default stylesheet and built-in integrations like Font Awesome (for icons), Highlight.js (for source highlighting), and MathJax (for STEM processing).
"#
    );

    let html = convert_with(
        "= Doc\n:icons: font\n:source-highlighter: highlight.js\n:stem:\n\nstem:[a]",
        &Options::new().standalone(true).safe_mode(SafeMode::Safe),
    );
    assert_css(&html, "head > style", 1);
    assert!(html.contains("font-awesome"));
    assert!(html.contains("highlight.min.js"));
    assert!(html.contains("MathJax.js"));
}

non_normative!(
    r#"
When you're just getting into using AsciiDoc for writing, Asciidoctor's HTML output should be sufficient for all of your publishing needs.

The following before and after picture gives you an idea of what to expect:

image::source-vs-output.png[AsciiDoc source vs HTML output]

If you're looking for more advanced output, or you have an existing DocBook toolchain in place, you can instead xref:docbook-backend:index.adoc[convert to DocBook] and feed the result into that pipeline.
Once you get more familiar with AsciiDoc and Asciidoctor, you can explore customizing the built-in converter using templates or using add-on converters to produce other output formats such as PDF and EPUB 3.
So there is plenty of room to grow.

== Built-in and add-on converters

Asciidoctor provides converters for three output formats by default: xref:html-backend:index.adoc[HTML 5], xref:docbook-backend:index.adoc[DocBook 5], and xref:manpage-backend:index.adoc[man page] (short for manual page).
These converters are designed to cover a majority of users`' needs for basic preview and publishing.

"#
);

#[test]
fn html_can_be_published() {
    verifies!(
        r#"
The *HTML* converter provides a result you can publish to the web straight away without any tweaking.
"#
    );

    let html = convert_with("= Doc\n\nText.", &Options::new().standalone(true));
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert_css(&html, "html > head > title", 1);
    assert_css(&html, "html > body #content p", 1);
}

non_normative!(
    r#"
The *DocBook* converter allows you to leverage an existing publishing toolchain or migrate the content to a different authoring format (without the tool needing to know how to parse AsciiDoc).
The *man page* converter drastically lowers the barrier to making system help files.

But it doesn't end there.
The converter interface in Asciidoctor is an extension point.
That means it can be used to create converters for any output format imaginable.
And there's an ecosystem of additional converters already available in the Asciidoctor project.
You can find converters for creating *PDF*, *EPUB 3*, *Reveal.js slides*, and more from AsciiDoc.
Asciidoctor also provides advanced docinfo support for injecting colophon (such as content scripts) into the header and footer of the output file.

A single input format, AsciiDoc, gains you a plethora of output formats.

== Custom converter or templates

While Asciidoctor provides a built-in converter for producing publish-ready HTML, *all the HTML that Asciidoctor generates can be changed.*
There are two ways to modify the HTML that Asciidoctor produces: a custom converter or converter templates.

If you're an experienced programmer, you may lean towards the *custom converter*.
You can extend the built-in HTML converter and override the methods that handle the conversion for any node in the document tree.

If your expertise is more on the technical writing side, you may find the *converter templates* to be more approachable.
The templates can be written in any template language supported by the Tilt template abstraction library, such as ERB, Haml, or Slim.
These templates augment the built-in converter by replacing the processing for a node in the document.
You introduce one template for each type of node for which you want to control conversion.
Templates allow you to apply logic around chunks of HTML (or HTML-like) markup.

Just know that if the HTML that Asciidoctor produces isn't working for you, you can change it.

== Syntax highlighting

If you're writing technical documentation that presents snippets of source code or configuration, you can enhance the display of those source blocks using syntax highlighting (aka source highlighting).
Syntax highlighting is the practice of colorizing (or otherwise emphasizing) keywords and syntax elements in a structured programming or configuration language.
Here's an example to give you an idea:

[,ruby]
----
phrase = "I love AsciiDoc"
puts phrase

# now say it like you mean it
5.times { puts %(#{phrase}!) }
----

"#
);

// Rouge, the other one that the page names, runs during the conversion, which
// this crate does not do. Themes, line numbers and highlighted lines are, for
// highlight.js, up to its own options.
#[test]
fn highlight_js_only_needs_an_attribute() {
    verifies!(
        r#"
Asciidoctor provides adapters for several popular syntax highlighters, including Rouge and Highlight.js.
Aside from installing the library (if necessary), all you need to do is set a document attribute on your document and Asciidoctor will handle the rest.
"#
    );

    let html = convert_with(
        "[,ruby]\n----\nputs 1\n----",
        &Options::new()
            .safe_mode(SafeMode::Safe)
            .attribute("source-highlighter", "highlight.js"),
    );
    assert_css(&html, "pre.highlightjs > code.language-ruby.hljs", 1);
}

non_normative!(
    r#"
From there, you can configure the behavior of the syntax highlighter, such as changing the style/theme, enabling line numbers, and block highlighting select lines.

== Multiple interfaces: CLI and API

Asciidoctor offers two interfaces for processing AsciiDoc content: a commandline interface (CLI) and an application programming interface (API).

The *CLI* is designed as a simple tool for non-programmers who want to convert AsciiDoc without having to write a program or for converting content in an automated environment such as CI.
Many of the processing options are accessible from the CLI using option flags.
When you're first starting out with Asciidoctor, you'll most likely interact with it via the CLI.
Although the CLI itself does not require any programming, it can still load extension code that augments processing.

NOTE: If you're migrating from AsciiDoc.py, the `asciidoctor` CLI is a drop-in replacement for the `asciidoc` CLI.

The *API* is designed for programmers who want to take their AsciiDoc processing further.
Like with the CLI, you can use the API to convert documents.
But it's not all about conversion to an output format.
//Alternately, you can load the document just to inspect its contents.
"#
);

#[test]
fn load_and_convert_are_separate() {
    verifies!(
        r#"
Asciidoctor parses and converts the source document in discrete steps.
This makes conversion optional and gives programs the opportunity to extract, add, or replace content in the document by interacting with the document object model.
"#
    );

    let source = "== A\n\nText.";
    let document = load(source);
    assert!(document.catalog().contains_id("_a"));
    assert_eq!(convert_document(&document), convert(source));
}

#[test]
fn embedded_document() {
    verifies!(
        r#"
//Developers can use the full power of the Ruby programming language to play with the content in the document.
Or you may want to leverage the ability to convert to an embedded document for integrating with other applications, such as a static site generator.
"#
    );

    let embedded = convert("Text.");
    assert!(embedded.starts_with("<div class=\"paragraph\">"));
}

non_normative!(
    r#"
The API also provides an extension SPI that you can use to augment the processor, such as to introduce new syntax, mutate the parsed document before conversion, or tweak the output after conversion.

TIP: The API is written in Ruby, but also accessible from JVM languages or JavaScript when using AsciidoctorJ or Asciidoctor.js, respectively.

"#
);

// The `adoc` crate's tests cover files and piped input for the command.
#[test]
fn files_and_strings() {
    verifies!(
        r#"
Both the CLI and API have the ability to process both AsciiDoc files and AsciiDoc source passed in as a string.

"#
    );

    let path = std::env::temp_dir().join(format!("adoc-ref-features-{}.adoc", std::process::id()));
    std::fs::write(&path, "Text.").expect("write scratch file");
    let html = convert_file(&path);
    let _ = std::fs::remove_file(&path);

    assert!(html.expect("converts").contains("<p>Text.</p>"));
    assert!(convert("Text.").contains("<p>Text.</p>"));
}

non_normative!(
    r#"
== Impressive performance and strong security

No coverage of Asciidoctor would be complete without mention of its speed.
Asciidoctor is about as fast as any program that runs in Ruby can be.
It can load, parse, and convert a 100K AsciiDoc document in about a tenth of a second (~ 1MB/s).
That's more than 100x as fast as AsciiDoc.py, the original AsciiDoc implementation.

Asciidoctor's speed is good news for developer productivity and good news for server-side applications that need to convert AsciiDoc markup.
It also means that preview tools like the browser extension can present a preview of the AsciiDoc content in HTML in near real time.

"#
);

#[test]
fn safe_modes_keep_files_out_of_reach() {
    verifies!(
        r#"
Asciidoctor also has the ability to run securely by offering several xref:safe-modes.adoc[security (aka safe) modes].
By using one of these safe modes, you don't have to worry about the processor accessing sensitive files or even the file system in highly secure environments.
"#
    );

    // This file exists, and `secure` still does not let the document read it.
    let options = Options::new().base_dir(env!("CARGO_MANIFEST_DIR"));
    let source = "include::Cargo.toml[]";
    let html = convert_with(source, &options.clone().safe_mode(SafeMode::Safe));
    assert!(html.contains("asciidoc-html5"));
    let html = convert_with(source, &options.safe_mode(SafeMode::Secure));
    assert!(!html.contains("asciidoc-html5"));
}

non_normative!(
    r#"
In addition to its performance, these security levels make Asciidoctor well-suited for server-side deployments.

== Access to an ecosystem of extensions and tools

Installing Asciidoctor is just the beginning of your publishing experience.
Asciidoctor gives you access to a {url-org}[healthy ecosystem of extensions and tools^], ranging from add-on converters, to extended syntax, to build plugins, to integrated writing and preview environments.

One popular extension is xref:diagram-extension::index.adoc[Asciidoctor Diagram].
When loaded, Asciidoctor Diagram allows you to make diagrams from plain text (much like AsciiDoc does for writing).
Asciidoctor Diagram does this by extending the syntax of AsciiDoc to recognize specially marked literal blocks.
It takes the text inside those blocks, passes it through one of the diagramming tools it integrates with, and reinserts the image back into the document as it is being processed.
The result is that the diagram source in the AsciiDoc document becomes an image in the generated output.

Another popular tool is the {url-org}/asciidoctor-browser-extension[browser extension^].
When this extension is installed, you can browse to an AsciiDoc file on your local storage or on the web and the browser will show you the converted HTML *instead of* the AsciiDoc source.
That means you can get the out-of-the-box HTML experience that Asciidoctor provides without even having to run a command or script.
The extension running in the browser does everything for you.

These are just two examples.
There are plenty more possibilities to explore in the ever-growing Asciidoctor ecosystem.
All the components of this ecosystem work together to achieve one goal, to make writing in AsciiDoc a rewarding and productive experience.
"#
);
