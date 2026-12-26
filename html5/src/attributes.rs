//! Document attribute values as they stand at a point in the document.
//!
//! [`Document::attribute_value`] reports each attribute as of the *end* of the
//! document. Asciidoctor instead restores the values the header left before it
//! converts, then replays each attribute entry in the body as it reaches the
//! block that follows it. An entry in the body therefore has no effect on the
//! `<head>` or the page header, and none on the blocks above it.
//!
//! [`HeaderState`] holds the values as of the end of the header, and an
//! [`Attributes`] scope layered on top of it takes the values the renderer
//! replays from the body. The scope of an AsciiDoc table cell is one more layer
//! on top of the enclosing document's, so entering a cell copies no values.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use asciidoc_parser::{
    blocks::{Block, FindBlocks},
    document::{Attribute, DocinfoLocation, InterpretedValue, TocMode},
    parser::ModificationContext,
    warnings::WarningKind,
    Document, HasSpan, Parser, SafeMode,
};

use crate::{options::STANDALONE_ATTRIBUTES, renderer::ruby_to_i, Options};

/// The attributes that shape the table of contents. The parser derives some of
/// them from others, so a change to one is a change to all.
const TOC_ATTRIBUTES: [&str; 7] = [
    "toc",
    "toc2",
    "toc-class",
    "toc-placement",
    "toc-position",
    "toc-title",
    "toclevels",
];

/// The attributes that select a document's docinfo.
const DOCINFO_ATTRIBUTES: [&str; 5] = [
    "docinfo",
    "docinfo1",
    "docinfo2",
    "docinfodir",
    "docinfosubs",
];

/// A layer of attribute values over a document, or over another layer.
pub(crate) struct Attributes<'a> {
    base: Base<'a>,

    /// The values this layer sets. A name that maps to `None` is absent, even
    /// if the base has it.
    values: HashMap<String, Option<InterpretedValue>>,

    /// The names that the API locks. Only the layer over the document itself
    /// holds any.
    locked: HashSet<String>,
}

/// Where an [`Attributes`] layer reads a name that it does not set itself.
enum Base<'a> {
    Document(&'a Document),
    Outer(&'a Attributes<'a>),
}

impl<'a> Attributes<'a> {
    /// The values as of the end of `document`.
    pub(crate) fn of(document: &'a Document) -> Self {
        Self {
            base: Base::Document(document),
            values: HashMap::new(),
            locked: HashSet::new(),
        }
    }

    /// A new layer over `outer`, which starts with the same values.
    pub(crate) fn over(outer: &'a Attributes<'a>) -> Self {
        Self {
            base: Base::Outer(outer),
            values: HashMap::new(),
            locked: HashSet::new(),
        }
    }

    /// Sets the value of `name` in this layer.
    pub(crate) fn assign(&mut self, name: &str, value: InterpretedValue) {
        self.values.insert(name.to_string(), Some(value));
    }

