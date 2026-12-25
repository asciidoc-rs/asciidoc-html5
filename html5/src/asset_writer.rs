//! The sink a conversion writes its auxiliary output files to.
//!
//! A conversion returns the HTML document as a string, but some options ask it
//! to emit *companion* files alongside that HTML — today just the stylesheet
//! copied under the `copycss` attribute (see the [`copycss`](crate::copycss)
//! module). The library computes each such file's contents and its path
//! *relative to the output directory*, but it does not own that directory: the
//! caller decides where the primary HTML lands, so the caller must decide where
//! the companion files land too.
//!
//! [`AssetWriter`] is the seam. A caller that wants `copycss` to take effect
//! hands one of the `_with_writer` entry points ([`convert_with_writer`],
//! [`convert_file_with_writer`]) an `AssetWriter`; the converter calls
//! [`AssetWriter::write_asset`] once per companion file, with a relative path
//! and the bytes to write. [`DirAssetWriter`] is the ready-made implementation
//! that writes to a directory tree on disk — what the `adoc` CLI uses, rooted
//! at the output file's directory.
//!
//! [`convert_with_writer`]: crate::convert_with_writer
//! [`convert_file_with_writer`]: crate::convert_file_with_writer

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use crate::include_handler;

/// What a companion file is for.
///
/// More kinds may be added, so a `match` on this needs a wildcard arm.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum AssetKind {
    /// The stylesheet that the HTML links to, copied under the `copycss`
    /// attribute.
    Stylesheet,
}

/// A companion file for an [`AssetWriter`] to write.
#[derive(Clone, Copy, Debug)]
pub struct Asset<'a> {
    kind: AssetKind,
    path: &'a Path,
    content: &'a [u8],
}

impl<'a> Asset<'a> {
    pub(crate) fn new(kind: AssetKind, path: &'a Path, content: &'a [u8]) -> Self {
        Self {
            kind,
            path,
            content,
        }
    }

    /// What the file is for.
    pub fn kind(&self) -> AssetKind {
        self.kind
    }

    /// The path to write the file to, relative to the caller's output
    /// directory.
    ///
    /// Unless the writer [accepts outside
    /// paths](AssetWriter::accepts_outside_paths), this is always relative and
    /// never escapes the output directory (a [`DirAssetWriter`] additionally
    /// clamps it), so a writer may join it under a root of its choosing. It may
    /// contain more than one component — the stylesheet copied under `copycss`
    /// mirrors its `stylesdir` web path, for example `css/theme.css`.
    pub fn path(&self) -> &'a Path {
        self.path
    }

    /// The bytes to write.
    pub fn content(&self) -> &'a [u8] {
        self.content
    }
}

/// A sink for the companion files a conversion produces alongside the HTML it
/// returns.
///
/// The converter calls [`write_asset`](Self::write_asset) once for each file,
/// passing an [`Asset`] that holds a path *relative to the output directory*
/// and the bytes to write.
/// The caller controls where the output directory is, and therefore where the
/// files ultimately land; see [`DirAssetWriter`] for the on-disk case.
///
/// Only the `copycss` stylesheet copy uses this today, so at most one asset is
/// written per conversion. Later versions may write other files; see
/// [`Asset::kind`].
pub trait AssetWriter {
    /// Writes the content of `asset` to its [path](Asset::path), relative to the
    /// caller's output directory.
    ///
    /// # Errors
    ///
    /// Returns any [`io::Error`] the write encounters; the `_with_writer` entry
    /// points return it as an [`Error::WriteAsset`](crate::Error::WriteAsset).
    fn write_asset(&mut self, asset: &Asset<'_>) -> io::Result<()>;

    /// Whether [`write_asset`](Self::write_asset) may be handed a path outside
    /// the output directory: an absolute path, or a relative one that climbs
    /// out with `..`.
    ///
    /// Such a path arises when `stylesdir` or `stylesheet` points outside the
    /// output directory. It is offered only under
    /// [`SafeMode::Unsafe`](crate::SafeMode::Unsafe) and only to a writer that
    /// returns `true` here; otherwise the file is not written. The default is
    /// `false`.
    fn accepts_outside_paths(&self) -> bool {
        false
    }
}

/// An [`AssetWriter`] that writes companion files to a directory tree rooted at
/// a caller-chosen output directory, creating intermediate directories as
/// needed.
///
/// This is the implementation the `adoc` CLI installs, rooted at the directory
/// that holds the output HTML, so a copied stylesheet lands next to it (or in
/// the `stylesdir` subdirectory the HTML links to).
///
/// A writer made with [`new`](Self::new) *clamps* each path to the root: its
/// root/prefix components are dropped and its `..` components resolved, and a
/// write that a symbolic link would redirect is refused. This matches the
/// confinement the jailed safe modes apply to reads. The checks run before the
/// write, so they do not protect against another process changing the output
/// tree at the same moment.
///
/// A writer made with [`unconfined`](Self::unconfined) follows paths and
/// symbolic links out of the root, as Asciidoctor does in its `unsafe` mode.
#[derive(Clone, Debug)]
pub struct DirAssetWriter {
    /// The output directory every asset path is resolved under.
    root: PathBuf,

