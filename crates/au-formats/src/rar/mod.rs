//! RAR-Backend (RAR 1.5–7, inkl. RAR5) über den offiziellen UnRAR-Quellcode.
//!
//! * Entpacken: `RARProcessFileW(RAR_TEST)` – UnRAR schreibt nichts auf die
//!   Platte, die Daten kommen über `UCM_PROCESSDATA` in den [`ExtractSink`]
//!   (Hashing im Datenstrom). UnRAR prüft CRC32/BLAKE2 selbst; bei nicht
//!   geteilten Dateien mit CRC32 rechnen wir zusätzlich nach.
//! * Volumes: UnRAR öffnet Folge-Volumes selbst (beide Namensschemata).
//!   Fehlt eins, meldet der Callback den Namen → [`FormatError::MissingVolume`].
//! * Passwort: über `UCM_NEEDPASSWORDW` (Unicode). Prüfung:
//!   verschlüsselte Header → Öffnen + erster Header (RAR5: 64-Bit-Prüfwert,
//!   RAR4: Header-CRC); sonst RAR5 → Prüfwert der Datei (UnRAR meldet
//!   `ERAR_BAD_PASSWORD` vor dem Dekodieren), RAR4 → kleinsten
//!   verschlüsselten Eintrag dekodieren und CRC prüfen.
//! * Archiv-BLAKE3: nicht verfügbar (UnRAR liest die Dateien selbst; ein
//!   zusätzlicher Lesedurchlauf ist unerwünscht) – Fingerprint genügt.

mod ffi;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use au_core::model::ArchiveFormat;

use crate::api::{
    ArchiveBackend, ArchiveInfo, EntryAction, EntryError, EntryInfo, EntryKind, EntryOutcome,
    ExtractOptions, ExtractReport, ExtractSink, OpenArchive, PasswordCheck, PasswordCheckOptions,
};
use crate::cancel::CancelToken;
use crate::detect::VolumeGroup;
use crate::error::{CancelledIo, FormatError, SinkIo, classify_io};
use ffi::{Code, Handle, Header, Mode, Op, OpenFailure};
use unrar_ng_sys as sys;

pub(crate) use ffi::dll_version;

/// RAR-Backend.
#[derive(Debug, Default, Clone, Copy)]
pub struct RarBackend;

impl ArchiveBackend for RarBackend {
    fn format(&self) -> ArchiveFormat {
        ArchiveFormat::Rar
    }

    fn open(
        &self,
        group: &VolumeGroup,
        password: Option<&str>,
    ) -> Result<Box<dyn OpenArchive>, FormatError> {
        Ok(Box::new(RarOpen::open(group, password)?))
    }
}

fn rar_err(code: Code) -> FormatError {
    match code.0 {
        sys::ERAR_MISSING_PASSWORD => FormatError::PasswordRequired,
        sys::ERAR_BAD_PASSWORD => FormatError::WrongPassword,
        sys::ERAR_BAD_ARCHIVE | sys::ERAR_UNKNOWN_FORMAT | sys::ERAR_BAD_DATA => {
            FormatError::Corrupt(code.message().into())
        }
        sys::ERAR_LARGE_DICT => FormatError::Unsupported(code.message().into()),
        c => FormatError::Rar {
            code: c,
            message: code.message(),
        },
    }
}

/// Übersetzt einen Fehler unter Berücksichtigung des Callback-Zustands.
fn fatal_of(code: Code, missing: Option<&OsString>) -> FormatError {
    if let Some(v) = missing {
        return FormatError::MissingVolume(v.clone());
    }
    rar_err(code)
}

fn open_failure(f: OpenFailure) -> FormatError {
    fatal_of(f.code, f.state.missing_volume.as_ref())
}

/// Zusatzinfos je Eintrag (nicht in [`EntryInfo`]).
#[derive(Debug, Clone)]
struct Meta {
    rar5: bool,
}

