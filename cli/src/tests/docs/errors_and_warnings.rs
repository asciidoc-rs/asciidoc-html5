use crate::tests::{messages::Scratch, sdd::*};

track_file!("docs/modules/ROOT/pages/errors-and-warnings.adoc");

// This crate's "Errors and Warnings" page: the messages that `adoc` prints.
// Each row of a table is verified by a document that causes the message. The
// one exception, which the page points out, is an include file that can't be
// read: that can't be set up in a way that holds on Windows, or for a
// superuser.

/// Checks each document in `cases` against the start of the message expected
/// for it.
fn check(dir: &Scratch, cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        dir.assert_message(&[], source, expected);
    }
}

non_normative!(
    r#"
= Errors and Warnings
:navtitle: Errors and Warnings
:description: The messages that the adoc command prints about a document, their levels, and what to do about each.

`adoc` prints a message to standard error when something in a document looks wrong,
or when it cannot do what you asked. This page lists those messages by level. To
silence them, to see more of them, or to make them fail a build, see
xref:cli:control-warnings.adoc[].

[NOTE]
====
The explanations on this page are non-normative documentation. The messages it
lists are normative: they are verified against the implementation, except where the
page says otherwise.
====

"#
);

#[test]
fn levels() {
    verifies!(
        r#"
== Levels

A message about a document gives its level, the name of the document, usually the
line, and what was found:

 adoc: WARNING: guide.adoc: line 2: list item index: expected 2, got 3

The levels have the same names and meanings as in Asciidoctor:

`DEBUG`:: Something that may be intended, such as a block style for an extension.
Only shown with `-v`.

`INFO`:: A possible problem. Only shown with `-v`.

`WARNING`:: A likely problem. The document is still converted, but the output is
probably not what you expected.

`ERROR`:: A definite problem, such as a missing file. The document is still
converted, but something is missing or out of place.

A failure stops `adoc` with exit code 1. Its message has no level. Asciidoctor labels
it `FAILED`. The failures listed below happen before anything is written. If a file
cannot be written later on, there can be output already, such as an HTML file whose
stylesheet could not be copied.

In the messages below, `<x>` and `<y>` stand for a detail of the document, `<file>`
for the name or path of a file, and `<uri>` for a web address. The messages are
always in English, and their wording can change in a new version.

"#
    );

    let dir = Scratch::new("docs-levels");

    // Debug and info messages need `-v`, which `messages` passes.
    let source = "<<a>>\n\n[a]\nb\n\n1. a\n3. b\n\ninclude::c.adoc[]\n";
    let messages = dir.messages(&[], source);
    for expected in [
        "INFO: <stdin>: line 1: ",
        "DEBUG: <stdin>: line 4: ",
        "WARNING: <stdin>: line 7: list item index: expected 2, got 3",
        "ERROR: <stdin>: line 9: ",
    ] {
        assert!(
            messages.iter().any(|message| message.starts_with(expected)),
            "{expected}: {messages:#?}"
        );
    }
    assert!(std::path::Path::new(&dir.path("output.html")).exists());

    let input = dir.write("guide.adoc", "1. first\n3. third\n");
    assert_eq!(
        dir.messages(&[&input], ""),
        ["WARNING: guide.adoc: line 2: list item index: expected 2, got 3"]
    );

    // A failure has no level and leaves no output.
    let failed = dir.path("failed.html");
    let messages = dir.messages(&["-b", "pdf", "-o", &failed], "a\n");
    assert_eq!(messages.len(), 1);
    assert!(messages[0].starts_with("unsupported backend"));
    assert!(!std::path::Path::new(&failed).exists());

    // One that comes after the HTML was written does leave it: here, a
    // directory is where the copy of the stylesheet should go.
    std::fs::create_dir(dir.path("asciidoctor.css")).expect("create a directory");
    let late = dir.path("late.html");
    let messages = dir.messages(&["-a", "linkcss", "-o", &late], "a\n");
    assert_eq!(messages.len(), 1);
    assert!(messages[0].starts_with("could not copy the stylesheet"));
    assert!(std::path::Path::new(&late).exists());
}

