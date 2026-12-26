//! Translation of Ruby-style glob patterns, as `Dir.glob` accepts them, into
//! patterns the `glob` crate understands.
//!
//! The two matchers agree on `*`, `?`, `**`, and `[…]`, but the `glob` crate
//! has no brace alternatives, negates a character class with `!` only, has no
//! escape character, and lets a wildcard match a leading dot. The functions
//! here bridge those differences.

use std::{
    path::{Component, Path},
    str::Chars,
};

/// Whether a backslash escapes the character after it. On Windows it is a path
/// separator instead, which Asciidoctor converts to `/` before matching.
const BACKSLASH_ESCAPES: bool = !cfg!(windows);

/// Expands the brace alternatives in `pattern`, so `{a,b}.adoc` yields
/// `a.adoc` and `b.adoc`, in the order they are written.
///
/// Groups may be nested, and a pattern may hold several of them. As in Ruby, a
/// brace that has no partner is an ordinary character, and duplicates are kept.
pub(crate) fn expand_braces(pattern: &str) -> Vec<String> {
    let Some((prefix, group, suffix)) = split_brace_group(pattern) else {
        return vec![pattern.to_string()];
    };

    split_alternatives(group)
        .into_iter()
        .flat_map(|alternative| expand_braces(&format!("{prefix}{alternative}{suffix}")))
        .collect()
}

