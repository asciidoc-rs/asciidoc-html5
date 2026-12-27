//! Support for the tests that check which messages `adoc` prints: a scratch
//! directory for the files that a document needs, and a run of `adoc` in it.

use std::{fs, path::PathBuf};

use clap::Parser as _;

use crate::{run_with_streams, Cli, TEST_STDIN_NOT_A_TERMINAL};

/// A directory for the files of one test, removed when dropped.
pub(super) struct Scratch(PathBuf);

impl Scratch {
    pub(super) fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("adoc-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }

    /// The path of `name` in the directory.
    pub(super) fn path(&self, name: &str) -> String {
        let path = self.0.join(name);
        path.to_str().expect("temp path is UTF-8").to_string()
    }

    /// Writes a file and returns its path.
    pub(super) fn write(&self, name: &str, content: impl AsRef<[u8]>) -> String {
        let path = self.path(name);
        fs::write(&path, content).expect("write scratch file");
        path
    }

    /// Converts `source` as piped input, with the directory as the base
    /// directory and that of the output, and returns the messages without the
    /// `adoc: ` in front.
    ///
    /// A failure is returned as a message too, since `main` prints it like one.
    pub(super) fn messages(&self, args: &[&str], source: &str) -> Vec<String> {
        let output = self.path("output.html");
        let fixed = ["adoc", "-v", "-B", &self.path(""), "-o", &output];
        let cli = Cli::parse_from(fixed.iter().chain(args));

        let mut stderr = Vec::new();
        let result = run_with_streams(
            &cli,
            TEST_STDIN_NOT_A_TERMINAL,
            &mut source.as_bytes(),
            &mut Vec::new(),
            &mut stderr,
        );
        if let Err(error) = result {
            return vec![error.to_string()];
        }

        String::from_utf8(stderr)
            .expect("stderr is UTF-8")
            .lines()
            .map(|line| line.strip_prefix("adoc: ").expect("a message").to_string())
            .collect()
    }

    /// Checks that converting `source` gives a message that starts with
    /// `expected`.
    pub(super) fn assert_message(&self, args: &[&str], source: &str, expected: &str) {
        let messages = self.messages(args, source);
        assert!(
            messages.iter().any(|message| message.starts_with(expected)),
            "expected {expected:?} for {source:?}, got {messages:#?}"
        );
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