#[test]
fn debug_and_info_messages() {
    verifies!(
        r#"
== Debug messages

[cols="1,1"]
|===
|Message |What it means

|`unknown style for <y> block: <x>`
|The block or paragraph has a style that `adoc` does not know, so the style is
ignored. The style may be meant for an Asciidoctor extension, which `adoc` cannot
run.

|`unknown name for block macro: <x>`
|A line looks like a block macro, but `adoc` does not know the name, so the line stays
text. The macro may be meant for an Asciidoctor extension, which `adoc` cannot run.
An `include` directive that is left as text gives this message too.
|===

== Info messages

[cols="1,1"]
|===
|Message |What it means

|`possible invalid reference: <x>`
|A cross reference names an ID that is not in the document.

|`dropping line containing reference to missing attribute: <x>`
|The attribute is not set, and `attribute-missing` is `drop-line`.

|`include dropped due to missing attribute: <x>`
|The path uses an attribute that is not set, and `attribute-missing` is `drop-line`.
If it is `warn`, this is a warning.

|`optional include dropped due to missing attribute: <x>`
|The same for an include with `opts=optional`, if `attribute-missing` is `warn`.

|`optional include dropped because include file not found: <file>`
|The include has `opts=optional`, and there is no such file. The message has
`not readable` or `not decodable` instead if the file is there but cannot be used.
|===

"#
    );

    let dir = Scratch::new("docs-debug");
    check(
        &dir,
        &[
            (
                "[a]\n----\nb\n----\n",
                "DEBUG: <stdin>: line 2: unknown style for listing block: a",
            ),
            (
                "[a]\nb\n",
                "DEBUG: <stdin>: line 2: unknown style for paragraph block: a",
            ),
            (
                "a::b[]\n",
                "DEBUG: <stdin>: line 1: unknown name for block macro: a",
            ),
            (
                "\\include::a.adoc[]\n",
                "DEBUG: <stdin>: line 1: unknown name for block macro: include",
            ),
            (
                "<<a>>\n",
                "INFO: <stdin>: line 1: possible invalid reference: a",
            ),
            (
                ":attribute-missing: drop-line\n\n{a}\n",
                "INFO: <stdin>: line 3: dropping line containing reference to missing attribute: a",
            ),
            (
                ":attribute-missing: drop-line\n\ninclude::{a}.adoc[]\n",
                "INFO: <stdin>: line 3: include dropped due to missing attribute: \
                 include::{a}.adoc[]",
            ),
            (
                ":attribute-missing: warn\n\ninclude::{a}.adoc[opts=optional]\n",
                "INFO: <stdin>: line 3: optional include dropped due to missing attribute: \
                 include::{a}.adoc[opts=optional]",
            ),
            (
                "include::a.adoc[opts=optional]\n",
                "INFO: <stdin>: line 1: optional include dropped because include file not found: \
                 a.adoc",
            ),
        ],
    );
}

non_normative!(
    r#"
== Warnings

"#
);