    /// Whether writes are held within `root`.
    confined: bool,
}

impl DirAssetWriter {
    /// Creates a writer that roots every asset at `root`, the output directory,
    /// and never writes outside it.
    pub fn new<P: Into<PathBuf>>(root: P) -> Self {
        Self {
            root: root.into(),
            confined: true,
        }
    }

    /// Creates a writer that resolves every asset against `root`, the output
    /// directory, but lets an absolute path, a `..`, or a symbolic link lead
    /// outside it.
    ///
    /// Use this only for documents you trust: a document chooses the path the
    /// stylesheet is copied to.
    pub fn unconfined<P: Into<PathBuf>>(root: P) -> Self {
        Self {
            root: root.into(),
            confined: false,
        }
    }

    /// The path an asset given as `path` is written to.
    ///
    /// Its normal segments are folded onto the root, with any root/drive prefix
    /// dropped and `..` components resolved, so the result stays within the
    /// output directory. An [`unconfined`](Self::unconfined) writer instead
    /// follows an absolute path or a `..` out of it.
    ///
    /// This is the *lexical* destination; [`write_asset`](Self::write_asset)
    /// additionally refuses to follow a symlink when confined. It lets a
    /// caller learn where an asset would land — for example, to detect a
    /// collision with the primary output file.
    #[must_use]
    pub fn destination(&self, path: &Path) -> PathBuf {
        // Anchor a path that may leave the root at the root's absolute path, so
        // that its `..` components can climb past the start of a relative root.
        let plain = path
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
        if !self.confined && !plain {
            let root = std::path::absolute(&self.root).unwrap_or_else(|_| self.root.clone());
            return include_handler::normalize(&root.join(path));
        }

        // Fold the relative path onto the root a component at a time, keeping
        // only the normal segments: a root or drive prefix is dropped and a
        // `..` pops the previous segment (clamping at the root), so the result
        // can never climb above the output directory.
        let mut dest = self.root.clone();
        let mut depth = 0usize;
        for component in path.components() {
            match component {
                Component::Normal(part) => {
                    dest.push(part);
                    depth += 1;
                }
                Component::ParentDir if depth > 0 => {
                    dest.pop();
                    depth -= 1;
                }
                // A leading `..`, a root, a drive prefix, or a `.` contributes
                // nothing: the write stays anchored at the root.
                _ => {}
            }
        }
        dest
    }
}

impl DirAssetWriter {
    /// Returns an error when writing to `dest` would leave the root, which a
    /// symlink already present in the output tree could cause even though
    /// `dest` is *lexically* within it. This is the same
    /// stricter-than-Asciidoctor symlink containment the include handler
    /// applies to reads.
    ///
    /// This looks only at what exists, so it runs before any directory below
    /// the root is created.
    fn check_containment(&self, dest: &Path) -> io::Result<()> {
        // The write would go through a link at the destination itself.
        if fs::symlink_metadata(dest).is_ok_and(|metadata| metadata.is_symlink()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to write a companion file through a symbolic link",
            ));
        }

        // Resolve the deepest directory that already exists: anything below it
        // will be created as a real directory. A dangling link counts as
        // existing, and fails to resolve.
        let Some(ancestor) = dest
            .ancestors()
            .skip(1)
            .find(|dir| fs::symlink_metadata(dir).is_ok())
        else {
            return Ok(());
        };

