//! ZIP-Backend auf Basis des `zip`-Crates (Deflate, Deflate64, BZip2, LZMA,
//! XZ, Zstd, PPMd; ZipCrypto und WinZip-AES).
//!
//! Volumes: Einzeldatei, byteweise Splits (`x.zip.001`, verkettet über
//! [`MultiFileReader`]) und PKWARE-Spanning (`x.z01`… + `x.zip`, über
//! [`spanned::SpliceReader`] mit neu geschriebenem zentralem Verzeichnis).
//!
//! Passwortprüfung: Der `zip`-Crate prüft beim Öffnen eines Eintrags den
//! Prüfwert (ZipCrypto: 1 Byte, Trefferquote 1:256; AES: 2 Byte, 1:65536).
//! Passt er, wird der kleinste verschlüsselte Eintrag vollständig dekodiert
//! (CRC bzw. HMAC), sofern er unter `max_verify_bytes` liegt – sonst
//! [`PasswordCheck::Likely`].

pub(crate) mod eocd;
pub(crate) mod spanned;

use std::io::{self, Read, Seek};

use au_core::model::ArchiveFormat;
use zip::ZipArchive;
use zip::result::ZipError;

use crate::api::{
    ArchiveBackend, ArchiveInfo, COPY_BUF, EntryAction, EntryError, EntryInfo, EntryKind,
    EntryOutcome, ExtractOptions, ExtractReport, ExtractSink, OpenArchive, PasswordCheck,
    PasswordCheckOptions, civil_to_system, pump,
};
use crate::cancel::CancelToken;
use crate::detect::{VolumeGroup, VolumeScheme, ZIP_LAST_INDEX};
use crate::error::{FormatError, classify_io};
use crate::multifile::{MultiFileReader, SeqHashReader};

/// `Read + Seek + Send` als Trait-Objekt.
pub(crate) trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// ZIP-Backend.
#[derive(Debug, Default, Clone, Copy)]
pub struct ZipBackend;

impl ArchiveBackend for ZipBackend {
    fn format(&self) -> ArchiveFormat {
        ArchiveFormat::Zip
    }

    fn open(
        &self,
        group: &VolumeGroup,
        password: Option<&str>,
    ) -> Result<Box<dyn OpenArchive>, FormatError> {
        Ok(Box::new(ZipOpen::open(group, password)?))
    }
}

fn map_zip(e: ZipError) -> FormatError {
    match e {
        ZipError::Io(io) => FormatError::from(io),
        ZipError::InvalidPassword => FormatError::WrongPassword,
        ZipError::UnsupportedArchive(m) if m == ZipError::PASSWORD_REQUIRED => {
            FormatError::PasswordRequired
        }
        ZipError::UnsupportedArchive(m) => FormatError::Unsupported(m.to_string()),
        ZipError::CompressionMethodNotSupported(id) => {
            FormatError::Unsupported(format!("Kompressionsmethode {id}"))
        }
        other => FormatError::Corrupt(other.to_string()),
    }
}

struct ZipOpen {
    group: VolumeGroup,
    info: ArchiveInfo,
    password: Option<String>,
    entries: Vec<EntryInfo>,
}

/// Öffnet die Volumes eines ZIP-Sets als einen Strom.
pub(crate) fn open_source(group: &VolumeGroup) -> Result<(Box<dyn ReadSeek>, u64), FormatError> {
    if let Some(&gap) = group.gaps().first() {
        return Err(FormatError::MissingVolume(group.volume_file_name(gap)));
    }
    match group.scheme {
        VolumeScheme::ZipSpanned { .. } => {
            if !group.volumes.contains_key(&ZIP_LAST_INDEX) {
                return Err(FormatError::MissingVolume(
                    group.volume_file_name(ZIP_LAST_INDEX),
                ));
            }
            let paths = group.ordered_volumes();
            if paths.len() == 1 {
                let r = MultiFileReader::open(&paths)?;
                let len = r.len();
                Ok((Box::new(r), len))
            } else {
                let mut r = spanned::SpliceReader::open(&paths)?;
                let len = r.seek(io::SeekFrom::End(0))?;
                r.seek(io::SeekFrom::Start(0))?;
                Ok((Box::new(r), len))
            }
        }
        VolumeScheme::ZipSplit { .. } => {
            let r = MultiFileReader::open(&group.ordered_volumes())?;
            let len = r.len();
            Ok((Box::new(r), len))
        }
        _ => Err(FormatError::Unsupported("kein ZIP-Schema".into())),
    }
}