#[test]
fn structure() {
    verifies!(
        r#"
=== Structure

[cols="1,1"]
|===
|Message |What it means

|`closing marker for delimited block not found`
|The block runs to the end of the document. Look for a delimiter that is missing or
has another length than the first one.

|`section heading level skipped (expected <x>, found <y>)`
|A section is more than one level below the section that it is in. The first number is
the level that it can have at most.

|`section heading level exceeds maximum (maximum 5, found <x>)`
|The deepest section has six equals signs.

|`section heading level <x> is outside the supported range 1-5; clamped to <y>`
|The `leveloffset` attribute moves the section too far down. If it moves the section
too far up, this is an error.

|`leveloffset <x> places every section heading outside the supported range 1-5`
|No section can have a valid level with this `leveloffset`.

|`document header wasn't terminated by a blank line (this line can't be parsed as part of a document header)`
|Put a blank line between the document header and the text.

|`a block title or attribute list was found without a subsequent block`
|A block title, an ID or an attribute list is the last thing in the document or in a
block. It has no effect.

|`unsupported doctype '<x>': adoc only produces the article doctype`
|The document sets another `doctype`. It is converted as an article.
|===

"#
    );

    let dir = Scratch::new("docs-structure");
    check(
        &dir,
        &[
            (
                "----\na\n",
                "WARNING: <stdin>: line 1: closing marker for delimited block not found",
            ),
            (
                "== A\n\n==== B\n",
                "WARNING: <stdin>: line 3: section heading level skipped (expected 2, found 3)",
            ),
            (
                "== A\n\n======= B\n",
                "WARNING: <stdin>: line 3: section heading level exceeds maximum (maximum 5, \
                 found 6)",
            ),
            (
                ":leveloffset: 5\n\n== A\n",
                "WARNING: <stdin>: line 3: section heading level 6 is outside the supported \
                 range 1-5; clamped to 5",
            ),
            (
                "= A\n\n:leveloffset: -1\n\n== B\n",
                "ERROR: <stdin>: line 5: section heading level 0 is outside the supported \
                 range 1-5; clamped to 1",
            ),
            (
                ":leveloffset: 50\n\n== A\n",
                "WARNING: <stdin>: line 1: leveloffset 50 places every section heading outside \
                 the supported range 1-5",
            ),
            (
                "= A\nb c\nv1\nd\n",
                "WARNING: <stdin>: line 4: document header wasn't terminated by a blank line \
                 (this line can't be parsed as part of a document header)",
            ),
            (
                "a\n\n.B\n",
                "WARNING: <stdin>: line 3: a block title or attribute list was found without a \
                 subsequent block",
            ),
            (
                "= A\n:doctype: book\n",
                "WARNING: <stdin>: line 2: unsupported doctype 'book': adoc only produces the \
                 article doctype",
            ),
        ],
    );
}

#[test]
fn block_attributes_and_ids() {
    verifies!(
        r#"
=== Block attributes and IDs

[cols="1,1"]
|===
|Message |What it means

|`duplicate ID: "<x>" is already registered`
|Two blocks or anchors have the same ID. Links go to the first one. The second one may
be in an included file.

|`multiple IDs were found in a shorthand element attribute; only the last one is used`
|An attribute list such as `[#cat#dog]` sets more than one ID.

|`a shorthand element attribute marker ('.', '#', or '%') was found with no subsequent text`
|An attribute list such as `[quote#]` has a marker without a name.

|`block anchor name is empty`
|There is nothing between the double square brackets of an anchor.

|`block anchor name contains invalid name characters`
|An ID starts with a letter, an underscore or a colon, and has no spaces.

|`an attribute value is missing its terminating quote`
|Add the second quote to the attribute list.

|`missing comma after quoted attribute value`
|Put a comma between a quoted value and the next attribute.
|===

"#
    );

    let dir = Scratch::new("docs-ids");
    check(
        &dir,
        &[
            (
                "[#a]\nb\n\n[#a]\nc\n",
                "WARNING: <stdin>: line 4: duplicate ID: \"a\" is already registered",
            ),
            (
                "[#cat#dog]\na\n",
                "WARNING: <stdin>: line 1: multiple IDs were found in a shorthand element \
                 attribute; only the last one is used",
            ),
            (
                "[quote#]\na\n",
                "WARNING: <stdin>: line 1: a shorthand element attribute marker ('.', '#', or \
                 '%') was found with no subsequent text",
            ),
            (
                "[[]]\na\n",
                "WARNING: <stdin>: line 1: block anchor name is empty",
            ),
            (
                "[[1 a]]\nb\n",
                "WARNING: <stdin>: line 1: block anchor name contains invalid name characters",
            ),
            (
                "[quote,\"a]\nb\n",
                "WARNING: <stdin>: line 1: an attribute value is missing its terminating quote",
            ),
            (
                "[quote,\"a\"b]\nc\n",
                "WARNING: <stdin>: line 1: missing comma after quoted attribute value",
            ),
        ],
    );
}