        if !ancestor
            .canonicalize()?
            .starts_with(self.root.canonicalize()?)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to write a companion file outside the output directory",
            ));
        }

        Ok(())
    }
}

impl AssetWriter for DirAssetWriter {
    fn write_asset(&mut self, asset: &Asset<'_>) -> io::Result<()> {
        let dest = self.destination(asset.path());
        let content = asset.content();

        // Leave a file that already holds this content alone. A stylesheet
        // linked from beside its document is copied onto itself, which must
        // work even when the file is read-only or a symlink.
        if dest.is_file() && fs::read(&dest).is_ok_and(|existing| existing == content) {
            return Ok(());
        }

        if self.confined {
            // The root is the caller's own choice, so it may be created (and
            // may itself be a symlink).
            if !self.root.as_os_str().is_empty() {
                fs::create_dir_all(&self.root)?;
            }
            self.check_containment(&dest)?;
        }

        // Create the destination's parent, unless there is none or it is empty
        // (a bare file name, or a name rooted at an empty root, writes into the
        // current directory, which needs no `create_dir_all`).
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        fs::write(dest, content)
    }

    fn accepts_outside_paths(&self) -> bool {
        !self.confined
    }
}

/// An in-memory [`AssetWriter`] that records the `(path, content)` pairs it is
/// handed, so the copycss and entry-point tests can assert on what would be
/// written without touching the filesystem.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct RecordingAssetWriter {
    pub(crate) written: Vec<(PathBuf, Vec<u8>)>,
}

