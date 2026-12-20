//! 7z-Backend auf Basis von `sevenz-rust2` (LZMA/LZMA2, PPMd, BZip2,
//! Deflate, Zstd, Brotli, LZ4, BCJ-Filter; AES-256).
//!
//! Volumes: `x.7z` oder `x.7z.001…` (verkettet über [`MultiFileReader`]).
//!
//! Passwortprüfung:
//! * Verschlüsselte Header: Header mit dem Kandidaten entschlüsseln und
//!   parsen (Dekompression + Strukturprüfung) – zuverlässig.
//! * Sonst gibt es keinen Prüfwert. Geprüft wird der erste Eintrag des
//!   verschlüsselten Blocks mit dem kleinsten ersten Eintrag (bei Solid-Blöcken
//!   muss nur bis zu dessen Ende dekodiert werden): Dekodierfehler oder
//!   CRC-Abweichung → `Wrong`. Ein falsches Passwort scheitert bei
//!   komprimierten Daten meist nach wenigen Bytes. Ist der Eintrag größer als
//!   `max_verify_bytes`, wird nur bis dahin dekodiert → `Likely`.

use std::io::{self, Read};

use au_core::model::ArchiveFormat;
use sevenz_rust2::{Archive, ArchiveEntry, BlockDecoder, Password};

use crate::api::{
    ArchiveBackend, ArchiveInfo, COPY_BUF, EntryAction, EntryError, EntryInfo, EntryKind,
    EntryOutcome, ExtractOptions, ExtractReport, ExtractSink, OpenArchive, PasswordCheck,
    PasswordCheckOptions, pump,
};
use crate::cancel::CancelToken;
use crate::detect::VolumeGroup;
use crate::error::{FormatError, classify_io};
use crate::multifile::{MultiFileReader, SeqHashReader};

/// 7z-Backend.
#[derive(Debug, Default, Clone, Copy)]
pub struct SevenZipBackend;

impl ArchiveBackend for SevenZipBackend {
    fn format(&self) -> ArchiveFormat {
        ArchiveFormat::SevenZip
    }

    fn open(
        &self,
        group: &VolumeGroup,
        password: Option<&str>,
    ) -> Result<Box<dyn OpenArchive>, FormatError> {
        Ok(Box::new(SzOpen::open(group, password)?))
    }
}

fn open_source(group: &VolumeGroup) -> Result<MultiFileReader, FormatError> {
    if let Some(&gap) = group.gaps().first() {
        return Err(FormatError::MissingVolume(group.volume_file_name(gap)));
    }
    MultiFileReader::open(&group.ordered_volumes())
}

fn io_of(e: &sevenz_rust2::Error) -> Option<&io::Error> {
    match e {
        sevenz_rust2::Error::Io(e, _)
        | sevenz_rust2::Error::FileOpen(e, _)
        | sevenz_rust2::Error::MaybeBadPassword(e) => Some(e),
        _ => None,
    }
}

fn map_sz(e: sevenz_rust2::Error) -> FormatError {
    use sevenz_rust2::Error as E;
    if let Some(f) = io_of(&e).and_then(classify_io) {
        return f;
    }
    match e {
        E::PasswordRequired => FormatError::PasswordRequired,
        E::MaybeBadPassword(_) => FormatError::WrongPassword,
        E::Io(e, _) | E::FileOpen(e, _) => FormatError::Io(e),
        E::UnsupportedCompressionMethod(m) => FormatError::Unsupported(format!("Methode {m}")),
        E::Unsupported(m) => FormatError::Unsupported(m.into_owned()),
        E::MaxMemLimited { .. } => FormatError::Unsupported(e.to_string()),
        other => FormatError::Corrupt(other.to_string()),
    }
}

fn is_link(e: &ArchiveEntry) -> bool {
    let a = e.windows_attributes;
    if !e.has_windows_attributes {
        return false;
    }
    // FILE_ATTRIBUTE_REPARSE_POINT oder Unix-Modus S_IFLNK (7-Zip-Erweiterung 0x8000).
    a & 0x400 != 0 || (a & 0x8000 != 0 && (a >> 16) & 0xF000 == 0xA000)
}