#[test]
fn text() {
    verifies!(
        r#"
=== Text

[cols="1,1"]
|===
|Message |What it means

|`skipping reference to missing attribute: <x>`
|The attribute is not set, and `attribute-missing` is `warn`.

|`invalid substitution type for <y>: <x>`
|The name of the substitution is wrong, in the `subs` attribute of a block or in
a `pass` or `stem` macro.

|`invalid footnote reference: <x>`
|No earlier footnote has this ID.

|`found deprecated footnoteref macro: <x>; use footnote macro with target instead`
|Give the ID as the target of a `footnote` macro.

|`rejected link with potentially unsafe scheme (rendered as text): <x>`
|A link to a `javascript:` or `data:` address stays text.
|===

"#
    );

    let dir = Scratch::new("docs-text");
    check(
        &dir,
        &[
            (
                ":attribute-missing: warn\n\n{a}\n",
                "WARNING: <stdin>: line 3: skipping reference to missing attribute: a",
            ),
            (
                "[subs=zz]\nb\n",
                "WARNING: <stdin>: line 1: invalid substitution type for block: zz",
            ),
            (
                "pass:zz[b]\n",
                "WARNING: <stdin>: line 1: invalid substitution type for passthrough macro: zz",
            ),
            (
                "stem:zz[b]\n",
                "WARNING: <stdin>: line 1: invalid substitution type for stem macro: zz",
            ),
            (
                "footnote:a[]\n",
                "WARNING: <stdin>: line 1: invalid footnote reference: a",
            ),
            (
                "footnoteref:[a,b]\n",
                "WARNING: <stdin>: line 1: found deprecated footnoteref macro: \
                 footnoteref:[a,b]; use footnote macro with target instead",
            ),
            (
                "link:javascript:a[b]\n",
                "WARNING: <stdin>: line 1: rejected link with potentially unsafe scheme \
                 (rendered as text): javascript:a",
            ),
        ],
    );
}

#[test]
fn lists_and_tables() {
    verifies!(
        r#"
=== Lists and tables

[cols="1,1"]
|===
|Message |What it means

|`list item index: expected <x>, got <y>`
|The numbers of an ordered list are not in sequence. The output is, because the
browser numbers the items.

|`callout list item index: expected <x>, got <y>`
|The numbers of a callout list are not in sequence.

|`no callout found for <1>`
|The block above has no callout with this number. A callout only counts at the end of
a line.

|`total column width must not exceed 100% when using autowidth columns; got <x>%`
|The other columns leave no width for a column of width `~`.
|===

"#
    );

    let dir = Scratch::new("docs-lists");
    check(
        &dir,
        &[
            (
                "1. a\n3. b\n",
                "WARNING: <stdin>: line 2: list item index: expected 2, got 3",
            ),
            (
                "----\na <1>\nb <2>\n----\n<1> a\n<3> b\n",
                "WARNING: <stdin>: line 6: callout list item index: expected 2, got 3",
            ),
            (
                "----\na\n----\n<1> b\n",
                "WARNING: <stdin>: line 4: no callout found for <1>",
            ),
            (
                "[cols=\"50,60,~\"]\n|===\n|a |b |c\n|===\n",
                "WARNING: <stdin>: line 1: total column width must not exceed 100% when using \
                 autowidth columns; got 110%",
            ),
        ],
    );
}