#[cfg(test)]
impl AssetWriter for RecordingAssetWriter {
    fn write_asset(&mut self, asset: &Asset<'_>) -> io::Result<()> {
        self.written
            .push((asset.path().to_path_buf(), asset.content().to_vec()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Asset, AssetKind, AssetWriter, DirAssetWriter};

    /// A stylesheet to write.
    fn css<'a>(path: &'a Path, content: &'a [u8]) -> Asset<'a> {
        Asset::new(AssetKind::Stylesheet, path, content)
    }

    // A multi-component relative path is written under the root, creating the
    // intermediate directory.
    #[test]
    fn writes_nested_asset_under_the_root() {
        let root = std::env::temp_dir().join(format!("adoc-asset-nested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut writer = DirAssetWriter::new(&root);

        writer
            .write_asset(&css(Path::new("css/theme.css"), b"body {}"))
            .expect("write");

        let dest = root.join("css").join("theme.css");
        assert_eq!(std::fs::read(&dest).unwrap(), b"body {}");
        let _ = std::fs::remove_dir_all(&root);
    }

    // A path that tries to climb above the root with `..` (or an absolute root)
    // is clamped back inside it, so a write can never escape the output
    // directory.
    #[test]
    fn clamps_escaping_paths_to_the_root() {
        let root = std::env::temp_dir().join(format!("adoc-asset-clamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut writer = DirAssetWriter::new(&root);

        writer
            .write_asset(&css(Path::new("../../escape.css"), b"x"))
            .expect("write");

        assert_eq!(std::fs::read(root.join("escape.css")).unwrap(), b"x");
        let _ = std::fs::remove_dir_all(&root);
    }

    // An interior `..` pops the segment before it rather than being dropped, so
    // `a/../b.css` folds to `b.css` at the root (no `a` directory is created).
    #[test]
    fn folds_interior_parent_segments() {
        let root = std::env::temp_dir().join(format!("adoc-asset-fold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut writer = DirAssetWriter::new(&root);

        writer
            .write_asset(&css(Path::new("a/../b.css"), b"y"))
            .expect("write");

        assert_eq!(std::fs::read(root.join("b.css")).unwrap(), b"y");
        assert!(!root.join("a").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    // A symlink already present in the output tree cannot redirect a companion
    // write outside the root: the real destination is checked against the real
    // root and an escaping write is refused. (Symlink creation is Unix-only.)
    #[cfg(unix)]
    #[test]
    fn refuses_to_follow_a_symlink_out_of_the_root() {
        let base = std::env::temp_dir().join(format!("adoc-asset-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("out");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::create_dir_all(&outside).expect("create outside");

        // `root/css` -> `outside`: an escaping symlink inside the output tree.
        std::os::unix::fs::symlink(&outside, root.join("css")).expect("symlink");

        let mut writer = DirAssetWriter::new(&root);
        let result = writer.write_asset(&css(Path::new("css/theme.css"), b"body {}"));

        assert!(result.is_err());
        assert!(!outside.join("theme.css").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    // The refusal comes before any directory is created, so a nested path below
    // an escaping symlink leaves nothing behind outside the root.
    #[cfg(unix)]
    #[test]
    fn creates_no_directories_through_an_escaping_symlink() {
        let base = std::env::temp_dir().join(format!("adoc-asset-mkdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("out");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::create_dir_all(&outside).expect("create outside");
        std::os::unix::fs::symlink(&outside, root.join("css")).expect("symlink");

        let mut writer = DirAssetWriter::new(&root);
        assert!(writer
            .write_asset(&css(Path::new("css/made/by/theme.css"), b"body {}"))
            .is_err());

        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }

    // A symlink at the destination itself is refused when confined (whether or
    // not its target exists) and followed when not.
    #[cfg(unix)]
    #[test]
    fn follows_a_symlink_at_the_destination_only_when_unconfined() {
        let base = std::env::temp_dir().join(format!("adoc-asset-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("out");
        let victim = base.join("victim.rc");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::write(&victim, b"original").expect("write victim");
        std::os::unix::fs::symlink(&victim, root.join("theme.css")).expect("symlink");
        std::os::unix::fs::symlink(base.join("absent"), root.join("dangling.css"))
            .expect("symlink");

        let mut confined = DirAssetWriter::new(&root);
        for name in ["theme.css", "dangling.css"] {
            let error = confined
                .write_asset(&css(Path::new(name), b"replaced"))
                .expect_err("refused");
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        }
        assert_eq!(std::fs::read(&victim).unwrap(), b"original");
        assert!(!base.join("absent").exists());

        // Copying a stylesheet onto itself through a link changes nothing, so
        // it is not refused.
        confined
            .write_asset(&css(Path::new("theme.css"), b"original"))
            .expect("unchanged");

        DirAssetWriter::unconfined(&root)
            .write_asset(&css(Path::new("theme.css"), b"replaced"))
            .expect("write");
        assert_eq!(std::fs::read(&victim).unwrap(), b"replaced");
        let _ = std::fs::remove_dir_all(&base);
    }

    // An unconfined writer follows a climbing or absolute path, and still roots
    // an ordinary one at the output directory.
    #[test]
    fn unconfined_writer_follows_outside_paths() {
        let base = std::env::temp_dir().join(format!("adoc-asset-free-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("out");
        let mut writer = DirAssetWriter::unconfined(&root);
        assert!(writer.accepts_outside_paths());
        assert!(!DirAssetWriter::new(&root).accepts_outside_paths());

        writer
            .write_asset(&css(Path::new("../up/a.css"), b"a"))
            .expect("write");
        writer
            .write_asset(&css(&base.join("abs").join("b.css"), b"b"))
            .expect("write");
        writer
            .write_asset(&css(Path::new("css/c.css"), b"c"))
            .expect("write");

        assert_eq!(std::fs::read(base.join("up/a.css")).unwrap(), b"a");
        assert_eq!(std::fs::read(base.join("abs/b.css")).unwrap(), b"b");
        assert_eq!(std::fs::read(root.join("css/c.css")).unwrap(), b"c");
        let _ = std::fs::remove_dir_all(&base);
    }

    // A destination with no parent directory to create (here the path clamps
    // away to the root itself) skips `create_dir_all` and attempts the write
    // directly rather than calling `create_dir_all("")`.
    #[test]
    fn destination_without_a_parent_skips_directory_creation() {
        // Root `.` with a path that clamps to nothing leaves the destination at
        // `.`, whose parent is empty; writing to a directory fails, but the
        // point is that no `create_dir_all("")` is attempted first.
        let mut writer = DirAssetWriter::new(".");
        assert!(writer.write_asset(&css(Path::new(".."), b"z")).is_err());
    }
}