fn entry_of(index: usize, h: &Header) -> EntryInfo {
    let kind = if h.redir_type != 0 {
        EntryKind::Link
    } else if h.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    // Bei über Volumes geteilten Dateien enthält der erste Header nur die
    // CRC des Teilstücks; RAR5 kann BLAKE2 statt CRC32 verwenden.
    let crc32 = (kind == EntryKind::File && !h.split_after() && h.hash_type == sys::RAR_HASH_CRC32)
        .then_some(h.crc);
    EntryInfo {
        index,
        path: h.name.clone(),
        raw_name: None,
        kind,
        size: h.unp_size,
        packed_size: Some(h.pack_size),
        crc32,
        encrypted: h.encrypted(),
        mtime: filetime_to_system(h.mtime_ft),
    }
}

/// Windows-FILETIME (100 ns seit 1601) nach `SystemTime`.
pub(crate) fn filetime_to_system(ft: u64) -> Option<std::time::SystemTime> {
    use std::time::{Duration, SystemTime};
    if ft == 0 {
        return None;
    }
    const UNIX_EPOCH_FT: u64 = 116_444_736_000_000_000;
    let frac = Duration::from_nanos((ft % 10_000_000) * 100);
    if ft >= UNIX_EPOCH_FT {
        SystemTime::UNIX_EPOCH
            .checked_add(Duration::from_secs((ft - UNIX_EPOCH_FT) / 10_000_000))?
            .checked_add(frac)
    } else {
        SystemTime::UNIX_EPOCH
            .checked_sub(Duration::from_secs(
                (UNIX_EPOCH_FT - ft).div_ceil(10_000_000),
            ))?
            .checked_add(frac)
    }
}

struct RarOpen {
    primary: PathBuf,
    info: ArchiveInfo,
    password: Option<String>,
    listing: Option<Listing>,
}

/// Inhaltsverzeichnis; bei fehlendem Folge-Volume unvollständig.
#[derive(Debug, Clone)]
struct Listing {
    entries: Vec<EntryInfo>,
    meta: Vec<Meta>,
    /// Name des fehlenden Volumes, an dem das Lesen endete.
    missing: Option<OsString>,
}

/// Liest alle Header (List-Modus). Ein fehlendes Folge-Volume beendet das
/// Lesen ohne Fehler (siehe [`Listing::missing`]).
fn read_listing(path: &Path, password: Option<&str>) -> Result<Listing, FormatError> {
    let mut h = Handle::open(path, Mode::List, password, false).map_err(open_failure)?;
    let mut entries = Vec::new();
    let mut meta = Vec::new();
    let mut missing = None;
    loop {
        let hdr = match h.read_header() {
            Ok(Some(x)) => x,
            Ok(None) => break,
            Err(c) => match h.state().missing_volume.clone() {
                Some(v) => {
                    missing = Some(v);
                    break;
                }
                None => return Err(rar_err(c)),
            },
        };
        entries.push(entry_of(entries.len(), &hdr));
        meta.push(Meta {
            rar5: hdr.unp_ver >= 50 || hdr.hash_type == sys::RAR_HASH_BLAKE2,
        });
        if let Err(c) = h.process(Op::Skip, None) {
            match h.state().missing_volume.clone() {
                Some(v) => {
                    missing = Some(v);
                    break;
                }
                None => return Err(rar_err(c)),
            }
        }
    }
    Ok(Listing {
        entries,
        meta,
        missing,
    })
}

impl RarOpen {
    fn open(group: &VolumeGroup, password: Option<&str>) -> Result<Self, FormatError> {
        let primary = group
            .volumes
            .get(&0)
            .cloned()
            .ok_or_else(|| FormatError::MissingVolume(group.volume_file_name(0)))?;
        let mut info = ArchiveInfo {
            format: ArchiveFormat::Rar,
            volumes: group.volumes.len(),
            solid: false,
            headers_encrypted: false,
            has_encrypted_entries: false,
            recovery_record: None,
            locked: None,
            comment: None,
        };
        match Handle::open(&primary, Mode::List, None, false) {
            Ok(h) => {
                info.solid = h.flags.solid();
                info.headers_encrypted = h.flags.enc_headers();
                info.recovery_record = Some(h.flags.recovery());
                info.locked = Some(h.flags.locked());
                info.comment = h.comment.clone();
            }
            Err(f) if f.code.0 == sys::ERAR_MISSING_PASSWORD => {
                info.headers_encrypted = true;
                info.has_encrypted_entries = true;
            }
            Err(f) => return Err(open_failure(f)),
        }
        let mut s = Self {
            primary,
            info,
            password: password.map(str::to_owned),
            listing: None,
        };
        if !s.info.headers_encrypted {
            let l = read_listing(&s.primary, None)?;
            s.info.has_encrypted_entries = l.entries.iter().any(|e| e.encrypted);
            s.listing = Some(l);
        } else if s.password.is_some() {
            let _ = s.ensure_listing();
        }
        Ok(s)
    }