    /// The value of `name`, or [`InterpretedValue::Unset`] if it has none.
    pub(crate) fn value(&self, name: &str) -> Cow<'_, InterpretedValue> {
        match (self.values.get(name), &self.base) {
            (Some(Some(value)), _) => Cow::Borrowed(value),
            (Some(None), _) => Cow::Owned(InterpretedValue::Unset),
            (None, Base::Document(document)) => document.attribute_value(name),
            (None, Base::Outer(outer)) => outer.value(name),
        }
    }

    /// Whether `name` is present, whether or not it is set.
    pub(crate) fn has(&self, name: &str) -> bool {
        match (self.values.get(name), &self.base) {
            (Some(value), _) => value.is_some(),
            (None, Base::Document(document)) => document.has_attribute(name),
            (None, Base::Outer(outer)) => outer.has(name),
        }
    }

    /// Whether `name` is present and set (with or without a value).
    pub(crate) fn is_set(&self, name: &str) -> bool {
        !matches!(&*self.value(name), InterpretedValue::Unset)
    }

    /// The explicit string value of `name`, if it has one. An attribute that is
    /// set without a value yields `None` (use [`is_set`](Self::is_set) for a
    /// boolean).
    pub(crate) fn text(&self, name: &str) -> Option<Cow<'_, str>> {
        match self.value(name) {
            Cow::Borrowed(InterpretedValue::Value(value)) => Some(Cow::Borrowed(value)),
            Cow::Owned(InterpretedValue::Value(value)) => Some(Cow::Owned(value)),
            _ => None,
        }
    }

    /// The value of `name` if it is set, and an empty string if it is set
    /// without a value. Asciidoctor makes no difference between the two.
    pub(crate) fn text_if_set(&self, name: &str) -> Option<Cow<'_, str>> {
        match self.value(name) {
            Cow::Borrowed(InterpretedValue::Value(value)) => Some(Cow::Borrowed(value)),
            Cow::Owned(InterpretedValue::Value(value)) => Some(Cow::Owned(value)),
            value => value.is_set().then_some(Cow::Borrowed("")),
        }
    }

    /// The deepest section level a table of contents includes (`toclevels`),
    /// read as [`Document::toc_levels`] reads it.
    pub(crate) fn toc_levels(&self) -> usize {
        match &*self.value("toclevels") {
            InterpretedValue::Value(value) => ruby_to_i(value).clamp(1, 5) as usize,
            InterpretedValue::Set => 1,
            InterpretedValue::Unset => 2,
        }
    }

    /// The number of section levels that carry a number in a table of contents
    /// (`sectnumlevels`).
    pub(crate) fn sectnumlevels(&self) -> usize {
        match &*self.value("sectnumlevels") {
            InterpretedValue::Value(value) => value.parse().unwrap_or(3),
            _ => 3,
        }
    }

    /// The title of a table of contents (`toc-title`).
    pub(crate) fn toc_title(&self) -> Cow<'_, str> {
        self.text("toc-title").unwrap_or_default()
    }

    /// The class of a table of contents in the body (`toc-class`).
    pub(crate) fn toc_class(&self) -> Cow<'_, str> {
        self.text("toc-class")
            .filter(|class| !class.trim().is_empty())
            .unwrap_or(Cow::Borrowed("toc"))
    }

    /// Whether the safe mode is `mode` or stricter. The parser gives every
    /// document a `safe-mode-level`; without one, `Secure` is assumed.
    pub(crate) fn safe_mode_at_least(&self, mode: SafeMode) -> bool {
        self.text("safe-mode-level")
            .and_then(|level| level.parse::<u32>().ok())
            .is_none_or(|level| level >= mode as u32)
    }

    /// The value that the attribute entry `entry` assigns, cut to the size
    /// limit on attribute values as the parser cuts the value it stores.
    pub(crate) fn entry_value(&self, entry: &Attribute<'_>) -> InterpretedValue {
        let mut value = entry.value().clone();

        if let InterpretedValue::Value(text) = &mut value {
            let limit = self
                .text("max-attribute-value-size")
                .and_then(|limit| limit.parse::<usize>().ok());

            if let Some(mut end) = limit.filter(|limit| *limit < text.len()) {
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.truncate(end);
            }
        }

        value
    }

    /// Whether the API locks `name`.
    fn is_locked(&self, name: &str) -> bool {
        self.locked.contains(name)
            || matches!(&self.base, Base::Outer(outer) if outer.is_locked(name))
    }

    /// Whether [`Options`] keeps the document itself from setting `name`
    /// without a warning, as Asciidoctor does in the stricter safe modes.
    fn is_restricted(&self, name: &str) -> bool {
        match name {
            "icons" => self.safe_mode_at_least(SafeMode::Secure),
            "docinfo" | "source-highlighter" => self.safe_mode_at_least(SafeMode::Server),
            _ => false,
        }
    }
}

/// The state of a document at the end of its header, which is what the page
/// around the body is made from.
pub(crate) struct HeaderState<'a> {
    pub(crate) document: &'a Document,

    /// The options that `document` was loaded with.
    options: &'a Options,

    /// The attribute values as of the end of the header.
    pub(crate) attributes: Attributes<'a>,

    /// The header parsed on its own, if an entry in the body changes an
    /// attribute.
    header: Option<Document>,

    /// The names that the entries in the body assign.
    changed: HashSet<String>,

    /// The offsets of the attribute entries that the parser refused with a
    /// warning, because the attribute cannot be set in the body.
    refused: HashSet<usize>,

    /// Whether `options` only stand in for those of the document.
    assumed: bool,
}

impl<'a> HeaderState<'a> {
    /// Works out the state at the end of the header of `document`.
    ///
    /// A document that changes no attribute in its body has the same values at
    /// the end of its header as at its end. For any other, the header is parsed
    /// again on its own: `asciidoc-parser` keeps only the values as of the end
    /// of the document. `options` are those the document was loaded with. They
    /// matter only to an attribute that the body changes and the header does
    /// not set, whose value at the end of the header is the one from the
    /// options.
    pub(crate) fn new(document: &'a Document, options: &'a Options) -> Self {
        Self::with_locks(document, options, false, |_| options.locked_names())
    }

    /// Like [`new`](Self::new), for a `document` that comes without its options.
    /// `assumed` stands in for them.
    ///
    /// The parser drops an assignment to a locked attribute without a warning.
    /// What shows the lock is that the document does not end with the value
    /// that the last entry for the attribute assigns.
    pub(crate) fn without_options(document: &'a Document, assumed: &'a Options) -> Self {
        Self::with_locks(document, assumed, true, |entries| {
            let end = Attributes::of(document);
            let last: HashMap<String, &Attribute<'_>> = entries
                .iter()
                .map(|entry| (entry_name(entry), *entry))
                .collect();

            last.into_iter()
                .filter(|(name, entry)| *end.value(name) != end.entry_value(entry))
                .map(|(name, _)| name)
                .collect()
        })
    }

