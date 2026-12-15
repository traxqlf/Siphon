//! Unpacks a downloaded archive into the folder of the transfer.
//!
//! One setting turns it on. Siphon only opens the formats it can read without a
//! system tool: `.zip`, `.tar.gz`/`.tgz`, `.7z` and `.rar`. Every entry stays
//! inside the destination folder: a crafted archive cannot write somewhere else.
//!
//! RAR files are read with UnRAR (bundled by the `unrar` crate). The UnRAR
//! licence requires this notice, also kept in `THIRD-PARTY.md`:
//!
//! "UnRAR source code may be used in any software to handle RAR archives
//! without limitations free of charge, but cannot be used to develop RAR
//! (WinRAR) compatible archiver and to re-create RAR compression algorithm,
//! which is proprietary. Distribution of modified UnRAR source code in separate
//! form or as a part of other software is permitted, provided that full text of
//! this paragraph, starting from \"UnRAR source code\" words, is included in
//! license, or in documentation if license is not available, and in source code
//! comments of resulting package."

use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

/// An archive format Siphon knows how to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArchiveKind {
    Zip,
    TarGz,
    SevenZ,
    Rar,
}

/// `true` when `name` ends like an archive Siphon can open. Case is ignored.
pub fn is_archive(name: &str) -> bool {
    kind_of(name).is_some()
}

/// `true` when `name` ends like a RAR archive or a `.partN.rar` volume.
pub fn is_rar(name: &str) -> bool {
    matches!(kind_of(name), Some(ArchiveKind::Rar))
}

/// The format of `name`, judged on its extension only.
fn kind_of(name: &str) -> Option<ArchiveKind> {
    let lower = name.to_lowercase();
    if lower.ends_with(".zip") {
        Some(ArchiveKind::Zip)
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        Some(ArchiveKind::TarGz)
    } else if lower.ends_with(".7z") {
        Some(ArchiveKind::SevenZ)
    } else if lower.ends_with(".rar") {
        Some(ArchiveKind::Rar)
    } else {
        None
    }
}

/// Message for an entry that would be written outside of the destination.
fn outside(entry: &str) -> String {
    format!("Entrée refusée, elle sort du dossier : {entry}")
}

/// Unpacks `archive` into `dest`, creating the folder when it is missing.
pub fn extract(archive: &Path, dest: &Path) -> Result<(), String> {
    let name = archive
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let kind = kind_of(&name).ok_or_else(|| format!("{name} n'est pas une archive prise en charge"))?;

    fs::create_dir_all(dest).map_err(|e| format!("Dossier inutilisable : {e}"))?;

    match kind {
        ArchiveKind::Zip => extract_zip(archive, dest),
        ArchiveKind::TarGz => extract_tar_gz(archive, dest),
        ArchiveKind::SevenZ => extract_7z(archive, dest),
        ArchiveKind::Rar => {
            // A `.partN.rar` volume points back to the first volume: UnRAR
            // opens the next volumes from there.
            let first = rar_first_part(archive).unwrap_or_else(|| archive.to_path_buf());
            extract_rar(&first, dest)
        }
    }
}

/// First volume of the multi-volume RAR set `path` belongs to. `None` when
/// `path` is not a `.partN.rar` volume. The first volume is looked up in the
/// folder, so `part1` and `part10` can have a different number of digits.
pub fn rar_first_part(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let (prefix, marker, digits, extension) = split_rar_volume(name)?;
    if digits.parse::<u64>().ok()? == 1 {
        return Some(path.to_path_buf());
    }

    if let Some(dir) = path.parent() {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let Some((other_prefix, _, other_digits, other_extension)) =
                    file_name.to_str().and_then(split_rar_volume)
                else {
                    continue;
                };
                if !other_prefix.eq_ignore_ascii_case(prefix)
                    || !other_extension.eq_ignore_ascii_case(extension)
                {
                    continue;
                }
                if other_digits.parse::<u64>().ok() == Some(1) {
                    return Some(entry.path());
                }
            }
        }
    }

    // The first volume is not here yet: name it with this volume's padding.
    let first = format!(
        "{prefix}{marker}{:0width$}{extension}",
        1,
        width = digits.len()
    );
    Some(path.with_file_name(first))
}