#[test]
fn includes() {
    verifies!(
        r#"
=== Includes

[cols="1,1"]
|===
|Message |What it means

|`tag '<x>' not found in include file`
|The included file has no region with this tag. If there are several such tags, the
message starts with `tags`.

|`detected unclosed tag in include file: '<x>'`
|The region has no `end::<x>[]` line.

|`mismatched end tag in include file (expected '<x>' but found '<y>')`
|Regions overlap. A region that starts inside another one must end inside it.

|`unexpected end tag in include file: '<x>'`
|A region ends that did not start.

|`include dropped due to missing attribute: <x>`
|The path uses an attribute that is not set, and `attribute-missing` is `warn`.

|`include encoding is not supported (only UTF-8 is supported): <x>`
|Convert the file to UTF-8.

|`include file has illegal reference to ancestor of jail; recovering automatically`
|The safe mode does not let the path leave the base directory. `adoc` looks for the
file inside the base directory. The same message about an `image`, an `SVG`, a
`stylesheet` or a `path` means the same.

|`include file is outside of jail; recovering automatically`
|The same, for an absolute path.
|===

"#
    );

    let dir = Scratch::new("docs-includes");
    dir.write("open.txt", "# tag::a[]\nb\n");
    dir.write(
        "overlap.txt",
        "# tag::a[]\n# tag::b[]\nc\n# end::a[]\n# end::b[]\n",
    );
    dir.write("end.txt", "# tag::a[]\n# end::b[]\n# end::a[]\n");

    check(
        &dir,
        &[
            (
                "include::open.txt[tag=b]\n",
                "WARNING: <stdin>: line 1: tag 'b' not found in include file",
            ),
            (
                "include::open.txt[tags=b;c]\n",
                "WARNING: <stdin>: line 1: tags 'b, c' not found in include file",
            ),
            (
                "include::open.txt[tag=a]\n",
                "WARNING: <stdin>: line 1: detected unclosed tag in include file: 'a'",
            ),
            (
                "include::overlap.txt[tags=a;b]\n",
                "WARNING: <stdin>: line 1: mismatched end tag in include file (expected 'b' but \
                 found 'a')",
            ),
            (
                "include::end.txt[tags=a;b]\n",
                "WARNING: <stdin>: line 1: unexpected end tag in include file: 'b'",
            ),
            (
                ":attribute-missing: warn\n\ninclude::{a}[]\n",
                "WARNING: <stdin>: line 3: include dropped due to missing attribute: \
                 include::{a}[]",
            ),
            (
                "include::open.txt[encoding=utf-16]\n",
                "WARNING: open.txt: line 1: include encoding is not supported (only UTF-8 is \
                 supported): utf-16",
            ),
        ],
    );

    let safe = ["-S", "safe", "-a", "data-uri"];
    for (source, name) in [
        ("include::../a.adoc[]\n", "include file"),
        ("image::../a.png[]\n", "image"),
        ("image::../a.svg[opts=inline]\n", "SVG"),
        ("= A\n:stylesheet: ../a.css\n", "stylesheet"),
    ] {
        dir.assert_message(
            &safe,
            source,
            &format!(
                "WARNING: {name} has illegal reference to ancestor of jail; recovering \
                 automatically"
            ),
        );
    }
    dir.assert_message(
        &["-S", "safe", "-a", "docinfo=shared", "-a", "docinfodir=.."],
        "a\n",
        "WARNING: path has illegal reference to ancestor of jail; recovering automatically",
    );

    let outside = if cfg!(windows) {
        "C:/a.adoc"
    } else {
        "/a.adoc"
    };
    dir.assert_message(
        &safe,
        &format!("include::{outside}[]\n"),
        "WARNING: include file is outside of jail; recovering automatically",
    );
}

#[test]
fn files_for_the_output() {
    verifies!(
        r#"
=== Files for the output

These messages have no line. See also
xref:cli:control-warnings.adoc#_files_that_cannot_be_read[Files that cannot be read].

[cols="1,1"]
|===
|Message |What it means

|`image to embed not found or not readable: <file>`
|The `data-uri` attribute is set, but the image cannot be read.

|`stylesheet does not exist or cannot be read: <file>`
|Check the `stylesheet` and `stylesdir` attributes.

|`stylesheet not copied to <file>: the safe mode only allows a relative path within the output directory`
|The page links to a stylesheet that `adoc` may not put there. Copy it yourself.

|`SVG does not exist or cannot be read: <file>`
|The image has the `inline` option, but cannot be read.

|`contents of SVG is empty: <file>`
|The image has the `inline` option, but there is nothing in the file.

|`cannot retrieve contents of <x> at URI: <uri> (allow-uri-read attribute not enabled)`
|`adoc` never reads over the network. If you set `allow-uri-read`, the message ends
with `(allow-uri-read attribute not supported)` instead.
|===

"#
    );

    let dir = Scratch::new("docs-files");
    let empty = dir.write("empty.svg", "");
    let path = |name: &str| dir.path(name);
    for (args, source, expected) in [
        (
            &["-a", "data-uri"][..],
            "image::a.png[]\n",
            format!(
                "WARNING: image to embed not found or not readable: {}",
                path("a.png")
            ),
        ),
        (
            &[],
            "= A\n:stylesheet: a.css\n",
            format!(
                "WARNING: <stdin>: stylesheet does not exist or cannot be read: {}",
                path("a.css")
            ),
        ),
        (
            &["-S", "safe"],
            "= A\n:linkcss:\n:copycss:\n:stylesheet: ../a.css\n",
            "WARNING: stylesheet not copied to ../a.css: the safe mode only allows a relative \
             path within the output directory"
                .to_string(),
        ),
        (
            &[],
            "image::a.svg[opts=inline]\n",
            format!(
                "WARNING: <stdin>: SVG does not exist or cannot be read: {}",
                path("a.svg")
            ),
        ),
        (
            &[],
            "image::empty.svg[opts=inline]\n",
            format!("WARNING: contents of SVG is empty: {empty}"),
        ),
        (
            &[],
            "= A\n:stylesheet: https://example.com/a.css\n",
            "WARNING: cannot retrieve contents of stylesheet at URI: https://example.com/a.css \
             (allow-uri-read attribute not enabled)"
                .to_string(),
        ),
        (
            &["-a", "allow-uri-read"],
            "= A\n:stylesheet: https://example.com/a.css\n",
            "WARNING: cannot retrieve contents of stylesheet at URI: https://example.com/a.css \
             (allow-uri-read attribute not supported)"
                .to_string(),
        ),
    ] {
        dir.assert_message(args, source, &expected);
    }
}