fn entries_of(archive: &Archive) -> Vec<Option<EntryInfo>> {
    archive
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            if f.is_anti_item {
                return None;
            }
            let kind = if f.is_directory {
                EntryKind::Dir
            } else if is_link(f) {
                EntryKind::Link
            } else {
                EntryKind::File
            };
            Some(EntryInfo {
                index: i,
                path: f.name.clone().into(),
                raw_name: None,
                kind,
                size: f.size,
                packed_size: (f.compressed_size > 0).then_some(f.compressed_size),
                crc32: (f.has_crc && kind == EntryKind::File).then_some(f.crc as u32),
                encrypted: archive.is_file_encrypted(i),
                mtime: f
                    .has_last_modified_date
                    .then(|| f.last_modified_date.into()),
            })
        })
        .collect()
}

fn thread_count() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get().min(4) as u32)
        .unwrap_or(1)
}

/// Index eines `ArchiveEntry` aus `archive.files` (die Decoder reichen
/// Referenzen in diesen Vektor durch).
fn index_of(archive: &Archive, e: &ArchiveEntry) -> Option<usize> {
    let base = archive.files.as_ptr() as usize;
    let p = e as *const ArchiveEntry as usize;
    let size = std::mem::size_of::<ArchiveEntry>();
    if p < base || size == 0 {
        return None;
    }
    let i = (p - base) / size;
    (i < archive.files.len() && std::ptr::eq(&archive.files[i], e)).then_some(i)
}

struct SzOpen {
    group: VolumeGroup,
    info: ArchiveInfo,
    password: Option<String>,
    /// Geparstes Archiv (bei verschlüsselten Headern erst mit Passwort).
    archive: Option<Archive>,
    entries: Vec<Option<EntryInfo>>,
}

enum Fail {
    Fatal(FormatError),
    Entry(EntryError),
}

fn classify_read_error(e: io::Error) -> Fail {
    if let Some(f) = classify_io(&e) {
        return Fail::Fatal(f);
    }
    let crc = e
        .get_ref()
        .and_then(|r| r.downcast_ref::<sevenz_rust2::Error>())
        .is_some_and(|x| matches!(x, sevenz_rust2::Error::ChecksumVerificationFailed));
    if crc {
        Fail::Entry(EntryError::Crc)
    } else {
        Fail::Entry(EntryError::Data(e.to_string()))
    }
}

impl SzOpen {
    fn open(group: &VolumeGroup, password: Option<&str>) -> Result<Self, FormatError> {
        let mut src = open_source(group)?;
        let (archive, headers_encrypted) = match Archive::read(&mut src, &Password::empty()) {
            Ok(a) => (Some(a), false),
            Err(sevenz_rust2::Error::PasswordRequired) => (None, true),
            Err(e) => return Err(map_sz(e)),
        };
        let entries = archive.as_ref().map(entries_of).unwrap_or_default();
        let info = ArchiveInfo {
            format: ArchiveFormat::SevenZip,
            volumes: group.volumes.len(),
            solid: archive.as_ref().is_some_and(|a| a.is_solid),
            headers_encrypted,
            has_encrypted_entries: headers_encrypted
                || entries.iter().flatten().any(|e| e.encrypted),
            recovery_record: None,
            locked: None,
            comment: None,
        };
        let mut s = Self {
            group: group.clone(),
            info,
            password: password.map(str::to_owned),
            archive,
            entries,
        };
        if s.info.headers_encrypted && s.password.is_some() {
            // Fehler (falsches Passwort) erst bei list/extract melden.
            let _ = s.ensure_parsed();
        }
        Ok(s)
    }

    fn sz_password(&self) -> Password {
        self.password
            .as_deref()
            .map(Password::from)
            .unwrap_or_else(Password::empty)
    }

    fn parse_with(&self, pw: &str) -> Result<Archive, FormatError> {
        let mut src = open_source(&self.group)?;
        Archive::read(&mut src, &Password::from(pw)).map_err(|e| match map_sz(e) {
            f @ (FormatError::MissingVolume(_) | FormatError::Io(_)) => f,
            _ => FormatError::WrongPassword,
        })
    }

    fn ensure_parsed(&mut self) -> Result<&Archive, FormatError> {
        if self.archive.is_none() {
            let pw = self.password.clone().ok_or(FormatError::PasswordRequired)?;
            let a = self.parse_with(&pw)?;
            self.entries = entries_of(&a);
            self.info.solid = a.is_solid;
            self.archive = Some(a);
        }
        Ok(self.archive.as_ref().expect("gerade geparst"))
    }
}

impl OpenArchive for SzOpen {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn set_password(&mut self, password: Option<&str>) {
        let changed = self.password.as_deref() != password;
        self.password = password.map(str::to_owned);
        if changed && self.info.headers_encrypted {
            self.archive = None;
            self.entries.clear();
        }
    }