fn entry_info<R: Read + Seek>(za: &ZipArchive<R>, i: usize) -> Result<EntryInfo, FormatError> {
    let e = za.by_index_data(i).map_err(map_zip)?;
    let raw = e.name_raw().to_vec();
    let path = match e.name() {
        Ok(n) => n.into_owned(),
        Err(_) => String::from_utf8_lossy(&raw).into_owned(),
    };
    let kind = if e.is_dir() {
        EntryKind::Dir
    } else if e.is_symlink() {
        EntryKind::Link
    } else {
        EntryKind::File
    };
    let encrypted = e.encrypted();
    let crc = e.crc32();
    // WinZip AE-2 speichert CRC 0; dann prüft nur die HMAC.
    let crc32 = if kind != EntryKind::File || (encrypted && crc == 0 && e.size() > 0) {
        None
    } else {
        Some(crc)
    };
    let mtime = e.last_modified().and_then(|d| {
        civil_to_system(
            i64::from(d.year()),
            u32::from(d.month()),
            u32::from(d.day()),
            u32::from(d.hour()),
            u32::from(d.minute()),
            u32::from(d.second()),
        )
    });
    Ok(EntryInfo {
        index: i,
        path: path.into(),
        raw_name: Some(raw),
        kind,
        size: e.size(),
        packed_size: Some(e.compressed_size()),
        crc32,
        encrypted,
        mtime,
    })
}

impl ZipOpen {
    fn open(group: &VolumeGroup, password: Option<&str>) -> Result<Self, FormatError> {
        let (src, _) = open_source(group)?;
        let za = ZipArchive::new(src).map_err(map_zip)?;
        let entries = (0..za.len())
            .map(|i| entry_info(&za, i))
            .collect::<Result<Vec<_>, _>>()?;
        let comment =
            (!za.comment().is_empty()).then(|| String::from_utf8_lossy(za.comment()).into_owned());
        let info = ArchiveInfo {
            format: ArchiveFormat::Zip,
            volumes: group.volumes.len(),
            solid: false,
            headers_encrypted: false,
            has_encrypted_entries: entries.iter().any(|e| e.encrypted),
            recovery_record: None,
            locked: None,
            comment,
        };
        Ok(Self {
            group: group.clone(),
            info,
            password: password.map(str::to_owned),
            entries,
        })
    }
}

/// Wertet einen Lese-/Dekodierfehler mitten im Eintrag aus: fatal
/// (Abbruch, Sink, Volume) oder Eintragsfehler.
fn entry_error(e: io::Error) -> Result<EntryError, FormatError> {
    match classify_io(&e) {
        Some(FormatError::MissingVolume(v)) => Err(FormatError::MissingVolume(v)),
        Some(f) => Err(f),
        None => {
            let msg = e.to_string();
            if msg.to_ascii_lowercase().contains("checksum") {
                Ok(EntryError::Crc)
            } else {
                Ok(EntryError::Data(msg))
            }
        }
    }
}

impl OpenArchive for ZipOpen {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn set_password(&mut self, password: Option<&str>) {
        self.password = password.map(str::to_owned);
    }

    fn list(&mut self) -> Result<Vec<EntryInfo>, FormatError> {
        Ok(self.entries.clone())
    }

    fn check_password(
        &mut self,
        password: &str,
        opts: &PasswordCheckOptions,
    ) -> Result<PasswordCheck, FormatError> {
        let Some(target) = self
            .entries
            .iter()
            .filter(|e| e.encrypted && e.kind == EntryKind::File)
            .min_by_key(|e| e.size)
        else {
            return Ok(PasswordCheck::NotEncrypted);
        };
        let (src, _) = open_source(&self.group)?;
        let mut za = ZipArchive::new(src).map_err(map_zip)?;
        let mut file = match za.by_index_decrypt(target.index, password.as_bytes()) {
            Ok(f) => f,
            Err(ZipError::InvalidPassword) => return Ok(PasswordCheck::Wrong),
            Err(e) => return Err(map_zip(e)),
        };
        if target.size > opts.max_verify_bytes {
            return Ok(PasswordCheck::Likely);
        }
        let mut buf = vec![0u8; 64 * 1024];
        match pump(&mut file, None, &CancelToken::new(), &mut buf) {
            Ok(p) => Ok(match target.crc32 {
                Some(c) if c != p.crc => PasswordCheck::Wrong,
                _ => PasswordCheck::Correct,
            }),
            Err(e) => match entry_error(e) {
                Ok(_) => Ok(PasswordCheck::Wrong),
                Err(f) => Err(f),
            },
        }
    }