#[test]
fn limits() {
    verifies!(
        r#"
=== Limits

These limits keep a small document from using up all time or memory.

[cols="1,1"]
|===
|Message |How to change the limit

|`table column count exceeds the limit of 1000; clamping to the limit`
|It is fixed.

|`<x> value exceeds the maximum of 256; using 256`
|It is fixed. It applies to `indent` and `tabsize`.

|`maximum block nesting depth of 32 exceeded`
|`-a max-block-nesting=<x>`

|`maximum passthrough nesting depth of 32 exceeded`
|It is fixed.

|`maximum include count of 10000 exceeded`
|`-a max-include-count=<x>`

|`maximum include size of 67108864 bytes exceeded`
|`-a max-include-size=<x>`

|`maximum attribute expansion size of 67108864 bytes exceeded`
|`-a max-attribute-expansion-size=<x>`
|===

"#
    );

    let dir = Scratch::new("docs-limits");
    dir.write("a.adoc", "b\n");

    // Nested example blocks, each with a longer delimiter than the one around
    // it.
    let nested = (4..=40).fold(String::new(), |source, length| {
        source + &"=".repeat(length) + "\n"
    });

    // Nested `pass` macros, each closing bracket escaped once for every level
    // around it.
    let passthroughs = (0..40).fold("a".to_string(), |inner, _| {
        format!("pass:m[{}]", inner.replace(']', "\\]"))
    });

    check(
        &dir,
        &[
            (
                "[cols=1001*]\n|===\n|a\n|===\n",
                "WARNING: <stdin>: line 1: table column count exceeds the limit of 1000; \
                 clamping to the limit",
            ),
            (
                "[indent=257]\n----\na\n----\n",
                "WARNING: <stdin>: line 2: indent value exceeds the maximum of 256; using 256",
            ),
            (
                "[tabsize=257]\n----\na\tb\n----\n",
                "WARNING: <stdin>: line 2: tabsize value exceeds the maximum of 256; using 256",
            ),
            (
                &nested,
                "WARNING: <stdin>: line 34: maximum block nesting depth of 32 exceeded",
            ),
            (
                &passthroughs,
                "WARNING: <stdin>: line 1: maximum passthrough nesting depth of 32 exceeded",
            ),
        ],
    );

    for (limit, source, expected) in [
        (
            "max-block-nesting=2",
            nested.as_str(),
            "WARNING: <stdin>: line 4: maximum block nesting depth of 2 exceeded",
        ),
        (
            "max-include-count=1",
            "include::a.adoc[]\n\ninclude::a.adoc[]\n",
            "WARNING: <stdin>: line 3: maximum include count of 1 exceeded",
        ),
        (
            "max-include-size=1",
            "include::a.adoc[]\n",
            "WARNING: <stdin>: line 1: maximum include size of 1 bytes exceeded",
        ),
        (
            "max-attribute-expansion-size=3",
            ":a: bc\n\n{a}{a}\n",
            "WARNING: <stdin>: line 3: maximum attribute expansion size of 3 bytes exceeded",
        ),
    ] {
        dir.assert_message(&["-a", limit], source, expected);
    }
}