    fn list(&mut self) -> Result<Vec<EntryInfo>, FormatError> {
        self.ensure_parsed()?;
        Ok(self.entries.iter().flatten().cloned().collect())
    }

    fn check_password(
        &mut self,
        password: &str,
        opts: &PasswordCheckOptions,
    ) -> Result<PasswordCheck, FormatError> {
        if self.info.headers_encrypted {
            return match self.parse_with(password) {
                Ok(_) => Ok(PasswordCheck::Correct),
                Err(FormatError::WrongPassword) => Ok(PasswordCheck::Wrong),
                Err(e) => Err(e),
            };
        }
        let archive = self.archive.as_ref().expect("unverschlüsselte Header");
        // Kandidaten: erster Eintrag mit Datenstrom je verschlüsseltem Block.
        let mut best: Option<(usize, usize)> = None; // (block, file)
        let mut seen = std::collections::HashSet::new();
        for (i, f) in archive.files.iter().enumerate() {
            if !f.has_stream || !archive.is_file_encrypted(i) {
                continue;
            }
            let Some(block) = archive.stream_map.file_block_index[i] else {
                continue;
            };
            if !seen.insert(block) {
                continue;
            }
            if best.is_none_or(|(_, b)| f.size < archive.files[b].size) {
                best = Some((block, i));
            }
        }
        let Some((block, file)) = best else {
            return Ok(PasswordCheck::NotEncrypted);
        };
        let target = &archive.files[file];
        let limit = opts.max_verify_bytes;
        let pw = Password::from(password);
        let mut src = open_source(&self.group)?;
        let mut outcome: Option<Result<PasswordCheck, FormatError>> = None;
        let dec = BlockDecoder::new(1, block, archive, &pw, &mut src);
        let res = dec.for_each_entries(&mut |e: &ArchiveEntry, r: &mut dyn Read| {
            if !std::ptr::eq(e, target) {
                return Ok(true); // vorangehende leere Einträge
            }
            let mut buf = vec![0u8; 64 * 1024];
            let mut limited = r.take(limit);
            outcome = Some(
                match pump(&mut limited, None, &CancelToken::new(), &mut buf) {
                    Ok(p) if p.bytes < target.size => Ok(PasswordCheck::Likely),
                    Ok(p) => Ok(match (target.has_crc, p.crc == target.crc as u32) {
                        (true, false) => PasswordCheck::Wrong,
                        (true, true) => PasswordCheck::Correct,
                        (false, _) => PasswordCheck::Likely,
                    }),
                    Err(e) => match classify_read_error(e) {
                        Fail::Fatal(f) => Err(f),
                        Fail::Entry(_) => Ok(PasswordCheck::Wrong),
                    },
                },
            );
            Ok(false)
        });
        match (outcome, res) {
            (Some(r), _) => r,
            (None, Err(e)) => match map_sz(e) {
                f @ (FormatError::MissingVolume(_)
                | FormatError::Io(_)
                | FormatError::Unsupported(_)) => Err(f),
                _ => Ok(PasswordCheck::Wrong),
            },
            (None, Ok(_)) => Err(FormatError::Corrupt("Eintrag nicht gefunden".into())),
        }
    }

