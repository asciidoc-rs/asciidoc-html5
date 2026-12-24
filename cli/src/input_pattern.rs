//! Translation of Ruby-style glob patterns, as `Dir.glob` accepts them, into
//! patterns the `glob` crate understands.
//!
//! The two matchers agree on `*`, `?`, `**`, and `[…]`, but the `glob` crate
//! has no brace alternatives, negates a character class with `!` only, has no
//! escape character, and lets a wildcard match a leading dot. The functions
//! here bridge those differences.

use std::path::{Component, Path};

/// Whether a backslash escapes the character after it. On Windows it is a path
/// separator instead, which Asciidoctor converts to `/` before matching.
const BACKSLASH_ESCAPES: bool = !cfg!(windows);

/// Expands the brace alternatives in `pattern`, so `{a,b}.adoc` yields
/// `a.adoc` and `b.adoc`, in the order they are written.
///
/// Groups may be nested, and a pattern may hold several of them. As in Ruby, a
/// brace that has no partner is an ordinary character, and duplicates are kept.
pub(crate) fn expand_braces(pattern: &str) -> Vec<String> {
    let Some((open, close)) = find_brace_group(pattern) else {
        return vec![pattern.to_string()];
    };

    let (prefix, suffix) = (&pattern[..open], &pattern[close + 1..]);
    split_alternatives(&pattern[open + 1..close])
        .into_iter()
        .flat_map(|alternative| expand_braces(&format!("{prefix}{alternative}{suffix}")))
        .collect()
}

/// The byte offsets of the first top-level `{` in `pattern` and the `}` that
/// closes it, or `None` when there is no complete group.
fn find_brace_group(pattern: &str) -> Option<(usize, usize)> {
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
                        return Some((open, index));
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
                alternatives.push(&group[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    alternatives.push(&group[start..]);
    alternatives
}

/// Rewrites a brace-free Ruby `pattern` for the `glob` crate: a negated class
/// `[^…]` becomes `[!…]`, and an escaped character becomes a literal one.
pub(crate) fn to_glob_syntax(pattern: &str) -> String {
    let mut translated = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if BACKSLASH_ESCAPES => match chars.next() {
                Some(escaped) => {
                    translated.push_str(&glob::Pattern::escape(escaped.encode_utf8(&mut [0; 4])))
                }
                None => translated.push(c),
            },
            '[' => {
                translated.push(c);
                if chars.next_if(|&next| next == '^' || next == '!').is_some() {
                    translated.push('!');
                }

                // Copy the class through its closing bracket, so nothing inside
                // it is mistaken for the start of another. The first member may
                // itself be a `]`.
                let mut first = true;
                for member in chars.by_ref() {
                    translated.push(member);
                    if member == ']' && !first {
                        break;
                    }
                    first = false;
                }
            }
            _ => translated.push(c),
        }
    }
    translated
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