non_normative!(
    r#"
== Errors

[cols="1,1"]
|===
|Message |What it means

"#
);

#[test]
fn errors() {
    verifies!(
        r#"
|`include file not found: <file>`
|Check the path. It is relative to the file that has the `include` directive. A web
address is never read, so it gives this message too if `allow-uri-read` is set.

"#
    );

    let dir = Scratch::new("docs-errors");
    dir.assert_message(
        &[],
        "include::a.adoc[]\n",
        "ERROR: <stdin>: line 1: include file not found: a.adoc",
    );
    dir.assert_message(
        &["-a", "allow-uri-read"],
        "include::https://example.com/a.adoc[]\n",
        "ERROR: <stdin>: line 1: include file not found: https://example.com/a.adoc",
    );
}

non_normative!(
    r#"
|`include file not readable: <file>`
|Check the permissions of the file. (This message is not verified.)

"#
);

#[test]
fn more_errors() {
    verifies!(
        r#"
|`include file not decodable (invalid byte sequence in UTF-8): <file>`
|Convert the file to UTF-8, or name its encoding in the `encoding` attribute if that is
ISO-8859-1 or windows-1252.

|`maximum include depth of 64 exceeded`
|Files include each other too deeply. The `max-include-depth` attribute has the limit.

|`recursive include skipped: <file>`
|A file includes itself, directly or through another file.

|`malformed preprocessor directive - <x>: <y>`
|An `ifdef`, `ifndef`, `ifeval` or `endif` directive has a mistake. `<x>` says which.

|`unmatched preprocessor directive: <x>`
|There is an `endif` without anything to end.

|`mismatched preprocessor directive: <x>`
|An `endif` names another attribute than the innermost open condition.

|`detected unterminated preprocessor conditional directive: <x>`
|The condition has no `endif`.

|`level 0 section headings not supported`
|Only the title of the document has a single equals sign.

|`<x> sections do not support nested sections`
|A `glossary`, `bibliography`, `colophon`, `dedication` or `index` section cannot have
sections in it.

|`table is missing a leading separator; recovering automatically`
|The first cell of the table does not start with a separator, normally a vertical
bar.

|`dropping table cell because it exceeds the specified number of columns`
|A cell spans more columns than are left in the row.

|`dropping cells from incomplete row; detected end of table`
|The last row has too few cells, so it is left out. Often a row further up has too
many or too few.

|`unclosed quote in CSV data; setting cell to empty`
|A quoted value has no second quote.

|`illegal table format: <x>`
|The `format` of a table is `psv`, `csv`, `tsv` or `dsv`.
|===

"#
    );

    let dir = Scratch::new("docs-more-errors");
    dir.write("latin.adoc", b"caf\xe9\n");
    dir.write("self.adoc", "a\n\ninclude::self.adoc[]\n");
    dir.write("1.adoc", "include::2.adoc[]\n");
    dir.write("2.adoc", "a\n");

    check(
        &dir,
        &[
            (
                "include::latin.adoc[]\n",
                "ERROR: <stdin>: line 1: include file not decodable (invalid byte sequence in \
                 UTF-8): latin.adoc",
            ),
            (
                "include::self.adoc[]\n",
                "ERROR: self.adoc: line 3: recursive include skipped: self.adoc",
            ),
            (
                "ifdef::[]\n",
                "ERROR: <stdin>: line 1: malformed preprocessor directive - missing target: \
                 ifdef::[]",
            ),
            (
                "endif::a[]\n",
                "ERROR: <stdin>: line 1: unmatched preprocessor directive: endif::a[]",
            ),
            (
                "ifndef::a[]\nendif::b[]\nendif::a[]\n",
                "ERROR: <stdin>: line 2: mismatched preprocessor directive: endif::b[]",
            ),
            (
                "ifndef::a[]\nb\n",
                "ERROR: <stdin>: line 1: detected unterminated preprocessor conditional \
                 directive: ifndef::a[]",
            ),
            (
                "= A\n\n= B\n",
                "ERROR: <stdin>: line 3: level 0 section headings not supported",
            ),
            (
                "|===\na |b\n|===\n",
                "ERROR: <stdin>: line 2: table is missing a leading separator; recovering \
                 automatically",
            ),
            (
                "[cols=2*]\n|===\n|a 2+|b\n|===\n",
                "ERROR: <stdin>: line 3: dropping table cell because it exceeds the specified \
                 number of columns",
            ),
            (
                "[cols=2*]\n|===\n|a\n|===\n",
                "ERROR: <stdin>: line 3: dropping cells from incomplete row; detected end of \
                 table",
            ),
            (
                ",===\na,b\nc,\"\n,===\n",
                "ERROR: <stdin>: line 3: unclosed quote in CSV data; setting cell to empty",
            ),
            (
                "[format=a]\n|===\n|b\n|===\n",
                "ERROR: <stdin>: line 2: illegal table format: a",
            ),
        ],
    );

    for style in [
        "glossary",
        "bibliography",
        "colophon",
        "dedication",
        "index",
    ] {
        dir.assert_message(
            &[],
            &format!("[{style}]\n== A\n\n=== B\n"),
            &format!("ERROR: <stdin>: line 4: {style} sections do not support nested sections"),
        );
    }

    dir.assert_message(
        &["-a", "max-include-depth=1"],
        "include::1.adoc[]\n",
        "ERROR: 1.adoc: line 1: maximum include depth of 1 exceeded",
    );
}