/// Name shared by every volume of `path`'s set, without the number: `film.rar`
/// for `film.part01.rar`. `None` when `path` is not a `.partN.rar` volume.
pub fn rar_set_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let (prefix, _, _, extension) = split_rar_volume(name)?;
    Some(format!("{prefix}{extension}"))
}

/// Splits `film.part02.rar` into `("film", ".part", "02", ".rar")`. The
/// `.part` marker and the `.rar` ending are accepted in any case.
fn split_rar_volume(name: &str) -> Option<(&str, &str, &str, &str)> {
    let lower = name.to_ascii_lowercase();
    let part = lower.rfind(".part")?;
    let digits_start = part + 5;
    let digits = lower.get(digits_start..)?.strip_suffix(".rar")?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if digits.parse::<u64>().ok()? == 0 {
        return None;
    }
    let digits_end = digits_start + digits.len();
    Some((
        &name[..part],
        &name[part..digits_start],
        &name[digits_start..digits_end],
        &name[digits_end..],
    ))
}

/// Every `.partN.rar` file of the same set as `path` in its folder, ordered by
/// volume number. Empty when `path` is not a `.partN.rar` volume.
pub fn rar_parts(path: &Path) -> Vec<PathBuf> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    let Some((prefix, _, _, extension)) = split_rar_volume(name) else {
        return Vec::new();
    };
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut parts: Vec<(u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some((other_prefix, _, other_digits, other_extension)) =
            file_name.to_str().and_then(split_rar_volume)
        else {
            continue;
        };
        // Any padding width: `part1` and `part10` belong to the same set.
        if !other_prefix.eq_ignore_ascii_case(prefix)
            || !other_extension.eq_ignore_ascii_case(extension)
        {
            continue;
        }
        if let Ok(number) = other_digits.parse::<u64>() {
            parts.push((number, path));
        }
    }
    parts.sort_by_key(|(number, _)| *number);
    parts.into_iter().map(|(_, path)| path).collect()
}

/// `true` when UnRAR can read the whole RAR set starting at `first`. A missing
/// volume gives `false`, so the caller can wait. Another error gives `true`,
/// so the extraction run reports it.
pub fn rar_set_ready(first: &Path) -> bool {
    let listing = match unrar::Archive::new(first).open_for_listing() {
        Ok(listing) => listing,
        Err(error) => return !missing_volume(&error),
    };
    for header in listing {
        if let Err(error) = header {
            return !missing_volume(&error);
        }
    }
    true
}

/// `true` when UnRAR could not open the archive or its next volume.
fn missing_volume(error: &unrar::error::UnrarError) -> bool {
    error.code == unrar::error::Code::EOpen
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("Archive illisible : {e}"))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| format!("Archive zip illisible : {e}"))?;

    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|e| format!("Entrée zip illisible : {e}"))?;

        // `enclosed_name` returns `None` for an entry that points outside of the
        // destination ("../x", absolute path): such an archive is refused whole.
        let Some(relative) = entry.enclosed_name() else {
            return Err(outside(entry.name()));
        };

        let target = dest.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("Dossier impossible : {e}"))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Dossier impossible : {e}"))?;
        }
        let mut out = File::create(&target).map_err(|e| format!("Écriture impossible : {e}"))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("Copie impossible : {e}"))?;
    }

    Ok(())
}

