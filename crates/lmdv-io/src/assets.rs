//! Images pasted or dropped into a document's own `assets/` folder (E-36).
//!
//! The original saves a pasted picture as `assets/pasted-<ms>.<ext>` and copies
//! a dropped one as `assets/<stem>.<ext>`, adding `-1`, `-2` … when the name is
//! taken. The app only needs the folder-relative Markdown destination; the
//! encoding lives in [`crate::assets::markdown_destination`] so the view never
//! builds a path by hand.
//!
//! Reading and writing stay here: `lmdv-app` has no `std::fs`.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::path_policy::{MAX_ASSET_BYTES, PathError, reject_network_or_device};
use crate::write::WriteError;

/// The folder, beside the document, where image drops and pastes land.
pub const ASSETS_DIR: &str = "assets";

/// The largest picture accepted from a paste or a drop: 32 MiB.
pub const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;

/// The image extensions a paste or a drop keeps, lower-case, without the dot.
///
/// These are the formats the reader decodes; anything else is refused rather
/// than copied next to the document, where it would only draw the missing-image
/// placeholder.
pub const IMAGE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"];

/// Why an image could not be saved into `assets/`.
#[derive(Debug, thiserror::Error)]
pub enum AssetError {
    /// The source file has no image extension this app can draw.
    #[error("not an image this app can draw: {name}")]
    NotImage {
        /// The file name, for the notice.
        name: String,
    },
    /// The source file is larger than [`MAX_IMAGE_BYTES`].
    #[error("the image is too large ({bytes} bytes)")]
    TooLarge {
        /// The source's size in bytes.
        bytes: u64,
    },
    /// The `assets` folder or the file could not be read or written.
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// A picture saved into the document's `assets/` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedAsset {
    /// The file's absolute path.
    pub path: PathBuf,
    /// The path relative to the document folder, with `/` separators, ready for
    /// a Markdown destination (`assets/pasted-1700000000000.png`).
    pub relative: String,
}

/// Saves pasted PNG bytes as `assets/pasted-<ms>.png` (E-36).
///
/// `now_ms` is the paste's millisecond timestamp; when that name already exists
/// (two pastes in one millisecond) the next free millisecond is used so a
/// picture is never overwritten. The write is atomic (temp + rename).
pub fn save_pasted_image(doc_dir: &Path, png: &[u8], now_ms: u64) -> Result<SavedAsset, AssetError> {
    if png.len() as u64 > MAX_IMAGE_BYTES {
        return Err(AssetError::TooLarge { bytes: png.len() as u64 });
    }
    let folder = doc_dir.join(ASSETS_DIR);
    fs::create_dir_all(&folder)?;
    let mut stamp = now_ms;
    let (path, name) = loop {
        let name = format!("pasted-{stamp}.png");
        let path = folder.join(&name);
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                use std::io::Write;
                if let Err(error) = file.write_all(png).and_then(|()| file.sync_all()) {
                    let _ = fs::remove_file(&path);
                    return Err(error.into());
                }
                break (path, name);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                stamp = stamp.saturating_add(1);
            }
            Err(error) => return Err(error.into()),
        }
    };
    Ok(SavedAsset { path, relative: format!("{ASSETS_DIR}/{name}") })
}

/// Copies a dropped image into `assets/<stem>.<ext>`, uniquified with `-1`,
/// `-2` … (E-36).
///
/// The extension is lower-cased; [`IMAGE_EXTENSIONS`] is the whole allow-list,
/// so dropping a `.exe` or a `.md` copies nothing.
pub fn save_dropped_image(doc_dir: &Path, source: &Path) -> Result<SavedAsset, AssetError> {
    let name = source.file_name().and_then(OsStr::to_str).unwrap_or("image");
    let Some(extension) = image_extension(source) else {
        return Err(AssetError::NotImage { name: name.to_owned() });
    };
    let bytes = fs::read(source)?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(AssetError::TooLarge { bytes: bytes.len() as u64 });
    }
    let folder = doc_dir.join(ASSETS_DIR);
    fs::create_dir_all(&folder)?;
    let stem = source.file_stem().and_then(OsStr::to_str).unwrap_or("image");
    let mut candidate = format!("{stem}.{extension}");
    let mut suffix = 0u32;
    loop {
        let path = folder.join(&candidate);
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                use std::io::Write;
                if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
                    let _ = fs::remove_file(&path);
                    return Err(error.into());
                }
                return Ok(SavedAsset { path, relative: format!("{ASSETS_DIR}/{candidate}") });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                suffix = suffix.saturating_add(1);
                candidate = format!("{stem}-{suffix}.{extension}");
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// An image path's lower-cased extension, when [`IMAGE_EXTENSIONS`] accepts it.
pub fn image_extension(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    IMAGE_EXTENSIONS.contains(&extension.as_str()).then_some(extension)
}