    fn extract(
        &mut self,
        sink: &mut dyn ExtractSink,
        opts: &ExtractOptions,
        cancel: &CancelToken,
    ) -> Result<ExtractReport, FormatError> {
        let (src, total) = open_source(&self.group)?;
        let mut za = ZipArchive::new(SeqHashReader::new(src)).map_err(map_zip)?;
        let mut report = ExtractReport::default();
        let mut buf = vec![0u8; COPY_BUF];
        for entry in &self.entries {
            if cancel.is_cancelled() {
                return Err(FormatError::Cancelled);
            }
            let action = sink.begin_entry(entry)?;
            if action == EntryAction::Skip || entry.kind != EntryKind::File {
                let outcome = EntryOutcome {
                    bytes: 0,
                    crc_ok: None,
                    error: None,
                };
                sink.end_entry(entry, &outcome)?;
                report.push(entry, action == EntryAction::Skip, outcome);
                continue;
            }
            let opened = match (&self.password, entry.encrypted) {
                (None, true) => Err(ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED)),
                (Some(pw), true) => za.by_index_decrypt(entry.index, pw.as_bytes()),
                (_, false) => za.by_index(entry.index),
            };
            let result: Result<EntryOutcome, FormatError> = match opened {
                Ok(mut file) => match pump(&mut file, Some(&mut *sink), cancel, &mut buf) {
                    Ok(p) => {
                        let crc_ok = entry.crc32.map(|c| c == p.crc);
                        Ok(EntryOutcome {
                            bytes: p.bytes,
                            crc_ok,
                            error: (crc_ok == Some(false)).then_some(EntryError::Crc),
                        })
                    }
                    Err(e) => entry_error(e).map(|err| EntryOutcome {
                        bytes: 0,
                        crc_ok: (err == EntryError::Crc).then_some(false),
                        error: Some(err),
                    }),
                },
                Err(ZipError::InvalidPassword) => Ok(EntryOutcome {
                    bytes: 0,
                    crc_ok: None,
                    error: Some(EntryError::WrongPassword),
                }),
                Err(e) => match map_zip(e) {
                    f @ (FormatError::MissingVolume(_)
                    | FormatError::Cancelled
                    | FormatError::Sink(_)
                    | FormatError::PasswordRequired) => Err(f),
                    FormatError::Unsupported(m) => Ok(EntryOutcome {
                        bytes: 0,
                        crc_ok: None,
                        error: Some(EntryError::Unsupported(m)),
                    }),
                    other => Ok(EntryOutcome {
                        bytes: 0,
                        crc_ok: None,
                        error: Some(EntryError::Data(other.to_string())),
                    }),
                },
            };
            match result {
                Ok(outcome) => {
                    sink.end_entry(entry, &outcome)?;
                    report.push(entry, false, outcome);
                }
                Err(fatal) => {
                    let outcome = EntryOutcome {
                        bytes: 0,
                        crc_ok: None,
                        error: Some(EntryError::Aborted(fatal.to_string())),
                    };
                    let _ = sink.end_entry(entry, &outcome);
                    return Err(fatal);
                }
            }
        }
        // Bei PKWARE-Spanning lesen wir ein umgeschriebenes Verzeichnis –
        // der Hash entspräche nicht den Dateibytes.
        let spanned = matches!(self.group.scheme, VolumeScheme::ZipSpanned { .. })
            && self.group.volumes.len() > 1;
        if let (Some(max), false) = (opts.archive_hash_max_extra, spanned) {
            let reader = za.into_inner();
            report.archive_blake3 = reader.finish(total, max).ok().and_then(|(_, h)| h);
        }
        Ok(report)
    }
}