/// Splits `pattern` around the first top-level `{` and the `}` that closes it:
/// the text before the group, inside it, and after it. Returns `None` when
/// there is no complete group.
fn split_brace_group(pattern: &str) -> Option<(&str, &str, &str)> {
    let mut open = None;
    let mut depth = 0usize;
    let mut chars = pattern.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '\\' if BACKSLASH_ESCAPES => {
                chars.next();
            }
            '{' => {
                open.get_or_insert(index);
                depth += 1;
            }
            '}' => {
                if let Some(open) = open {
                    depth -= 1;
                    if depth == 0 {
                        return Some((
                            pattern.get(..open)?,
                            pattern.get(open + 1..index)?,
                            pattern.get(index + 1..)?,
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits the inside of a brace group at its commas, leaving those in a nested
/// group alone.
fn split_alternatives(group: &str) -> Vec<&str> {
    let mut alternatives = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut chars = group.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '\\' if BACKSLASH_ESCAPES => {
                chars.next();
            }
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                alternatives.push(group.get(start..index).unwrap_or_default());
                start = index + 1;
            }
            _ => {}
        }
    }
    alternatives.push(group.get(start..).unwrap_or_default());
    alternatives
}

/// Rewrites a brace-free Ruby `pattern` for the `glob` crate: a character class
/// is rewritten in the crate's syntax (see [`CharClass`]), and an escaped
/// character becomes a literal one.
pub(crate) fn to_glob_syntax(pattern: &str) -> String {
    let mut translated = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if BACKSLASH_ESCAPES => match chars.next() {
                Some(escaped) => {
                    translated.push_str(&glob::Pattern::escape(escaped.encode_utf8(&mut [0; 4])))
                }
                None => translated.push(c),
            },
            '[' => match parse_class(chars.clone()) {
                Some((class, rest)) => {
                    translated.push_str(&class.to_glob_syntax());
                    chars = rest;
                }

                // An unterminated class. Stop at its `[`, which makes the
                // `glob` crate report the error.
                None => {
                    translated.push(c);
                    break;
                }
            },
            _ => translated.push(c),
        }
    }
    translated
}

/// A character class, as inclusive ranges. A single character is a range of
/// one.
struct CharClass {
    negated: bool,
    ranges: Vec<(char, char)>,
}

/// Parses a Ruby character class from `chars`, which follow its `[`. Returns
/// the class and the characters after its `]`, or `None` if it has no end.
///
/// The first `]` that is not escaped ends the class. A `-` forms a range unless
/// it is escaped, or is the first or last character.
fn parse_class(mut chars: Chars<'_>) -> Option<(CharClass, Chars<'_>)> {
    fn unescape(c: char, chars: &mut Chars<'_>) -> Option<char> {
        if c == '\\' && BACKSLASH_ESCAPES {
            chars.next()
        } else {
            Some(c)
        }
    }

    let negated = chars.as_str().starts_with(['^', '!']);
    if negated {
        chars.next();
    }

    let mut ranges = Vec::new();
    loop {
        let start = match chars.next()? {
            ']' => return Some((CharClass { negated, ranges }, chars)),
            c => unescape(c, &mut chars)?,
        };
        let mut end = start;
        if chars.as_str().starts_with('-') && !chars.as_str().starts_with("-]") {
            chars.next();
            let c = chars.next()?;
            end = unescape(c, &mut chars)?;
        }
        if start <= end {
            ranges.push((start, end));
        } else {
            // Ruby matches the ends of a backward range, and nothing between.
            ranges.extend([(start, start), (end, end)]);
        }
    }
}

impl CharClass {
    /// Writes the class for the `glob` crate, which has no escapes and so gives
    /// some characters a meaning by their position: `]` is a member only when
    /// it comes first, `!` only when it does not, and `-` when it comes last.
    fn to_glob_syntax(&self) -> String {
        let (mut bracket, mut bang, mut dash) = (false, false, false);
        let mut members = String::new();
        for &(mut start, mut end) in &self.ranges {
            let contains = |c| (start..=end).contains(&c);
            bracket |= contains(']');
            bang |= contains('!');
            dash |= contains('-');

            // Those three are written separately, so no range may begin with
            // one, or end with a `]`.
            start = match start {
                '!' => '"',
                '-' => '.',
                ']' => '^',
                c => c,
            };
            if end == ']' {
                end = '\\';
            }
            if start <= end {
                members.extend([start, '-', end]);
            }
        }

        let bang_only = bang && !bracket && !dash && members.is_empty();
        let mut class = String::new();
        if bracket {
            class.push(']');
        }
        class.push_str(&members);
        if bang && dash && class.is_empty() {
            class.push_str("-!");
        } else {
            if bang {
                class.push('!');
            }
            if dash {
                class.push('-');
            }
        }

        match (self.negated, class.is_empty()) {
            // Nothing is excluded, so any character matches.
            (true, true) => "?".to_string(),
            (true, false) => format!("[!{class}]"),

            // An empty class matches nothing, which the `glob` crate can say
            // with a backward range.
            (false, true) => "[b-a]".to_string(),
            (false, false) if bang_only => class,
            (false, false) => format!("[{class}]"),
        }
    }
}

/// Whether every component of `path` that starts with a `.` is matched by a
/// component of `pattern` that starts with a literal `.` too, given that `path`
/// matches `pattern` otherwise. As in Ruby, no wildcard matches such a dot, so
/// `**/*.adoc` leaves out hidden files and the contents of hidden directories.
///
/// The `glob` crate has an option for this (`require_literal_leading_dot`), but
/// with it a pattern such as `.*.adoc` or `**/.hidden.adoc` matches nothing,
/// and a file name that is not valid Unicode causes a panic.
pub(crate) fn spells_out_leading_dots(pattern: &str, path: &Path) -> bool {
    components_match(&names(Path::new(pattern)), &names(path))
}

/// The components of `path` that name something, leaving out any root, drive
/// prefix, and `.`.
fn names(path: &Path) -> Vec<String> {
    path.components()
        .filter(|component| matches!(component, Component::Normal(_) | Component::ParentDir))
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect()
}

/// Matches `path` against `pattern` one component at a time, where a `**`
/// component spans any number of components that do not start with a `.`.
fn components_match(pattern: &[String], path: &[String]) -> bool {
    let Some((first, rest)) = pattern.split_first() else {
        return path.is_empty();
    };

    if first == "**" {
        return components_match(rest, path)
            || path.split_first().is_some_and(|(name, below)| {
                !name.starts_with('.') && components_match(pattern, below)
            });
    }

    path.split_first().is_some_and(|(name, below)| {
        (first.starts_with('.') || !name.starts_with('.'))
            && glob::Pattern::new(first).is_ok_and(|first| first.matches(name))
            && components_match(rest, below)
    })
}