    fn extract(
        &mut self,
        sink: &mut dyn ExtractSink,
        opts: &ExtractOptions,
        cancel: &CancelToken,
    ) -> Result<ExtractReport, FormatError> {
        self.ensure_parsed()?;
        let password = self.sz_password();
        let archive = self.archive.as_ref().expect("geparst");
        let entries = &self.entries;
        let mut reader = SeqHashReader::new(open_source(&self.group)?);
        let total = reader.get_ref().len();
        let mut report = ExtractReport::default();
        let mut done = vec![false; archive.files.len()];
        let mut buf = vec![0u8; COPY_BUF];
        let threads = thread_count();

        for block in 0..archive.blocks.len() {
            if cancel.is_cancelled() {
                return Err(FormatError::Cancelled);
            }
            let mut dec = BlockDecoder::new(threads, block, archive, &password, &mut reader);
            dec.set_thread_count(threads);
            let range: Vec<usize> = dec
                .entries()
                .iter()
                .filter_map(|e| index_of(archive, e))
                .collect();
            let mut cur: Option<usize> = None;
            let mut fail: Option<Fail> = None;
            let res = dec.for_each_entries(&mut |e: &ArchiveEntry, r: &mut dyn Read| {
                let Some(idx) = index_of(archive, e) else {
                    return Ok(true);
                };
                done[idx] = true;
                let Some(info) = &entries[idx] else {
                    return Ok(true); // Anti-Item
                };
                if cancel.is_cancelled() {
                    fail = Some(Fail::Fatal(FormatError::Cancelled));
                    return Err(sevenz_rust2::Error::Other("abgebrochen".into()));
                }
                let action = match sink.begin_entry(info) {
                    Ok(a) => a,
                    Err(f) => {
                        fail = Some(Fail::Fatal(f));
                        return Err(sevenz_rust2::Error::Other("Sink".into()));
                    }
                };
                if action == EntryAction::Skip || info.kind != EntryKind::File {
                    let o = EntryOutcome {
                        bytes: 0,
                        crc_ok: None,
                        error: None,
                    };
                    if let Err(f) = sink.end_entry(info, &o) {
                        fail = Some(Fail::Fatal(f));
                        return Err(sevenz_rust2::Error::Other("Sink".into()));
                    }
                    report.push(info, action == EntryAction::Skip, o);
                    return Ok(true);
                }
                cur = Some(idx);
                match pump(r, Some(&mut *sink), cancel, &mut buf) {
                    Ok(p) => {
                        let crc_ok = info.crc32.map(|c| c == p.crc);
                        let o = EntryOutcome {
                            bytes: p.bytes,
                            crc_ok,
                            error: (crc_ok == Some(false)).then_some(EntryError::Crc),
                        };
                        cur = None;
                        if let Err(f) = sink.end_entry(info, &o) {
                            fail = Some(Fail::Fatal(f));
                            return Err(sevenz_rust2::Error::Other("Sink".into()));
                        }
                        report.push(info, false, o);
                        Ok(true)
                    }
                    Err(e) => {
                        fail = Some(classify_read_error(e));
                        Err(sevenz_rust2::Error::Other("Eintrag fehlerhaft".into()))
                    }
                }
            });
            let Err(err) = res else { continue };
            // Fehler im Block: Ursache bestimmen.
            let fail = fail.unwrap_or_else(|| match map_sz(err) {
                f @ (FormatError::MissingVolume(_)
                | FormatError::Cancelled
                | FormatError::Sink(_)
                | FormatError::PasswordRequired) => Fail::Fatal(f),
                FormatError::WrongPassword => Fail::Entry(EntryError::WrongPassword),
                FormatError::Unsupported(m) => Fail::Entry(EntryError::Unsupported(m)),
                other => Fail::Entry(EntryError::Data(other.to_string())),
            });
            match fail {
                Fail::Fatal(f) => {
                    if let Some(idx) = cur
                        && let Some(info) = &entries[idx]
                    {
                        let o = EntryOutcome {
                            bytes: 0,
                            crc_ok: None,
                            error: Some(EntryError::Aborted(f.to_string())),
                        };
                        let _ = sink.end_entry(info, &o);
                    }
                    return Err(f);
                }
                Fail::Entry(err) => {
                    if let Some(idx) = cur
                        && let Some(info) = &entries[idx]
                    {
                        let o = EntryOutcome {
                            bytes: 0,
                            crc_ok: (err == EntryError::Crc).then_some(false),
                            error: Some(err.clone()),
                        };
                        sink.end_entry(info, &o)?;
                        report.push(info, false, o);
                    }
                    // Restliche Einträge des Blocks sind nicht mehr dekodierbar.
                    for &i in &range {
                        if done[i] {
                            continue;
                        }
                        done[i] = true;
                        if let Some(info) = &entries[i] {
                            report.push(
                                info,
                                false,
                                EntryOutcome {
                                    bytes: 0,
                                    crc_ok: None,
                                    error: Some(err.clone()),
                                },
                            );
                        }
                    }
                }
            }
        }
        // Einträge ohne Datenstrom außerhalb von Blöcken (Ordner, leere Dateien).
        for (i, info) in entries.iter().enumerate() {
            let Some(info) = info else { continue };
            if done[i] {
                continue;
            }
            let action = sink.begin_entry(info)?;
            let o = EntryOutcome {
                bytes: 0,
                crc_ok: None,
                error: None,
            };
            sink.end_entry(info, &o)?;
            report.push(info, action == EntryAction::Skip, o);
        }
        if let Some(max) = opts.archive_hash_max_extra {
            report.archive_blake3 = reader.finish(total, max).ok().and_then(|(_, h)| h);
        }
        Ok(report)
    }
}