#[test]
fn failures() {
    verifies!(
        r#"
== Failures

[cols="1,1"]
|===
|Message |What it means

|`input file <file> is missing`
|Check the name of the file. If there are several files, none is converted.

|`input path <file> is a <x>, not a file`
|Name a file, or use a pattern such as `'docs/*.adoc'` for all files in a directory.

|`input file and output file cannot be the same: <file>`
|Choose another name with `-o`, or another directory with `-D`.

|`unsupported backend '<x>': adoc only produces the html5 backend`
|Use Asciidoctor for other formats.
|===

"#
    );

    let dir = Scratch::new("docs-failures");
    let missing = dir.path("missing.adoc");
    let present = dir.write("present.adoc", "a\n");
    let directory = dir.path("");

    for (args, expected) in [
        (
            &[present.as_str(), missing.as_str()][..],
            format!("input file {missing} is missing"),
        ),
        (
            &[directory.as_str()],
            format!("input path {directory} is a directory, not a file"),
        ),
        (
            &["-o", present.as_str(), present.as_str()],
            format!("input file and output file cannot be the same: {present}"),
        ),
        (
            &["-b", "pdf"],
            "unsupported backend 'pdf': adoc only produces the html5 backend".to_string(),
        ),
    ] {
        assert_eq!(dir.messages(args, "a\n"), [expected]);
        assert!(!std::path::Path::new(&dir.path("output.html")).exists());
    }
}

non_normative!(
    r#"
There are more failures, for an option that is not valid or a file that cannot be
read or written. Their messages name the option or the file, and the cause.

"#
);

#[test]
fn messages_that_adoc_does_not_have() {
    verifies!(
        r#"
== Messages that adoc does not have

Asciidoctor has some messages that `adoc` never prints:

* `could not retrieve image data from URI: <uri>`. With `data-uri`, `adoc` links to an
image on the web, whether or not `allow-uri-read` is set.
* Messages about the parts of a book and about man pages, since `adoc` only converts
articles. A block with the style `partintro` is in the output. Asciidoctor leaves it
out of an article, with an error.
"#
    );

    let dir = Scratch::new("docs-absent");
    for (args, source) in [
        (
            &["-a", "data-uri", "-a", "allow-uri-read"][..],
            "image::https://example.com/a.png[]\n",
        ),
        (&[], "[partintro]\nAn introduction.\n"),
    ] {
        assert_eq!(dir.messages(args, source), [""; 0], "{source}");
    }

    // The introduction from the last document is in the output.
    let html = std::fs::read_to_string(dir.path("output.html")).expect("read output");
    assert!(html.contains("<p>An introduction.</p>"));
}

non_normative!(
    r#"
* Messages about Ruby gems, converter templates and other backends.

The xref:differences.adoc#_warnings[list of differences] compares the wording of the
messages that both have.
"#
);