    fn ensure_listing(&mut self) -> Result<&Listing, FormatError> {
        if self.listing.is_none() {
            let pw = self.password.clone().ok_or(FormatError::PasswordRequired)?;
            let l = read_listing(&self.primary, Some(&pw)).map_err(|e| match e {
                FormatError::Corrupt(_) | FormatError::PasswordRequired => {
                    FormatError::WrongPassword
                }
                other => other,
            })?;
            // Flags erst mit Passwort lesbar.
            if let Ok(h) = Handle::open(&self.primary, Mode::List, Some(&pw), false) {
                self.info.solid = h.flags.solid();
                self.info.recovery_record = Some(h.flags.recovery());
                self.info.locked = Some(h.flags.locked());
                self.info.comment = h.comment.clone();
            }
            self.listing = Some(l);
        }
        Ok(self.listing.as_ref().expect("gerade gelesen"))
    }

    fn check_headers(&self, pw: &str) -> Result<PasswordCheck, FormatError> {
        let mut h = match Handle::open(&self.primary, Mode::List, Some(pw), false) {
            Ok(h) => h,
            Err(f) => {
                return match open_failure(f) {
                    e @ (FormatError::MissingVolume(_) | FormatError::Io(_)) => Err(e),
                    e @ FormatError::Rar {
                        code: sys::ERAR_EOPEN,
                        ..
                    } => Err(e),
                    _ => Ok(PasswordCheck::Wrong),
                };
            }
        };
        match h.read_header() {
            Ok(_) => Ok(PasswordCheck::Correct),
            Err(c) if h.state().missing_volume.is_some() => {
                Err(fatal_of(c, h.state().missing_volume.as_ref()))
            }
            Err(_) => Ok(PasswordCheck::Wrong),
        }
    }
}

/// Probe: Folgt auf das Volume `path` ein weiteres? Öffnet das Volume im
/// List-Modus und bricht beim ersten Volume-Wechsel ab.
pub(crate) enum TailProbe {
    /// Letztes Volume (Archivende ohne Folge-Volume).
    Last,
    /// Weiteres Volume erwartet (Dateiname).
    Next(OsString),
    /// Nicht feststellbar (verschlüsselte Header ohne Passwort, Fehler).
    Unknown,
}

pub(crate) fn probe_tail(path: &Path, password: Option<&str>) -> TailProbe {
    let mut h = match Handle::open(path, Mode::List, password, true) {
        Ok(h) => h,
        Err(_) => return TailProbe::Unknown,
    };
    if !h.flags.volume() {
        return TailProbe::Last;
    }
    loop {
        match h.read_header() {
            Ok(Some(_)) => {}
            Ok(None) => return TailProbe::Last,
            Err(_) => break,
        }
        if h.process(Op::Skip, None).is_err() {
            break;
        }
    }
    let st = h.state();
    match st.next_volume.clone().or_else(|| st.missing_volume.clone()) {
        Some(n) => TailProbe::Next(n),
        None => TailProbe::Unknown,
    }
}

impl OpenArchive for RarOpen {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn set_password(&mut self, password: Option<&str>) {
        let changed = self.password.as_deref() != password;
        self.password = password.map(str::to_owned);
        if changed && self.info.headers_encrypted {
            self.listing = None;
        }
    }

    fn list(&mut self) -> Result<Vec<EntryInfo>, FormatError> {
        let l = self.ensure_listing()?;
        match &l.missing {
            Some(v) => Err(FormatError::MissingVolume(v.clone())),
            None => Ok(l.entries.clone()),
        }
    }