    /// `locked_names` returns the names that the API locks, given the attribute
    /// entries in the body. `assumed` says whether `options` only stand in for
    /// those of the document.
    fn with_locks(
        document: &'a Document,
        options: &'a Options,
        assumed: bool,
        locked_names: impl FnOnce(&[&Attribute<'_>]) -> HashSet<String>,
    ) -> Self {
        let mut state = Self {
            document,
            options,
            attributes: Attributes::of(document),
            header: None,
            changed: HashSet::new(),
            refused: HashSet::new(),
            assumed,
        };

        let mut entries = vec![];
        collect_entries(document.child_blocks(), &mut entries);

        state.attributes.locked = locked_names(&entries);
        state.restore_empty_values();
        state.restore_standalone_defaults();

        if entries.is_empty() {
            return state;
        }

        state.refused = document
            .warnings()
            .filter(|warning| matches!(warning.kind, WarningKind::AttributeValueIsLocked { .. }))
            .map(|warning| warning.location.byte_offset())
            .collect();

        state.changed = entries
            .into_iter()
            .filter_map(|entry| state.accept(entry))
            .collect();

        if state.changed.is_empty() {
            return state;
        }

        let header = options
            .apply(Parser::default(), &std::sync::Arc::default())
            .parse(&state.header_source());

        let toc = state.changes_any(&TOC_ATTRIBUTES);
        let names = state
            .changed
            .iter()
            .map(String::as_str)
            .chain(TOC_ATTRIBUTES.into_iter().filter(|_| toc));

        for name in names {
            let value = header
                .has_attribute(name)
                .then(|| header.attribute_value(name).into_owned());
            state.attributes.values.insert(name.to_string(), value);
        }

        // Those values come from the parser again.
        state.restore_empty_values();

        state.header = Some(header);
        state
    }

    /// Keeps the attributes empty that are set without a value, where the
    /// parser reports a default value instead.
    ///
    /// The parser reports the same when the API locks the attribute to that
    /// default, so this needs the options that the document was loaded with.
    fn restore_empty_values(&mut self) {
        if self.assumed {
            return;
        }

        for name in ["asset-uri-scheme", "lang"] {
            let empty = match self.header_entry(name) {
                Some(entry) if !self.attributes.is_locked(name) => {
                    *entry.value() == InterpretedValue::Set
                }
                _ => self.options.sets_empty(name),
            };

            if empty {
                self.attributes
                    .assign(name, InterpretedValue::Value(String::new()));
            }
        }
    }

    /// Gives a document that was loaded for embedded output, but is rendered as
    /// a standalone one, the attributes that a standalone document starts with.
    fn restore_standalone_defaults(&mut self) {
        if !self.options.is_standalone() || !self.document.is_attribute_set("embedded") {
            return;
        }

        for name in STANDALONE_ATTRIBUTES {
            if !self.options.controls(name) && self.header_entry(name).is_none() {
                self.attributes.assign(name, InterpretedValue::Set);
            }
        }
    }

    /// The last entry for the attribute `name` in the header.
    fn header_entry(&self, name: &str) -> Option<&'a Attribute<'a>> {
        self.document
            .header()
            .attributes()
            .rfind(|entry| entry_name(entry) == name)
    }

    /// The id of the document, which is that of its title or else the value of
    /// `css-signature`.
    pub(crate) fn id(&self) -> Option<Cow<'_, str>> {
        match self.document.header().id() {
            Some(id) => Some(Cow::Borrowed(id)),
            None => self.attributes.text_if_set("css-signature"),
        }
    }

    /// Returns the name that the attribute entry `entry` in the body assigns,
    /// or `None` if the parser refused it because the attribute is locked.
    pub(crate) fn accept(&self, entry: &Attribute<'_>) -> Option<String> {
        if self.refused.contains(&entry.span().byte_offset()) {
            return None;
        }

        Some(entry_name(entry))
            .filter(|name| !self.attributes.is_restricted(name) && !self.attributes.is_locked(name))
    }

    /// Whether to show the document title: whether the header leaves `notitle`
    /// unset.
    ///
    /// The parser treats `showtitle` and `notitle` as opposites throughout. In
    /// Asciidoctor, an entry for `showtitle` changes `notitle`, but not the
    /// other way around, and the API pairs them only for embedded output.
    pub(crate) fn show_title(&self) -> bool {
        if self.assumed {
            return self
                .document_for(&["notitle", "showtitle"])
                .show_title(self.options.is_standalone());
        }

        let (mut notitle, locked) = self.options.initial_notitle();
        if !locked {
            for entry in self.document.header().attributes() {
                let set = entry.value().is_set();
                match &*entry_name(entry) {
                    "notitle" => notitle = set,
                    "showtitle" => notitle = !set,
                    _ => {}
                }
            }
        }

        !notitle
    }

    /// Where the document places its table of contents.
    pub(crate) fn toc_mode(&self) -> TocMode {
        self.document_for(&TOC_ATTRIBUTES).toc_mode()
    }

    /// The class of the document's table of contents.
    pub(crate) fn toc_class(&self) -> &str {
        self.document_for(&TOC_ATTRIBUTES).toc_class()
    }

    /// The docinfo content for `location` in the head or header, which
    /// Asciidoctor resolves before it converts the body.
    pub(crate) fn docinfo(&self, location: DocinfoLocation) -> &str {
        // An attribute reference in the docinfo can name any attribute, so take
        // what the header gives, unless the options do not name the docinfo
        // files that the document was loaded with.
        match &self.header {
            Some(header) if self.options.resolves_docinfo() => header.docinfo(location),
            _ => self.document_for(&DOCINFO_ATTRIBUTES).docinfo(location),
        }
    }

    /// The docinfo content for the footer, which Asciidoctor resolves after it
    /// converts the body. `attributes` holds the values the body leaves.
    pub(crate) fn footer_docinfo(&self, attributes: &Attributes<'_>) -> Cow<'_, str> {
        let resolved = Cow::Borrowed(self.document.docinfo(DocinfoLocation::Footer));

        // The parser resolved the content from the values at the end of the
        // document. Those differ from `attributes` after an entry that no block
        // follows, because such an entry is discarded.
        let discarded: Vec<&str> = self
            .changed
            .iter()
            .map(String::as_str)
            .filter(|name| attributes.value(name) != self.document.attribute_value(name))
            .collect();

        if discarded.is_empty() {
            return resolved;
        }

        // Resolve it again, with every value that the body changes locked to
        // the one in `attributes`.
        let mut parser = self
            .options
            .apply(Parser::default(), &std::sync::Arc::default());
        for name in &self.changed {
            let lock = ModificationContext::ApiOnly;
            parser = match &*attributes.value(name) {
                InterpretedValue::Value(value) => {
                    parser.with_intrinsic_attribute(name, value, lock)
                }
                InterpretedValue::Set => parser.with_intrinsic_attribute_bool(name, true, lock),
                InterpretedValue::Unset => parser.with_intrinsic_attribute_bool(name, false, lock),
            };
        }

        let document = parser.parse(&self.header_source());
        let content = document.docinfo(DocinfoLocation::Footer);

        // As in `docinfo`, the options may not name the docinfo files.
        if !self.options.resolves_docinfo()
            && !discarded.iter().any(|n| DOCINFO_ATTRIBUTES.contains(n))
        {
            return resolved;
        }

        Cow::Owned(content.to_string())
    }

    /// The source of the header, ready to be parsed on its own.
    fn header_source(&self) -> String {
        escape_directives(self.document.header().span().data())
    }

    /// The document to read a setting that derives from the attributes `names`
    /// from: the header on its own if the body changes one of them.
    fn document_for(&self, names: &[&str]) -> &Document {
        match &self.header {
            Some(header) if self.changes_any(names) => header,
            _ => self.document,
        }
    }

    fn changes_any(&self, names: &[&str]) -> bool {
        names.iter().any(|name| self.changed.contains(*name))
    }
}

/// The names that the attribute entries in an AsciiDoc table cell try to assign
/// but the cell keeps from its parent document.
///
/// `parent` holds the values around the table, and `is_set` reports whether an
/// attribute is set as of the end of the cell.
pub(crate) fn locked_in_cell(
    blocks: &[Block<'_>],
    parent: &Attributes<'_>,
    is_set: impl Fn(&str) -> bool,
) -> HashSet<String> {
    let mut entries = vec![];
    collect_entries(blocks.iter(), &mut entries);

    // Only the last entry for a name can be compared with the end of the cell.
    let last: HashMap<String, &Attribute<'_>> = entries
        .into_iter()
        .map(|entry| (entry_name(entry), entry))
        .collect();

    last.into_iter()
        .filter(|(name, entry)| {
            // The cell inherits a set attribute as locked, and so one that the
            // API unsets. If the document was loaded with other options than
            // those given, the lock still shows if the attribute stays unset
            // after an entry that sets it.
            parent.is_set(name)
                || parent.is_restricted(name)
                || parent.is_locked(name)
                || (*entry.value() != InterpretedValue::Unset && !is_set(name))
        })
        .map(|(name, _)| name)
        .collect()
}

/// Appends the attribute entries in `blocks` and their descendants to `entries`
/// in document order. This does not enter table cells, which have attributes of
/// their own.
fn collect_entries<'src>(
    blocks: impl Iterator<Item = &'src Block<'src>>,
    entries: &mut Vec<&'src Attribute<'src>>,
) {
    for block in blocks {
        if let Block::DocumentAttribute(entry) = block {
            entries.push(entry);
        } else {
            collect_entries(block.child_blocks(), entries);
        }
    }
}

/// The name under which the parser stores the attribute that `entry` assigns:
/// lower case, without the characters that a name cannot have, and with the
/// legacy aliases resolved.
pub(crate) fn entry_name(entry: &Attribute<'_>) -> String {
    let name: String = entry
        .name()
        .data()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        .collect::<String>()
        .to_lowercase();

    resolve_alias(&name).to_string()
}

/// The name that the parser stores the attribute `name` under, given that some
/// names are legacy aliases.
pub(crate) fn resolve_alias(name: &str) -> &str {
    match name {
        "numbered" => "sectnums",
        "hardbreaks" => "hardbreaks-option",
        _ => name,
    }
}

/// Escapes each preprocessor directive in `source`. The text of a parsed
/// document has been preprocessed, so a directive left in it is literal text.
fn escape_directives(source: &str) -> String {
    const DIRECTIVES: [&str; 5] = ["include::", "ifdef::", "ifndef::", "ifeval::", "endif::"];

    let mut out = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let text = line.trim_start_matches('\\');
        if DIRECTIVES
            .iter()
            .any(|directive| text.starts_with(directive))
        {
            out.push('\\');
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    // Unless a test says otherwise, the expected output is Asciidoctor
    // 2.0.26's.

    use crate::{
        convert_document, convert_document_with, convert_outline, convert_with, load_with,
        Document, Options, SafeMode,
    };

    fn safe() -> Options {
        Options::new().safe_mode(SafeMode::Safe)
    }

    /// Loads `source` under `options`, but does not tell the document what they
    /// are.
    fn without_options(source: &str, options: &Options) -> Document {
        options
            .parser_for(source, &std::sync::Arc::default())
            .parse(source)
            .into()
    }

    fn embed(source: &str) -> String {
        convert_with(source, &safe())
    }

    fn page(source: &str) -> String {
        convert_with(source, &safe().standalone(true))
    }

    /// Asserts that `needles` occur in `html` in the order given.
    fn assert_in_order(html: &str, needles: &[&str]) {
        let mut rest = html;
        for needle in needles {
            let at = rest
                .find(needle)
                .unwrap_or_else(|| panic!("{needle:?} is missing or out of order in:\n{html}"));
            rest = &rest[at + needle.len()..];
        }
    }

    #[test]
    fn imagesdir_applies_from_the_entry_on() {
        let html = embed(
            ":imagesdir: one\n\nimage::a.png[]\n\nvideo::a.mp4[]\n\naudio::a.ogg[]\n\n\
             :imagesdir: two\n\nimage::b.png[]\n\nvideo::b.mp4[]\n\naudio::b.ogg[]\n\n\
             :imagesdir!:\n\nimage::c.png[]\n",
        );

        assert_in_order(
            &html,
            &[
                "\"one/a.png\"",
                "\"one/a.mp4\"",
                "\"one/a.ogg\"",
                "\"two/b.png\"",
                "\"two/b.mp4\"",
                "\"two/b.ogg\"",
                "\"c.png\"",
            ],
        );
    }

    #[test]
    fn icon_attributes_apply_from_the_entry_on() {
        let html = embed(
            "NOTE: a\n\n:icons: font\n\nNOTE: b\n\n:icons:\n:iconsdir: ic\n:icontype: svg\n\n\
             NOTE: c\n",
        );

        assert_in_order(
            &html,
            &[
                "<div class=\"title\">Note</div>",
                "<i class=\"fa icon-note\"",
                "<img src=\"ic/note.svg\"",
            ],
        );
    }

    #[test]
    fn an_icons_value_gives_the_icontype_only_in_the_header() {
        let header = embed(":icons: jpg\n\nNOTE: a\n\n:icons: gif\n\nNOTE: b\n");
        assert_in_order(&header, &["icons/note.jpg", "icons/note.jpg"]);

        let body = embed("= T\n\n:icons: jpg\n\nNOTE: a\n");
        assert!(body.contains("icons/note.png"));
    }

    #[test]
    fn checklists_and_callout_lists_follow_icons() {
        let list = "* [x] done\n\n----\ncode <1>\n----\n<1> callout\n";
        let html = embed(&format!("{list}\n:icons: font\n\n{list}"));

        assert_in_order(
            &html,
            &[
                "&#10003; done",
                "<ol>",
                "<i class=\"fa fa-check-square-o\"></i> done",
                "<td><i class=\"conum\" data-value=\"1\"></i><b>1</b></td>",
            ],
        );
    }

    #[test]
    fn a_list_keeps_the_glyphs_it_starts_with() {
        let html = embed("* [x] a\n+\n--\n:icons: font\n\nNOTE: b\n--\n* [x] c\n");

        assert_in_order(
            &html,
            &["&#10003; a", "<i class=\"fa icon-note\"", "&#10003; c"],
        );
    }

    #[test]
    fn source_language_applies_from_the_entry_on() {
        let html = embed(
            "----\nplain\n----\n\n:source-language: ruby\n\n----\ncode\n----\n\n\
             :source-language!:\n\n----\nplain\n----\n",
        );

        assert_in_order(
            &html,
            &[
                "<pre>plain</pre>",
                "<pre class=\"highlight\"><code class=\"language-ruby\" data-lang=\"ruby\">code",
                "<pre>plain</pre>",
            ],
        );
    }

    #[test]
    fn cellbgcolor_applies_from_the_entry_on() {
        let html = embed(
            "|===\n|a\n|===\n\n:cellbgcolor: #ff0\n\n|===\n|b\n|===\n\n:cellbgcolor!:\n\n\
             |===\n|c\n|===\n",
        );

        assert_in_order(
            &html,
            &[
                "valign-top\"><p class=\"tableblock\">a",
                "valign-top\" style=\"background-color: #ff0;\"><p class=\"tableblock\">b",
                "valign-top\"><p class=\"tableblock\">c",
            ],
        );
    }

    #[test]
    fn section_decorations_apply_from_the_entry_on() {
        let html = embed(
            "== A\n\n:sectanchors:\n\n== B\n\n:sectanchors: after\n\n== C\n\n:sectanchors!:\n\
             :sectlinks:\n\n== D\n\n:sectlinks!:\n\n== E\n",
        );

        assert_in_order(
            &html,
            &[
                "<h2 id=\"_a\">A</h2>",
                "<h2 id=\"_b\"><a class=\"anchor\" href=\"#_b\"></a>B</h2>",
                "<h2 id=\"_c\">C<a class=\"anchor\" href=\"#_c\"></a></h2>",
                "<h2 id=\"_d\"><a class=\"link\" href=\"#_d\">D</a></h2>",
                "<h2 id=\"_e\">E</h2>",
            ],
        );
    }

    #[test]
    fn prewrap_applies_from_the_entry_on() {
        let html = embed(":prewrap!:\n\n----\na\n----\n\n:prewrap:\n\n----\nb\n----\n");
        assert_in_order(&html, &["<pre class=\"nowrap\">a", "<pre>b"]);
    }

    #[test]
    fn stem_applies_from_the_entry_on() {
        let html =
            embed(":stem:\n\n[stem]\n++++\nx\n++++\n\n:stem: latexmath\n\n[stem]\n++++\ny\n++++\n");
        assert_in_order(&html, &[r"\$x\$", r"\[y\]"]);
    }

    #[test]
    fn asset_uri_scheme_applies_from_the_entry_on() {
        let html = embed(
            "video::a[youtube]\n\n:asset-uri-scheme: http\n\nvideo::b[youtube]\n\n\
             :asset-uri-scheme:\n\nvideo::c[youtube]\n",
        );

        assert_in_order(
            &html,
            &[
                "\"https://www.youtube.com/embed/a",
                "\"http://www.youtube.com/embed/b",
                "\"//www.youtube.com/embed/c",
            ],
        );
    }

    #[test]
    fn a_toc_macro_uses_the_attributes_in_effect_there() {
        let html = embed(
            "= T\n:toc: macro\n\n:toclevels: 1\n:toc-class: mine\n\ntoc::[]\n\n== A\n\n=== B\n\n\
             :toclevels:\n\ntoc::[]\n",
        );
        assert_in_order(&html, &["<div id=\"toc\" class=\"mine\">", "#_a"]);
        assert!(!html.contains("href=\"#_b\""));
    }

    #[test]
    fn an_entry_that_no_block_follows_is_discarded() {
        // The entry ends its container, so it does not reach the block after.
        let html = embed("====\nx\n\n:icons: font\n====\n\nNOTE: a\n");
        assert!(html.contains("<div class=\"title\">Note</div>"));

        // Asciidoctor settles the source language while it parses, so that
        // still changes.
        let html = embed("====\nx\n\n:source-language: ruby\n====\n\n----\na\n----\n");
        assert!(html.contains("data-lang=\"ruby\""));
    }

    #[test]
    fn an_entry_in_a_cell_applies_to_that_cell() {
        let html = embed(
            "[cols=\"a\"]\n|===\n|\n:imagesdir: inner\n\nimage::x.png[]\n\n:imagesdir: next\n\n\
             image::y.png[]\n|image::z.png[]\n|===\n\nimage::w.png[]\n",
        );

        assert_in_order(
            &html,
            &[
                "\"inner/x.png\"",
                "\"next/y.png\"",
                "\"z.png\"",
                "\"w.png\"",
            ],
        );
    }

    #[test]
    fn a_cell_cannot_change_what_its_parent_sets() {
        let html = embed(
            "= T\n\n:imagesdir: outer\n\n|===\na|\n:imagesdir: inner\n:icons: font\n\n\
             image::x.png[]\n\n!===\na!\n:imagesdir: deep\n:icons: image\n\nimage::y.png[]\n\n\
             NOTE: z\n!===\n|===\n",
        );

        assert_in_order(
            &html,
            &["\"outer/x.png\"", "\"outer/y.png\"", "fa icon-note"],
        );
    }

    #[test]
    fn a_cell_cannot_set_what_the_api_unsets() {
        let source = "|===\na|\n:imagesdir: inner\n\nimage::x.png[]\n|===\n";
        let html = convert_with(source, &safe().unset_attribute("imagesdir"));
        assert!(html.contains("src=\"x.png\""));

        // An entry that unsets it again does not hide the lock.
        let source = "|===\na|\n:imagesdir: inner\n\nimage::x.png[]\n\n:imagesdir!:\n\n\
                      image::y.png[]\n|===\n";
        let html = convert_with(source, &safe().unset_attribute("imagesdir"));
        assert_in_order(&html, &["src=\"x.png\"", "src=\"y.png\""]);

        let html = convert_with(source, &safe().unset_default("imagesdir"));
        assert_in_order(&html, &["src=\"inner/x.png\"", "src=\"y.png\""]);

        // `Secure` keeps the document from setting `icons`, in a cell too.
        let source = "|===\na|\n:icons: font\n\nNOTE: x\n|===\n";
        let html = convert_with(source, &Options::new());
        assert!(html.contains("<div class=\"title\">Note</div>"));
    }

    #[test]
    fn nofootnotes_in_a_cell_suppresses_its_footnotes() {
        let html = embed("|===\na|\n:nofootnotes:\n\nafootnote:[b]\n|===\n");
        assert!(!html.contains("id=\"footnotes\""));
    }

    #[test]
    fn locked_attributes_keep_their_value() {
        let source = ":imagesdir: a\n\nimage::x.png[]\n\n:imagesdir: b\n\nimage::y.png[]\n";
        let html = convert_with(source, &safe().attribute("imagesdir", "api"));
        assert_in_order(&html, &["\"api/x.png\"", "\"api/y.png\""]);

        // The lock also shows without the options.
        let document = without_options(source, &safe().attribute("imagesdir", "api"));
        let html = convert_document(&document);
        assert_in_order(&html, &["\"api/x.png\"", "\"api/y.png\""]);

        // A value that ends in `@` does not lock.
        let source = "image::x.png[]\n\n:imagesdir: b\n\nimage::y.png[]\n";
        let html = convert_with(source, &safe().attribute("imagesdir", "api@"));
        assert_in_order(&html, &["\"api/x.png\"", "\"b/y.png\""]);

        let html = convert_with("a\n\n:icons: font\n\nNOTE: b\n", &Options::new());
        assert!(html.contains("<div class=\"title\">Note</div>"));
    }

    #[test]
    fn an_api_default_applies_until_the_body_changes_it() {
        let source = "image::x.png[]\n\n:imagesdir: b\n\nimage::y.png[]\n";
        let options = safe().attribute_default("imagesdir", "api");

        let document = load_with(source, &options);
        let html = convert_document(&document);
        assert_in_order(&html, &["\"api/x.png\"", "\"b/y.png\""]);
    }

    #[test]
    fn a_document_without_options_replays_entries() {
        let source = ":imagesdir: a\n\nimage::x.png[]\n\n:imagesdir: b\n\nimage::y.png[]\n";

        for mode in [
            SafeMode::Unsafe,
            SafeMode::Safe,
            SafeMode::Server,
            SafeMode::Secure,
        ] {
            let document = without_options(source, &Options::new().safe_mode(mode));
            let html = convert_document(&document);
            assert_in_order(&html, &["\"a/x.png\"", "\"b/y.png\""]);
        }
    }

    #[test]
    fn a_long_value_is_cut_to_the_size_limit() {
        // The limit is 4096 bytes. An `é` takes two, and one straddles it.
        let value = format!("a{}", "é".repeat(3000));
        let html = embed(&format!("x\n\n:imagesdir: {value}\n\nimage::y.png[]\n"));
        let expected = format!("src=\"a{}/y.png\"", "é".repeat(2047));
        assert!(html.contains(&expected));
    }

    #[test]
    fn entries_in_the_body_do_not_change_the_head_or_header() {
        let html = page(
            "= Doc\n\n:lang: fr\n:description: Set in the body\n:keywords: a, b\n:noheader:\n\
             :notitle:\n:linkcss:\n:source-highlighter: highlight.js\n:icons: font\n\
             :max-width: 40em\n:favicon:\n:app-name: x\n:copyright: y\n:revnumber: 9\n\n\
             [source,ruby]\n----\nputs 1\n----\n",
        );

        assert_in_order(
            &html,
            &[
                "<html lang=\"en\">",
                "<style>",
                "<div id=\"header\">\n<h1>Doc</h1>\n</div>",
                "<div id=\"content\">",
                "<pre class=\"highlight\"><code class=\"language-ruby\" data-lang=\"ruby\">",
                "<div id=\"footer\">",
            ],
        );

        for absent in [
            "name=\"description\"",
            "name=\"keywords\"",
            "name=\"application-name\"",
            "name=\"copyright\"",
            "rel=\"icon\"",
            "href=\"./asciidoctor.css\"",
            "font-awesome",
            "<script",
            "class=\"details\"",
        ] {
            assert!(!html.contains(absent), "{absent} should not be present");
        }
    }

    #[test]
    fn header_values_survive_entries_in_the_body() {
        let html = page(
            "= Doc\n:lang: fr\n:toc: left\n:toclevels: 1\n:toc-class: mine\n\n:lang: de\n\
             :toclevels: 2\n:toc-class: other\n:toc-position: right\n\n== A\n\n=== B\n",
        );

        assert_in_order(
            &html,
            &[
                "<html lang=\"fr\">",
                "<body class=\"article mine toc-left\">",
                "<div id=\"toc\" class=\"mine\">",
                "<li><a href=\"#_a\">A</a></li>",
            ],
        );
    }

    #[test]
    fn the_footer_sees_entries_in_the_body() {
        let html = page(
            "= T\nA B\nv1.0\n\n:revnumber: 9\n:nofootnotes:\n:reproducible:\n\nafootnote:[b]\n",
        );
        assert_in_order(
            &html,
            &[
                "<meta name=\"generator\"",
                "<span id=\"revnumber\">version 1.0</span>",
                "Version 9<br>\n</div>",
            ],
        );
        assert!(!html.contains("id=\"footnotes\""));

        let html = page("= T\n\n:nofooter:\n\na\n");
        assert!(!html.contains("id=\"footer\""));

        // No block follows this one, so it has no effect.
        let html = page("= T\n\na\n\n:nofooter:\n");
        assert!(html.contains("id=\"footer\""));
    }

    #[test]
    fn an_embedded_title_follows_the_header() {
        assert!(!embed("= T\n\n:showtitle:\n\na\n").contains("<h1>"));
        assert!(embed("= T\n:showtitle:\n\n:showtitle!:\n\na\n").contains("<h1>T</h1>"));
    }

    #[test]
    fn an_outline_follows_the_header() {
        let source = "= T\n:toclevels: 1\n\n:toclevels: 3\n\n== A\n\n=== B\n";
        for document in [load_with(source, &safe()), without_options(source, &safe())] {
            let outline = convert_outline(&document);
            assert!(outline.contains("#_a"));
            assert!(!outline.contains("#_b"));
        }

        // A default from the caller counts, although the body changes it.
        let document = load_with(
            "= T\n\n:toclevels: 3\n\n== A\n\n=== B\n",
            &safe().attribute_default("toclevels", "1"),
        );
        assert!(!convert_outline(&document).contains("#_b"));
    }

    #[test]
    fn entry_names_are_normalized() {
        let html =
            embed("a\n\n:Images Dir: b\n\nimage::x.png[]\n\n:numbered:\n:hardbreaks:\n\nc\n");
        assert!(html.contains("src=\"b/x.png\""));
    }

    #[test]
    fn a_directive_left_in_the_header_is_not_processed_again() {
        // The escaped directive is text inside a comment. If it ran, it would
        // drop the entry that follows it.
        let html = embed(
            "= T\n////\n\\ifdef::nope[]\n////\n:imagesdir: a\n\nimage::x.png[]\n\n\
             :imagesdir: b\n\nimage::y.png[]\n",
        );
        assert_in_order(&html, &["\"a/x.png\"", "\"b/y.png\""]);

        assert_eq!(
            super::escape_directives("a\ninclude::b[]\n\\endif::[]\n"),
            "a\n\\include::b[]\n\\\\endif::[]\n"
        );
    }

    #[test]
    fn docinfo_in_the_head_follows_the_header() {
        let dir = std::env::temp_dir().join(format!("adoc-lib-attributes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(
            dir.join("docinfo.html"),
            "<meta name=\"x\" content=\"{who}\">",
        )
        .expect("write docinfo");

        let options = safe().standalone(true).base_dir(&dir);
        let changed = convert_with("= T\n:docinfo: shared\n:who: a\n\n:who: b\n\nc\n", &options);
        let late = convert_with("= T\n:who: a\n\n:docinfo: shared\n\nc\n", &options);

        std::fs::remove_dir_all(&dir).expect("clean up");

        assert!(changed.contains("<meta name=\"x\" content=\"a\">"));
        assert!(!late.contains("<meta name=\"x\""));
    }

    #[test]
    fn docinfo_in_the_footer_follows_the_body() {
        let dir = std::env::temp_dir().join(format!("adoc-lib-footer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(dir.join("docinfo-footer.html"), "<i>{who}</i>").expect("write docinfo");

        let options = safe().standalone(true).base_dir(&dir);
        let convert = |source: &str| convert_with(source, &options);

        let followed = convert("= T\n:docinfo: shared\n:who: a\n\n:who: b\n\nx\n");
        let discarded = convert("= T\n:docinfo: shared\n:who: a\n\nx\n\n:who: b\n");
        let flag = convert("= T\n:docinfo: shared\n:who: a\n\n:f:\n\nx\n\n:who!:\n:f!:\n");
        let on = convert("= T\n:who: a\n\n:docinfo: shared\n\nx\n");
        let off = convert("= T\n:who: a\n\nx\n\n:docinfo: shared\n");

        // A document that comes without its options does not name the
        // directory, which leaves what the parser gave.
        let source = "= T\n:docinfo: shared\n:who: a\n\nx\n\n:who: b\n";
        let standalone = Options::new().standalone(true);
        let named = convert_document_with(&load_with(source, &options), &standalone);
        let unnamed = convert_document_with(&without_options(source, &options), &standalone);

        std::fs::remove_dir_all(&dir).expect("clean up");

        assert!(followed.contains("<i>b</i>"));
        assert!(discarded.contains("<i>a</i>"));
        assert!(flag.contains("<i>a</i>"));
        assert!(on.contains("<i>a</i>"));
        assert!(!off.contains("<i>"));
        assert!(named.contains("<i>a</i>"));
        assert!(unnamed.contains("<i>b</i>"));
    }
}