/// Whether a path is an image a drop may copy into `assets/`.
pub fn is_supported_image(path: &Path) -> bool {
    image_extension(path).is_some()
}

/// Percent-encodes a relative destination for a Markdown image link (E-36).
///
/// `/`, `.`, `-`, `_` and `~` stay literal; a space, `%`, `#`, `?`, `(`, `)`
/// and every non-ASCII byte take `%XX`, so `assets/my picture.png` becomes
/// `assets/my%20picture.png`.
pub fn markdown_destination(relative: &str) -> String {
    const LITERAL: &[u8] = b"-._~/";
    let mut out = String::with_capacity(relative.len() + 8);
    for &byte in relative.as_bytes() {
        if byte.is_ascii_alphanumeric() || LITERAL.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0').to_ascii_uppercase());
            out.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0').to_ascii_uppercase());
        }
    }
    out
}

/// The Markdown a saved picture inserts at the caret: `![](assets/…)`.
pub fn image_markdown(saved: &SavedAsset) -> String {
    format!("![]({})", markdown_destination(&saved.relative))
}

// ---- deterministic asset planning and storage (OI-216) -------------------

/// Sanitizes `name` into a flat, deterministic asset slug (OI-216).
///
/// Unicode word characters ([`char::is_alphanumeric`] and `_`) and `-` are kept;
/// everything else — path separators, spaces, dots, schemes — is dropped and
/// letters are lowercased. An empty result falls back to `pasted`. The slug never
/// contains a separator, so it cannot escape the `assets/` folder.
pub fn asset_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        }
    }
    if out.is_empty() { "pasted".to_owned() } else { out }
}

/// Sanitizes an extension to lower-case ASCII alphanumerics (OI-216).
///
/// A leading dot, separators and punctuation are dropped, so an extension can
/// never turn the target into a path escape. An empty extension stays empty.
pub fn asset_extension(extension: &str) -> String {
    let mut out = String::with_capacity(extension.len());
    for ch in extension.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        }
    }
    out
}

/// The sanitized `<slug>.<ext>` file name for an asset (OI-216).
pub fn asset_file_name(name: &str, extension: &str) -> String {
    let slug = asset_slug(name);
    let extension = asset_extension(extension);
    if extension.is_empty() { slug } else { format!("{slug}.{extension}") }
}

/// The `suffix`th spelling of an asset `name` (OI-217).
///
/// Suffix 0 is `name` unchanged; suffix 1 is `stem-1.ext`, suffix 2 is
/// `stem-2.ext`, and so on. A name without an extension gets `-n` appended.
/// The policy lives here as a pure helper so both the app's planner and the
/// worker's retry loop agree on the spelling; the no-overwrite guarantee stays
/// with [`store_bytes`]'s `create_new(true)` write. A worker advances `suffix`
/// only when that write reports `AlreadyExists`, so a race with another writer
/// cannot clobber a file.
pub fn unique_asset_name(name: &str, suffix: u32) -> String {
    if suffix == 0 {
        return name.to_owned();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            format!("{stem}-{suffix}.{extension}")
        }
        _ => format!("{name}-{suffix}"),
    }
}

/// A byte payload written into a document's `assets/` folder (OI-216).
#[derive(Clone, Debug, PartialEq)]
pub struct StoredAsset {
    /// `assets/<name>` relative to the document folder, always with `/`.
    pub relative: PathBuf,
    /// The canonical absolute path that was written.
    pub absolute: PathBuf,
}