    fn check_password(
        &mut self,
        password: &str,
        opts: &PasswordCheckOptions,
    ) -> Result<PasswordCheck, FormatError> {
        if self.info.headers_encrypted {
            return self.check_headers(password);
        }
        let listing = self.listing.as_ref().expect("Listing ohne Header-Passwort");
        let (entries, meta) = (&listing.entries, &listing.meta);
        let candidates = entries
            .iter()
            .filter(|e| e.encrypted && e.kind == EntryKind::File);
        let target = if self.info.solid {
            candidates.min_by_key(|e| e.index)
        } else {
            candidates.min_by_key(|e| e.size)
        };
        let Some(target) = target else {
            return Ok(PasswordCheck::NotEncrypted);
        };
        let rar5 = meta[target.index].rar5;
        let full = target.size <= opts.max_verify_bytes;
        let mut h = Handle::open(&self.primary, Mode::Extract, Some(password), false)
            .map_err(open_failure)?;
        let mut idx = 0usize;
        loop {
            match h.read_header() {
                Ok(Some(_)) => {}
                Ok(None) => return Err(FormatError::Corrupt("Eintrag nicht gefunden".into())),
                Err(c) => return Err(fatal_of(c, h.state().missing_volume.as_ref())),
            }
            if idx != target.index {
                if let Err(c) = h.process(Op::Skip, None) {
                    let missing = h.state().missing_volume.clone();
                    return match (missing, c.0) {
                        (Some(v), _) => Err(FormatError::MissingVolume(v)),
                        (None, sys::ERAR_BAD_PASSWORD | sys::ERAR_BAD_DATA) => {
                            Ok(PasswordCheck::Wrong)
                        }
                        (None, _) => Err(rar_err(c)),
                    };
                }
                idx += 1;
                continue;
            }
            // Zielbeitrag: RAR5 bricht nach dem ersten Datenblock ab, wenn der
            // Eintrag zu groß für die volle Prüfung ist (Prüfwert genügt).
            let limit = if full {
                u64::MAX
            } else {
                opts.max_verify_bytes
            };
            let mut seen = 0u64;
            let mut on_data = |d: &[u8]| -> std::io::Result<()> {
                seen += d.len() as u64;
                if !full && (rar5 || seen >= limit) {
                    return Err(std::io::Error::other(CancelledIo));
                }
                Ok(())
            };
            let r = h.process(Op::Test, Some(&mut on_data));
            let aborted_by_us = h.take_data_error().is_some();
            if let Some(v) = h.state().missing_volume.clone() {
                return Err(FormatError::MissingVolume(v));
            }
            return Ok(match r {
                Ok(()) => PasswordCheck::Correct,
                Err(_) if aborted_by_us && rar5 => PasswordCheck::Correct,
                Err(_) if aborted_by_us => PasswordCheck::Likely,
                Err(c) if c.0 == sys::ERAR_BAD_PASSWORD || c.0 == sys::ERAR_BAD_DATA => {
                    PasswordCheck::Wrong
                }
                Err(c) if c.0 == sys::ERAR_MISSING_PASSWORD => PasswordCheck::Wrong,
                Err(c) => return Err(rar_err(c)),
            });
        }
    }