fn extract_7z(archive: &Path, dest: &Path) -> Result<(), String> {
    // The library joins the entry name to the folder without a check: give it
    // our own writer, which refuses an entry that would land outside.
    let root = dest.to_path_buf();

    sevenz_rust::decompress_file_with_extract_fn(archive, dest, |entry, reader, target| {
        if !stays_inside(&root, target) {
            return Err(sevenz_rust::Error::Other(outside(entry.name()).into()));
        }
        sevenz_rust::default_entry_extract_fn(entry, reader, target)
    })
    .map_err(|e| format!("Archive 7z illisible : {e}"))
}

fn extract_rar(archive: &Path, dest: &Path) -> Result<(), String> {
    // First pass over the headers: refuse the whole archive when one entry
    // would land outside `dest` ("../x", absolute path) or needs a password,
    // before writing anything.
    let listing = unrar::Archive::new(archive)
        .open_for_listing()
        .map_err(rar_error)?;
    for header in listing {
        let header = header.map_err(rar_error)?;
        if header.is_encrypted() {
            return Err(rar_locked());
        }
        rar_target(dest, &header.filename)?;
    }

    let mut archive = unrar::Archive::new(archive)
        .open_for_processing()
        .map_err(rar_error)?;
    while let Some(header) = archive.read_header().map_err(rar_error)? {
        let (target, is_dir, encrypted) = {
            let entry = header.entry();
            (
                rar_target(dest, &entry.filename)?,
                entry.is_directory(),
                entry.is_encrypted(),
            )
        };
        if encrypted {
            return Err(rar_locked());
        }
        if is_dir {
            fs::create_dir_all(&target).map_err(|e| format!("Dossier impossible : {e}"))?;
            archive = header.skip().map_err(rar_error)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Dossier impossible : {e}"))?;
            }
            archive = header.extract_to(&target).map_err(rar_error)?;
        }
    }

    Ok(())
}

/// Message for an archive that needs a password Siphon does not have.
fn rar_locked() -> String {
    "Archive rar chiffrée : mot de passe requis".to_string()
}

/// Message for an UnRAR failure; a missing volume or password gets its own text.
fn rar_error(error: unrar::error::UnrarError) -> String {
    if missing_volume(&error) {
        return "Archive rar incomplète : un volume est manquant".to_string();
    }
    match error.code {
        unrar::error::Code::MissingPassword | unrar::error::Code::BadPassword => rar_locked(),
        _ => format!("Archive rar illisible : {error}"),
    }
}

/// Destination path of a RAR entry, refused when it would leave `root`.
fn rar_target(root: &Path, name: &Path) -> Result<PathBuf, String> {
    let target = root.join(name);
    if stays_inside(root, &target) {
        Ok(target)
    } else {
        Err(outside(&name.to_string_lossy()))
    }
}