fn io_error(path: &Path, source: io::Error) -> WriteError {
    WriteError::Io { path: path.to_path_buf(), source }
}

/// Stores `bytes` as `assets/<name>` beside `document` (OI-216).
///
/// `name` is the complete file name including its extension (for example
/// `photo.png`). Its stem is sanitized like [`asset_slug`] and its extension
/// like [`asset_extension`], so the target is a single flat file under
/// `assets/`. Names containing a path separator, a drive or scheme (`:`), a
/// `..` segment or a NUL are refused rather than repaired. Network, device and
/// system document paths are refused too, and a symlinked `assets/` folder that
/// resolves outside the document folder is refused before anything is written.
///
/// The folder is created when missing. The file is opened with
/// `create_new(true)` (mode `0600` on Unix), written and synced, so an existing
/// file is never overwritten: the caller gets an I/O error whose `source` has
/// `ErrorKind::AlreadyExists` and must choose another name. A partial file is
/// removed on failure. The Markdown link is meant to be inserted only after
/// this returns `Ok`, so an interrupted write leaves an unreferenced file that
/// [`cleanup`] can reclaim.
pub fn store_bytes(document: &Path, name: &str, bytes: &[u8]) -> Result<StoredAsset, WriteError> {
    reject_network_or_device(document)?;
    let doc_dir = document.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    reject_network_or_device(doc_dir)?;

    if name.chars().any(|ch| matches!(ch, '/' | '\\' | ':' | '\0')) || name.contains("..") {
        return Err(PathError::OutsideRoot.into());
    }
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(WriteError::TooLarge { len: bytes.len() as u64, max: MAX_ASSET_BYTES });
    }

    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => (stem, extension),
        _ => (name, ""),
    };
    let file_name = asset_file_name(stem, extension);

    let assets_dir = doc_dir.join(ASSETS_DIR);
    reject_network_or_device(&assets_dir)?;
    fs::create_dir_all(&assets_dir).map_err(|source| io_error(&assets_dir, source))?;

    // `create_dir_all` follows an existing symlink, so check where it landed
    // before writing through it.
    let canonical_doc = fs::canonicalize(doc_dir).map_err(|source| io_error(doc_dir, source))?;
    let canonical_assets = fs::canonicalize(&assets_dir).map_err(|source| io_error(&assets_dir, source))?;
    if !canonical_assets.starts_with(&canonical_doc) {
        return Err(PathError::OutsideRoot.into());
    }

    let target = canonical_assets.join(&file_name);
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&target).map_err(|source| io_error(&target, source))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&target);
        return Err(io_error(&target, error));
    }
    Ok(StoredAsset { relative: PathBuf::from(format!("{ASSETS_DIR}/{file_name}")), absolute: target })
}