    fn extract(
        &mut self,
        sink: &mut dyn ExtractSink,
        _opts: &ExtractOptions,
        cancel: &CancelToken,
    ) -> Result<ExtractReport, FormatError> {
        if self.info.headers_encrypted {
            self.ensure_listing()?;
        }
        let pw = self.password.clone();
        let mut h = Handle::open(&self.primary, Mode::Extract, pw.as_deref(), false)
            .map_err(open_failure)?;
        let mut report = ExtractReport::default();
        let mut index = 0usize;
        loop {
            if cancel.is_cancelled() {
                return Err(FormatError::Cancelled);
            }
            let hdr = match h.read_header() {
                Ok(Some(x)) => x,
                Ok(None) => break,
                Err(c) => return Err(fatal_of(c, h.state().missing_volume.as_ref())),
            };
            let info = entry_of(index, &hdr);
            index += 1;
            let action = sink.begin_entry(&info)?;
            if action == EntryAction::Skip || info.kind != EntryKind::File {
                let r = h.process(Op::Skip, None);
                let outcome = EntryOutcome {
                    bytes: 0,
                    crc_ok: None,
                    error: None,
                };
                if r.is_err()
                    && let Some(v) = h.state().missing_volume.clone()
                {
                    let _ = sink.end_entry(&info, &outcome);
                    return Err(FormatError::MissingVolume(v));
                }
                sink.end_entry(&info, &outcome)?;
                report.push(&info, action == EntryAction::Skip, outcome);
                continue;
            }
            let mut crc = crc32fast::Hasher::new();
            let mut bytes = 0u64;
            let r = {
                let mut on_data = |d: &[u8]| -> std::io::Result<()> {
                    if cancel.is_cancelled() {
                        return Err(std::io::Error::other(CancelledIo));
                    }
                    crc.update(d);
                    bytes += d.len() as u64;
                    sink.write(d).map_err(|e| std::io::Error::other(SinkIo(e)))
                };
                h.process(Op::Test, Some(&mut on_data))
            };
            let fatal: Option<FormatError> = if let Some(e) = h.take_data_error() {
                Some(classify_io(&e).unwrap_or(FormatError::Io(e)))
            } else if let Some(v) = h.state().missing_volume.clone() {
                Some(FormatError::MissingVolume(v))
            } else {
                match r {
                    Err(c) if c.0 == sys::ERAR_MISSING_PASSWORD => {
                        Some(FormatError::PasswordRequired)
                    }
                    _ => None,
                }
            };
            if let Some(f) = fatal {
                let o = EntryOutcome {
                    bytes,
                    crc_ok: None,
                    error: Some(EntryError::Aborted(f.to_string())),
                };
                let _ = sink.end_entry(&info, &o);
                return Err(f);
            }
            let computed = crc.finalize();
            let outcome = match r {
                Ok(()) => {
                    let ok = info.crc32.is_none_or(|c| c == computed);
                    EntryOutcome {
                        bytes,
                        crc_ok: Some(ok),
                        error: (!ok).then_some(EntryError::Crc),
                    }
                }
                Err(c) => {
                    let (crc_ok, error) = match c.0 {
                        sys::ERAR_BAD_DATA => (Some(false), EntryError::Crc),
                        sys::ERAR_BAD_PASSWORD => (None, EntryError::WrongPassword),
                        sys::ERAR_LARGE_DICT | sys::ERAR_UNKNOWN_FORMAT => {
                            (None, EntryError::Unsupported(c.message().into()))
                        }
                        _ => (None, EntryError::Data(c.message().into())),
                    };
                    EntryOutcome {
                        bytes,
                        crc_ok,
                        error: Some(error),
                    }
                }
            };
            sink.end_entry(&info, &outcome)?;
            report.push(&info, false, outcome);
        }
        Ok(report)
    }
}

/// Stellt fehlende bzw. beschädigte Volumes eines RAR-Sets aus seinen
/// Recovery-Volumes (`*.rev`, RAR3 und RAR5) wieder her.
///
/// `path` ist ein vorhandenes Volume oder eine `.rev`-Datei des Sets.
/// Beschädigte Volumes benennt UnRAR dabei in `<name>.bad` um. Liefert
/// `Ok(true)`, wenn etwas wiederhergestellt wurde, `Ok(false)`, wenn nichts
/// fehlt oder die Recovery-Volumes nicht reichen. Kein Fortschritt und kein
/// Abbruch (UnRAR bietet dafür keine Schnittstelle).
pub fn restore_from_rev(path: &Path, threads: usize) -> Result<bool, FormatError> {
    let ext = au_core::paths::to_extended_length(path);
    match ffi::recvol_restore(&ext, threads).map_err(FormatError::Io)? {
        ffi::RecVolResult::Restored => Ok(true),
        ffi::RecVolResult::NotRestored => Ok(false),
        ffi::RecVolResult::Error(code) => Err(FormatError::Corrupt(format!(
            "Wiederherstellung aus .rev fehlgeschlagen (UnRAR-Code {code})"
        ))),
    }
}