/// `true` when `path`, read without touching the disk, stays inside `root`.
/// `..` is resolved, so `root/../autre` is refused.
fn stays_inside(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };

    let mut depth = 0usize;
    for component in relative.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            // A root or a drive letter in the middle of a relative path.
            _ => return false,
        }
    }

    true
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("Archive illisible : {e}"))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));

    // The tar crate never follows a `..` part: it skips the entry that carries
    // one, so nothing lands outside of `dest`.
    tar.unpack(dest)
        .map_err(|e| format!("Archive tar.gz illisible : {e}"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};

    use super::{
        extract, is_rar, kind_of, rar_first_part, rar_parts, rar_set_name, rar_set_ready,
        stays_inside, ArchiveKind,
    };

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("siphon-extract-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_extension_names_the_format() {
        assert_eq!(kind_of("film.zip"), Some(ArchiveKind::Zip));
        assert_eq!(kind_of("FILM.ZIP"), Some(ArchiveKind::Zip));
        assert_eq!(kind_of("code.tar.gz"), Some(ArchiveKind::TarGz));
        assert_eq!(kind_of("code.tgz"), Some(ArchiveKind::TarGz));
        assert_eq!(kind_of("sauvegarde.7z"), Some(ArchiveKind::SevenZ));
        assert_eq!(kind_of("archive.rar"), Some(ArchiveKind::Rar));
        assert_eq!(kind_of("ARCHIVE.RAR"), Some(ArchiveKind::Rar));
        assert!(is_rar("archive.rar"));
        assert!(is_rar("film.part01.rar"));
        assert!(!is_rar("film.zip"));
        assert_eq!(kind_of("film.mkv"), None);
        assert_eq!(kind_of("liste.zip.txt"), None);
        assert_eq!(kind_of("archive.rar.txt"), None);
    }

    #[test]
    fn a_zip_lands_in_the_folder_with_its_subfolders() {
        let dir = temp_dir("zip");
        let archive = dir.join("paquet.zip");

        {
            let file = fs::File::create(&archive).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("top.txt", options).unwrap();
            writer.write_all(b"racine").unwrap();
            writer.start_file("docs/readme.txt", options).unwrap();
            writer.write_all(b"sous-dossier").unwrap();
            writer.finish().unwrap();
        }

        let out = dir.join("sortie");
        extract(&archive, &out).expect("extraction");

        assert_eq!(fs::read_to_string(out.join("top.txt")).unwrap(), "racine");
        assert_eq!(
            fs::read_to_string(out.join("docs/readme.txt")).unwrap(),
            "sous-dossier"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zip_that_escapes_the_folder_is_refused() {
        let dir = temp_dir("traversee");
        let archive = dir.join("mechant.zip");

        {
            let file = fs::File::create(&archive).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("../dehors.txt", options).unwrap();
            writer.write_all(b"interdit").unwrap();
            writer.finish().unwrap();
        }

        let out = dir.join("sortie");
        let error = extract(&archive, &out).expect_err("l'entrée doit être refusée");
        assert!(error.contains("sort du dossier"), "{error}");
        assert!(!dir.join("dehors.txt").exists(), "rien ne doit être écrit dehors");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tar_gz_entry_that_escapes_is_skipped() {
        let dir = temp_dir("targz-traversee");
        let archive = dir.join("mechant.tar.gz");

        {
            let file = fs::File::create(&archive).unwrap();
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(encoder);

            let body = b"interdit";
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            // `append_data` refuses a ".." path, so write the raw name the way
            // a crafted archive would carry it.
            let name = b"../dehors.txt";
            header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name);
            header.set_cksum();
            builder.append(&header, &body[..]).unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }

        let out = dir.join("sortie");
        // The tar crate skips such an entry without an error: nothing is written.
        extract(&archive, &out).expect("l'archive s'ouvre, l'entrée est sautée");
        assert!(!dir.join("dehors.txt").exists(), "rien ne doit être écrit dehors");
        assert!(!out.join("dehors.txt").exists(), "ni dedans");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tar_gz_is_unpacked() {
        let dir = temp_dir("targz");
        let archive = dir.join("paquet.tar.gz");

        {
            let file = fs::File::create(&archive).unwrap();
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(encoder);

            let body = b"contenu tar";
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "dossier/fichier.txt", &body[..])
                .unwrap();

            builder.into_inner().unwrap().finish().unwrap();
        }

        let out = dir.join("sortie");
        extract(&archive, &out).expect("extraction");
        assert_eq!(
            fs::read_to_string(out.join("dossier/fichier.txt")).unwrap(),
            "contenu tar"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// Writes a 7z holding `entries` (name, body) into `archive`.
    fn write_7z(archive: &PathBuf, entries: &[(&str, &[u8])]) {
        let mut writer = sevenz_rust::SevenZWriter::create(archive).unwrap();
        for (name, body) in entries {
            let mut entry = sevenz_rust::SevenZArchiveEntry::new();
            entry.name = name.to_string();
            entry.has_stream = true;
            entry.size = body.len() as u64;
            let mut reader = *body;
            writer.push_archive_entry(entry, Some(&mut reader)).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn a_seven_z_lands_in_the_folder() {
        let dir = temp_dir("sevenz");
        let archive = dir.join("paquet.7z");
        write_7z(&archive, &[("note.txt", b"contenu 7z")]);

        let out = dir.join("sortie");
        extract(&archive, &out).expect("extraction");
        assert_eq!(fs::read_to_string(out.join("note.txt")).unwrap(), "contenu 7z");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_seven_z_that_escapes_the_folder_is_refused() {
        let dir = temp_dir("sevenz-traversee");
        let archive = dir.join("mechant.7z");
        write_7z(&archive, &[("../dehors.txt", b"interdit")]);

        let error = extract(&archive, &dir.join("sortie")).expect_err("l'entrée doit être refusée");
        assert!(error.contains("sort du dossier"), "{error}");
        assert!(!dir.join("dehors.txt").exists(), "rien ne doit être écrit dehors");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dot_dot_path_is_read_as_a_step_back() {
        let root = std::path::Path::new("/tmp/racine");
        assert!(stays_inside(root, &root.join("a/b.txt")));
        assert!(stays_inside(root, &root.join("a/../b.txt")));
        assert!(!stays_inside(root, &root.join("../b.txt")));
        assert!(!stays_inside(root, &root.join("a/../../b.txt")));
        assert!(!stays_inside(root, std::path::Path::new("/etc/passwd")));
    }

    /// CRC-32 (IEEE), used by RAR headers and file checksums.
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    /// One RAR 4 block: low 16 bits of the CRC, type, flags, size, fields.
    fn rar_block(kind: u8, flags: u16, body: &[u8]) -> Vec<u8> {
        let mut block = vec![kind];
        block.extend_from_slice(&flags.to_le_bytes());
        block.extend_from_slice(&((7 + body.len()) as u16).to_le_bytes());
        block.extend_from_slice(body);

        let mut out = ((crc32(&block) & 0xFFFF) as u16).to_le_bytes().to_vec();
        out.extend_from_slice(&block);
        out
    }

    /// Writes a RAR 4 archive whose files are stored without compression.
    fn write_rar(archive: &PathBuf, entries: &[(&str, &[u8])]) {
        let entries: Vec<(&str, &[u8], u16)> = entries
            .iter()
            .map(|&(name, body)| (name, body, 0))
            .collect();
        write_rar_entries(archive, &entries);
    }

    /// A stored file entry for RAR 4: header, then the bytes. `whole` is the
    /// full file size and `crc` its checksum, even when `data` is one slice of
    /// a file split across volumes. `extra` adds header flags.
    fn rar_stored_file(name: &str, data: &[u8], whole: usize, crc: u32, extra: u16) -> Vec<u8> {
        let mut fields = Vec::new();
        fields.extend_from_slice(&(data.len() as u32).to_le_bytes()); // packed size
        fields.extend_from_slice(&(whole as u32).to_le_bytes()); // unpacked size
        fields.push(2); // Win32
        fields.extend_from_slice(&crc.to_le_bytes());
        fields.extend_from_slice(&0u32.to_le_bytes()); // file time
        fields.push(20); // format version 2.0
        fields.push(0x30); // method: stored
        fields.extend_from_slice(&(name.len() as u16).to_le_bytes());
        fields.extend_from_slice(&0x20u32.to_le_bytes()); // archive attribute
        fields.extend_from_slice(name.as_bytes());

        let mut out = rar_block(0x74, 0x8000 | extra, &fields);
        out.extend_from_slice(data);
        out
    }

    /// Same as `write_rar`, with extra header flags per entry (`0x0004` marks
    /// an encrypted entry).
    fn write_rar_entries(archive: &PathBuf, entries: &[(&str, &[u8], u16)]) {
        let mut bytes = b"Rar!\x1a\x07\x00".to_vec();
        bytes.extend(rar_block(0x73, 0, &[0u8; 6])); // main header

        for &(name, body, flags) in entries {
            bytes.extend(rar_stored_file(
                name,
                body,
                body.len(),
                crc32(body),
                flags,
            ));
        }

        bytes.extend(rar_block(0x7B, 0x4000, &[])); // end of archive
        fs::write(archive, bytes).unwrap();
    }

    /// RAR 4 main header of one volume: volume flag, new numbering, and the
    /// first-volume flag on the first volume only.
    fn rar_volume_main(first: bool) -> Vec<u8> {
        rar_block(0x73, if first { 0x0111 } else { 0x0011 }, &[0u8; 6])
    }

    /// Writes a RAR 4 archive in which each volume holds one whole stored file.
    /// Returns the volume paths in order.
    fn write_rar_volumes(dir: &Path, base: &str, entries: &[(&str, &[u8])]) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for (index, &(name, body)) in entries.iter().enumerate() {
            let last = index + 1 == entries.len();
            let mut bytes = b"Rar!\x1a\x07\x00".to_vec();
            bytes.extend(rar_volume_main(index == 0));
            bytes.extend(rar_stored_file(name, body, body.len(), crc32(body), 0));
            // The end block says another volume follows, except on the last one.
            bytes.extend(rar_block(0x7B, if last { 0x4000 } else { 0x4001 }, &[]));
            let path = dir.join(format!("{base}.part{}.rar", index + 1));
            fs::write(&path, bytes).unwrap();
            paths.push(path);
        }
        paths
    }

    /// Writes a two-volume RAR 4 archive holding one stored file cut at `cut`.
    fn write_split_rar(
        dir: &Path,
        base: &str,
        name: &str,
        body: &[u8],
        cut: usize,
    ) -> (PathBuf, PathBuf) {
        let first = dir.join(format!("{base}.part1.rar"));
        let second = dir.join(format!("{base}.part2.rar"));

        let mut bytes = b"Rar!\x1a\x07\x00".to_vec();
        bytes.extend(rar_volume_main(true));
        bytes.extend(rar_stored_file(
            name,
            &body[..cut],
            body.len(),
            crc32(body),
            0x0002, // split after: the file goes on in the next volume
        ));
        bytes.extend(rar_block(0x7B, 0x4001, &[]));
        fs::write(&first, bytes).unwrap();

        let mut bytes = b"Rar!\x1a\x07\x00".to_vec();
        bytes.extend(rar_volume_main(false));
        bytes.extend(rar_stored_file(
            name,
            &body[cut..],
            body.len(),
            crc32(body),
            0x0001, // split before: the start is in the previous volume
        ));
        bytes.extend(rar_block(0x7B, 0x4000, &[]));
        fs::write(&second, bytes).unwrap();

        (first, second)
    }

    #[test]
    fn a_rar_lands_in_the_folder_with_its_subfolders() {
        let dir = temp_dir("rar");
        let archive = dir.join("paquet.rar");
        write_rar(
            &archive,
            &[("bonjour.txt", b"salut"), ("sous/note.txt", b"dossier")],
        );

        let out = dir.join("sortie");
        extract(&archive, &out).expect("extraction");

        assert_eq!(fs::read_to_string(out.join("bonjour.txt")).unwrap(), "salut");
        assert_eq!(
            fs::read_to_string(out.join("sous/note.txt")).unwrap(),
            "dossier"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rar_that_escapes_the_folder_is_refused() {
        let dir = temp_dir("rar-traversee");
        let archive = dir.join("mechant.rar");
        write_rar(
            &archive,
            &[("bonjour.txt", b"salut"), ("../dehors.txt", b"interdit")],
        );

        let out = dir.join("sortie");
        let error = extract(&archive, &out).expect_err("l'entrée doit être refusée");
        assert!(error.contains("sort du dossier"), "{error}");
        assert!(!dir.join("dehors.txt").exists(), "rien ne doit être écrit dehors");
        assert!(
            !out.join("bonjour.txt").exists(),
            "l'archive est refusée en entier"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_rar_reports_an_error() {
        let dir = temp_dir("rar-casse");
        let archive = dir.join("casse.rar");
        fs::write(&archive, b"ceci n'est pas un rar").unwrap();

        let error = extract(&archive, &dir.join("sortie")).expect_err("archive illisible");
        assert!(error.contains("Archive rar illisible"), "{error}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_encrypted_rar_is_refused_before_any_write() {
        let dir = temp_dir("rar-chiffre");
        let archive = dir.join("secret.rar");
        // The first file is readable, the second needs a password: nothing
        // must be written, not even the first file.
        write_rar_entries(
            &archive,
            &[
                ("bonjour.txt", b"salut", 0),
                ("secret.txt", b"cache", 0x0004),
            ],
        );

        let out = dir.join("sortie");
        let error = extract(&archive, &out).expect_err("archive chiffrée");
        assert!(error.contains("chiffrée"), "{error}");
        assert!(
            !out.join("bonjour.txt").exists(),
            "rien n'est extrait avant le refus"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// Real archives: RAR 4 compressed (`version.rar`, from the unrar.rs test
    /// data) and RAR 5 (`rar5.rar`, from the libarchive test suite).
    #[test]
    fn real_rar4_compressed_and_rar5_archives_are_unpacked() {
        let dir = temp_dir("rar-reels");

        let archive = dir.join("version.rar");
        fs::write(&archive, include_bytes!("../tests/fixtures/version.rar")).unwrap();
        extract(&archive, &dir).expect("RAR 4 compressé");
        assert_eq!(
            fs::read_to_string(dir.join("VERSION")).unwrap(),
            "unrar-0.4.0"
        );

        let archive = dir.join("rar5.rar");
        fs::write(&archive, include_bytes!("../tests/fixtures/rar5.rar")).unwrap();
        extract(&archive, &dir).expect("RAR 5");
        assert_eq!(
            fs::read_to_string(dir.join("helloworld.txt")).unwrap(),
            "hello libarchive test suite!\n"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_part_name_points_back_to_the_first_volume() {
        assert_eq!(
            rar_first_part(Path::new("/dl/film.part002.rar")),
            Some(PathBuf::from("/dl/film.part001.rar"))
        );
        assert_eq!(
            rar_first_part(Path::new("/dl/FILM.PART2.RAR")),
            Some(PathBuf::from("/dl/FILM.PART1.RAR"))
        );
        assert_eq!(rar_first_part(Path::new("/dl/film.rar")), None);
        assert_eq!(rar_first_part(Path::new("/dl/film.part0.rar")), None);
        assert_eq!(rar_first_part(Path::new("/dl/film.part1.rar.txt")), None);
    }

    #[test]
    fn a_rar_in_several_volumes_waits_for_the_last_one() {
        let dir = temp_dir("rar-volumes");
        let parts = write_rar_volumes(
            &dir,
            "paquet",
            &[
                ("premier.txt", b"salut"),
                ("second.txt", b"dossier"),
                ("troisieme.txt", b"fin"),
            ],
        );
        let out = dir.join("sortie");

        // Only the first part has arrived: not ready, and nothing is written.
        let saved: Vec<Vec<u8>> = parts.iter().map(|path| fs::read(path).unwrap()).collect();
        fs::remove_file(&parts[1]).unwrap();
        fs::remove_file(&parts[2]).unwrap();
        assert!(!rar_set_ready(&parts[0]));
        let error = extract(&parts[0], &out).expect_err("volume suivant manquant");
        assert!(error.contains("incomplète"), "{error}");
        assert!(!out.join("premier.txt").exists(), "rien n'est écrit avant le dernier volume");

        // The second part arrives: the third one is still missing.
        fs::write(&parts[1], &saved[1]).unwrap();
        assert!(!rar_set_ready(&parts[0]));
        assert_eq!(rar_parts(&parts[1]), vec![parts[0].clone(), parts[1].clone()]);

        // The last part arrives: extraction starts from the first volume and
        // unpacks all files.
        fs::write(&parts[2], &saved[2]).unwrap();
        assert!(rar_set_ready(&parts[0]));
        extract(&parts[2], &out).expect("extraction des trois volumes");
        assert_eq!(fs::read_to_string(out.join("premier.txt")).unwrap(), "salut");
        assert_eq!(fs::read_to_string(out.join("second.txt")).unwrap(), "dossier");
        assert_eq!(fs::read_to_string(out.join("troisieme.txt")).unwrap(), "fin");
        assert_eq!(rar_parts(&parts[0]), parts);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rar_split_inside_a_file_is_reassembled() {
        let dir = temp_dir("rar-decoupe");
        let (first, second) = write_split_rar(&dir, "film", "bonjour.txt", b"salut", 2);
        let out = dir.join("sortie");

        let second_bytes = fs::read(&second).unwrap();
        fs::remove_file(&second).unwrap();
        assert!(!rar_set_ready(&first));

        fs::write(&second, second_bytes).unwrap();
        assert!(rar_set_ready(&first));
        // Started from the second part: the set is found back to the first.
        extract(&second, &out).expect("extraction des deux volumes");
        assert_eq!(fs::read_to_string(out.join("bonjour.txt")).unwrap(), "salut");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parts_are_grouped_whatever_their_padding() {
        let dir = temp_dir("rar-noms");
        for name in [
            "film.part1.rar",
            "film.part2.rar",
            "film.part10.rar",
            "autre.part1.rar",
        ] {
            fs::write(dir.join(name), b"").unwrap();
        }

        assert_eq!(
            rar_first_part(&dir.join("film.part10.rar")),
            Some(dir.join("film.part1.rar"))
        );
        assert_eq!(
            rar_parts(&dir.join("film.part2.rar")),
            vec![
                dir.join("film.part1.rar"),
                dir.join("film.part2.rar"),
                dir.join("film.part10.rar"),
            ]
        );
        assert_eq!(
            rar_set_name(&dir.join("film.part10.rar")).as_deref(),
            Some("film.rar")
        );
        assert_eq!(
            rar_parts(&dir.join("autre.part1.rar")),
            vec![dir.join("autre.part1.rar")]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_ten_volume_rar_starts_from_part_one() {
        let dir = temp_dir("rar-dix");
        let entries = [
            ("f01.txt", &b"un"[..]),
            ("f02.txt", &b"deux"[..]),
            ("f03.txt", &b"trois"[..]),
            ("f04.txt", &b"quatre"[..]),
            ("f05.txt", &b"cinq"[..]),
            ("f06.txt", &b"six"[..]),
            ("f07.txt", &b"sept"[..]),
            ("f08.txt", &b"huit"[..]),
            ("f09.txt", &b"neuf"[..]),
            ("f10.txt", &b"dix"[..]),
        ];
        let parts = write_rar_volumes(&dir, "film", &entries);
        let out = dir.join("sortie");

        assert_eq!(parts.len(), 10);
        assert_eq!(rar_first_part(&parts[9]), Some(parts[0].clone()));
        assert_eq!(rar_parts(&parts[0]), parts);
        assert!(rar_set_ready(&parts[0]));

        // The last volume triggers the extraction, which starts at part 1.
        extract(&parts[9], &out).expect("extraction des dix volumes");
        assert_eq!(fs::read_to_string(out.join("f01.txt")).unwrap(), "un");
        assert_eq!(fs::read_to_string(out.join("f10.txt")).unwrap(), "dix");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plain_file_is_ignored() {
        let dir = temp_dir("texte");
        let file = dir.join("notes.txt");
        fs::write(&file, b"rien a extraire").unwrap();

        let error = extract(&file, &dir.join("sortie")).expect_err("ce n'est pas une archive");
        assert!(error.contains("pas une archive"), "{error}");

        let _ = fs::remove_dir_all(&dir);
    }
}