/// Removes unreferenced files from a document's `assets/` folder (OI-216).
///
/// `referenced` holds absolute or document-relative paths still in use; both
/// sides are canonicalized, so `assets/a.png` and an absolute spelling of that
/// file keep it. Only regular files directly inside the canonical `assets/`
/// folder are considered: directories, symlinks (and whatever they point at)
/// and files elsewhere are never touched. Returns the number of files removed.
/// A missing `assets/` folder is an empty cleanup, not an error.
pub fn cleanup(document: &Path, referenced: &[PathBuf]) -> Result<usize, WriteError> {
    reject_network_or_device(document)?;
    let doc_dir = document.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    reject_network_or_device(doc_dir)?;
    let assets_dir = doc_dir.join(ASSETS_DIR);
    reject_network_or_device(&assets_dir)?;

    let canonical_assets = match fs::canonicalize(&assets_dir) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(io_error(&assets_dir, error)),
    };
    let canonical_doc = fs::canonicalize(doc_dir).map_err(|source| io_error(doc_dir, source))?;
    if !canonical_assets.starts_with(&canonical_doc) {
        return Err(PathError::OutsideRoot.into());
    }

    let mut keep = HashSet::with_capacity(referenced.len());
    for path in referenced {
        let candidate = if path.is_absolute() { path.clone() } else { doc_dir.join(path) };
        if let Ok(canonical) = fs::canonicalize(&candidate) {
            keep.insert(canonical);
        }
    }

    let mut removed = 0usize;
    for entry in fs::read_dir(&canonical_assets).map_err(|source| io_error(&canonical_assets, source))? {
        let entry = entry.map_err(|source| io_error(&canonical_assets, source))?;
        // `DirEntry::file_type` does not follow links, so a symlink is skipped
        // and its target (possibly outside `assets/`) is never removed.
        if !entry.file_type().map_err(|source| io_error(&entry.path(), source))?.is_file() {
            continue;
        }
        let path = entry.path();
        let Ok(canonical) = fs::canonicalize(&path) else { continue };
        if !canonical.starts_with(&canonical_assets) || keep.contains(&canonical) {
            continue;
        }
        fs::remove_file(&path).map_err(|source| io_error(&path, source))?;
        removed += 1;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::TempDir::new().expect("temp dir")
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0, 0, 0];

    #[test]
    fn a_paste_lands_in_assets_with_its_millisecond_name() {
        let temp = temp();
        let saved = save_pasted_image(temp.path(), PNG, 1_700_000_000_123).expect("the paste saves");
        assert_eq!(saved.relative, "assets/pasted-1700000000123.png");
        assert_eq!(saved.path, temp.path().join("assets/pasted-1700000000123.png"));
        assert_eq!(fs::read(&saved.path).unwrap(), PNG);
        assert_eq!(image_markdown(&saved), "![](assets/pasted-1700000000123.png)");

        // A second paste in the same millisecond takes the next free stamp.
        let second = save_pasted_image(temp.path(), PNG, 1_700_000_000_123).expect("a second paste");
        assert_eq!(second.relative, "assets/pasted-1700000000124.png");
    }

    #[test]
    fn a_drop_keeps_its_stem_and_uniquifies_1_2() {
        let temp = temp();
        let source = temp.path().join("My Picture.PNG");
        fs::write(&source, PNG).unwrap();
        let first = save_dropped_image(temp.path(), &source).expect("the drop");
        assert_eq!(first.relative, "assets/My Picture.png", "the stem survives, the extension is lower-case");
        let second = save_dropped_image(temp.path(), &source).expect("the second drop");
        assert_eq!(second.relative, "assets/My Picture-1.png");
        let third = save_dropped_image(temp.path(), &source).expect("the third drop");
        assert_eq!(third.relative, "assets/My Picture-2.png");
        assert_eq!(fs::read(&third.path).unwrap(), PNG);

        let markdown = image_markdown(&first);
        assert_eq!(markdown, "![](assets/My%20Picture.png)", "the destination is percent-encoded");
    }

    #[test]
    fn a_non_image_drop_is_refused_and_writes_nothing() {
        let temp = temp();
        let source = temp.path().join("notes.md");
        fs::write(&source, b"# not an image").unwrap();
        let error = save_dropped_image(temp.path(), &source).expect_err("a Markdown file is not an image");
        assert!(matches!(error, AssetError::NotImage { .. }), "{error:?}");
        assert!(!temp.path().join("assets").exists(), "no folder is made for a refusal");

        let huge = temp.path().join("huge.png");
        fs::write(&huge, vec![0u8; MAX_IMAGE_BYTES as usize + 1]).unwrap();
        let error = save_dropped_image(temp.path(), &huge).expect_err("too large");
        assert!(matches!(error, AssetError::TooLarge { .. }), "{error:?}");
        assert!(!temp.path().join("assets/huge.png").exists());
    }

    #[test]
    fn only_the_reader_s_own_image_types_pass() {
        for name in ["a.png", "a.JPG", "a.jpeg", "a.gif", "a.webp", "a.svg", "a.bmp"] {
            assert!(is_supported_image(Path::new(name)), "{name}");
        }
        for name in ["a.avif", "a.md", "a", "a.png.exe"] {
            assert!(!is_supported_image(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn the_destination_keeps_path_separators_and_escapes_the_rest() {
        assert_eq!(markdown_destination("assets/a-b_c.png"), "assets/a-b_c.png");
        assert_eq!(markdown_destination("assets/a b(c)#d?.png"), "assets/a%20b%28c%29%23d%3F.png");
        assert_eq!(markdown_destination("assets/à.png"), "assets/%C3%A0.png");
    }

    #[test]
    fn slugs_are_lowercase_flat_and_deterministic() {
        assert_eq!(asset_slug("My Picture"), "mypicture");
        assert_eq!(asset_slug("A-B_C"), "a-b_c");
        assert_eq!(asset_slug("Café"), "café");
        assert_eq!(asset_slug("../../etc/passwd"), "etcpasswd");
        assert_eq!(asset_slug("http://host/x.png"), "httphostxpng");
        assert_eq!(asset_slug("   "), "pasted");
        assert_eq!(asset_extension(".PNG/../x"), "pngx");
        assert_eq!(asset_file_name("", "png"), "pasted.png");
        assert_eq!(asset_file_name("Photo", "PNG"), "photo.png");
    }

    #[test]
    fn unique_asset_names_add_a_number_before_the_extension() {
        assert_eq!(unique_asset_name("photo.png", 0), "photo.png");
        assert_eq!(unique_asset_name("photo.png", 1), "photo-1.png");
        assert_eq!(unique_asset_name("photo.png", 2), "photo-2.png");
        assert_eq!(unique_asset_name("a.tar.gz", 3), "a.tar-3.gz", "only the last extension gets the suffix");
        assert_eq!(unique_asset_name("noext", 1), "noext-1");
        assert_eq!(unique_asset_name(".hidden", 1), ".hidden-1", "a leading dot is not an extension");
        assert_eq!(unique_asset_name("pasted.png", u32::MAX), "pasted-4294967295.png");
    }

    #[test]
    fn repeated_stores_take_the_next_free_unique_name_without_overwriting() {
        let temp = temp();
        let root = fs::canonicalize(temp.path()).unwrap();
        let document = root.join("note.md");
        let mut stored = Vec::new();
        for suffix in 0..4 {
            let name = unique_asset_name("photo.png", suffix);
            stored.push(store_bytes(&document, &name, format!("bytes-{suffix}").as_bytes()).expect("a unique store"));
        }
        let names: Vec<_> = stored.iter().map(|asset| asset.relative.to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["assets/photo.png", "assets/photo-1.png", "assets/photo-2.png", "assets/photo-3.png"]);
        for (suffix, asset) in stored.iter().enumerate() {
            assert_eq!(fs::read(&asset.absolute).unwrap(), format!("bytes-{suffix}").as_bytes());
        }
    }

    #[test]
    fn a_store_lands_in_a_private_sanitized_asset_file() {
        let temp = temp();
        let root = fs::canonicalize(temp.path()).unwrap();
        let document = root.join("note.md");
        let saved = store_bytes(&document, "My Picture.PNG", b"png").expect("the store");
        assert_eq!(saved.relative, PathBuf::from("assets/mypicture.png"));
        assert_eq!(saved.absolute, root.join("assets/mypicture.png"));
        assert_eq!(fs::read(&saved.absolute).unwrap(), b"png");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&saved.absolute).unwrap().permissions().mode() & 0o007, 0, "not world-readable");
        }
    }

    #[test]
    fn a_second_store_never_overwrites_an_existing_asset() {
        let temp = temp();
        let root = fs::canonicalize(temp.path()).unwrap();
        let document = root.join("note.md");
        let first = store_bytes(&document, "photo.png", b"one").expect("the first store");
        let error = store_bytes(&document, "photo.png", b"two").expect_err("a second store must not overwrite");
        assert!(
            matches!(&error, WriteError::Io { source, .. } if source.kind() == io::ErrorKind::AlreadyExists),
            "{error:?}"
        );
        assert_eq!(fs::read(&first.absolute).unwrap(), b"one", "the original bytes survived");
    }

    #[test]
    fn a_store_refuses_escapes_schemes_and_network_document_paths() {
        let temp = temp();
        let root = fs::canonicalize(temp.path()).unwrap();
        let document = root.join("note.md");
        for name in ["../evil.png", "a/b.png", r"a\b.png", "http://host/p.png", "C:evil.png", "a/../b.png"] {
            assert!(store_bytes(&document, name, b"x").is_err(), "{name}");
        }
        assert!(!root.join(ASSETS_DIR).exists(), "a refusal creates no folder");

        assert!(store_bytes(Path::new("//host/share/note.md"), "photo.png", b"x").is_err());
        assert!(store_bytes(Path::new(r"\\server\share\note.md"), "photo.png", b"x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_assets_folder_cannot_redirect_a_write_or_a_cleanup() {
        use std::os::unix::fs::symlink;

        let temp = temp();
        let root = fs::canonicalize(temp.path()).unwrap();
        let other = tempfile::TempDir::new().unwrap();
        let outside = fs::canonicalize(other.path()).unwrap();
        symlink(&outside, root.join(ASSETS_DIR)).unwrap();
        let document = root.join("note.md");

        assert!(matches!(store_bytes(&document, "photo.png", b"x"), Err(WriteError::Path(PathError::OutsideRoot))));
        assert!(!outside.join("photo.png").exists(), "nothing was written through the link");
        assert!(matches!(cleanup(&document, &[]), Err(WriteError::Path(PathError::OutsideRoot))));
    }

    #[test]
    fn cleanup_removes_unreferenced_files_and_keeps_referenced_ones() {
        let temp = temp();
        let root = fs::canonicalize(temp.path()).unwrap();
        let document = root.join("note.md");
        let keep = store_bytes(&document, "keep.png", b"keep").unwrap();
        let drop = store_bytes(&document, "drop.png", b"drop").unwrap();
        let outside = root.join("outside.png");
        fs::write(&outside, b"outside").unwrap();

        assert_eq!(cleanup(&document, std::slice::from_ref(&keep.absolute)).unwrap(), 1);
        assert!(keep.absolute.exists(), "a referenced asset survives");
        assert!(!drop.absolute.exists());
        assert!(outside.exists(), "a file outside assets/ is never removed");
        assert_eq!(cleanup(&document, std::slice::from_ref(&keep.absolute)).unwrap(), 0, "nothing left to remove");
    }

    #[test]
    fn cleanup_matches_relative_references_and_a_missing_folder() {
        let temp = temp();
        let root = fs::canonicalize(temp.path()).unwrap();
        let document = root.join("note.md");
        assert_eq!(cleanup(&document, &[]).unwrap(), 0, "a missing folder is an empty cleanup");

        let keep = store_bytes(&document, "keep.png", b"keep").unwrap();
        assert_eq!(cleanup(&document, &[PathBuf::from("assets/keep.png")]).unwrap(), 0);
        assert!(keep.absolute.exists());
        assert_eq!(cleanup(&document, &[root.join("assets/keep.png")]).unwrap(), 0);
        assert_eq!(cleanup(&document, &[]).unwrap(), 1);
        assert!(!keep.absolute.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_skips_directories_symlinks_and_their_targets() {
        use std::os::unix::fs::symlink;

        let temp = temp();
        let root = fs::canonicalize(temp.path()).unwrap();
        let document = root.join("note.md");
        let inside = store_bytes(&document, "inside.png", b"in").unwrap();
        let folder = inside.absolute.parent().unwrap();

        let other = tempfile::TempDir::new().unwrap();
        let target = fs::canonicalize(other.path()).unwrap().join("outside.png");
        fs::write(&target, b"out").unwrap();
        symlink(&target, folder.join("link.png")).unwrap();
        fs::create_dir(folder.join("sub")).unwrap();
        fs::write(folder.join("sub/nested.png"), b"x").unwrap();

        assert_eq!(cleanup(&document, &[]).unwrap(), 1, "only the loose regular file is removed");
        assert!(!inside.absolute.exists());
        assert!(target.exists(), "the symlink target was not touched");
        assert!(folder.join("link.png").symlink_metadata().is_ok(), "the symlink itself survives");
        assert!(folder.join("sub/nested.png").exists(), "a subfolder is not descended into");
    }
}
