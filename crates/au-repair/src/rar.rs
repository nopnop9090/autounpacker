//! RAR: Recovery-Volumes (`*.rev`) und Recovery-Record.
//!
//! * `.rev`: [`RevInfo::discover`] ordnet die Dateien einem Set zu und
//!   liest bei RAR5 den Kopf (Anzahl Daten-/Recovery-Volumes, Größen);
//!   [`restore_rev`] stellt über den UnRAR-Code wieder her.
//! * Recovery-Record: UnRAR kann damit nicht reparieren (nur WinRAR bzw.
//!   `rar`). [`find_rar_exe`] sucht das Programm, [`repair_record`] ruft
//!   `rar r` je Volume auf und tauscht reparierte Volumes ein.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use au_core::paths::to_extended_length;
use au_formats::detect::VolumeGroup;

use crate::backup::{move_to_backup, settle_backup};
use crate::{RepairControl, RepairError, RepairOptions, RepairPhase, RepairProgress, Result};

const REV5_SIGN: &[u8; 8] = b"Rar!\x1aRev";

/// Ist `name` ein RAR-Recovery-Volume (`.rev`)?
pub fn is_rev_name(name: &OsStr) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rev"))
}

/// Kopf eines RAR5-Recovery-Volumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rev5Header {
    /// Anzahl der Daten-Volumes (`.rar`).
    pub data_count: u16,
    /// Anzahl der Recovery-Volumes insgesamt.
    pub rec_count: u16,
    /// Nummer dieses Recovery-Volumes.
    pub rec_num: u16,
    /// Größen der Daten-Volumes.
    pub volume_sizes: Vec<u64>,
}

/// Liest den RAR5-REV-Kopf (inkl. CRC-Prüfung); `None` bei RAR3 bzw.
/// beschädigtem Kopf.
pub fn read_rev5_header(path: &Path) -> io::Result<Option<Rev5Header>> {
    let mut f = File::open(to_extended_length(path))?;
    let mut head = [0u8; 16];
    if f.read(&mut head)? < 16 || &head[..8] != REV5_SIGN {
        return Ok(None);
    }
    let crc = u32::from_le_bytes(head[8..12].try_into().unwrap_or_default());
    let size = u32::from_le_bytes(head[12..16].try_into().unwrap_or_default()) as usize;
    if !(6..=0x10_0000).contains(&size) {
        return Ok(None);
    }
    let mut body = vec![0u8; size];
    f.read_exact(&mut body)?;
    let mut h = crc32fast::Hasher::new();
    h.update(&head[12..16]);
    h.update(&body);
    if h.finalize() != crc || body[0] != 1 || body.len() < 11 {
        return Ok(None);
    }
    let u16_at = |o: usize| u16::from_le_bytes([body[o], body[o + 1]]);
    let data_count = u16_at(1);
    let rec_count = u16_at(3);
    let rec_num = u16_at(5);
    let mut volume_sizes = Vec::new();
    let mut o = 11;
    for _ in 0..data_count {
        if o + 12 > body.len() {
            return Ok(None);
        }
        volume_sizes.push(u64::from_le_bytes(
            body[o..o + 8].try_into().unwrap_or_default(),
        ));
        o += 12;
    }
    Ok(Some(Rev5Header {
        data_count,
        rec_count,
        rec_num,
        volume_sizes,
    }))
}

/// Recovery-Volumes eines RAR-Sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevInfo {
    /// Zugeordnete `.rev`-Dateien, sortiert.
    pub files: Vec<PathBuf>,
    /// Anzahl Daten-Volumes laut RAR5-Kopf.
    pub data_count: Option<u16>,
    /// Verschiedene, lesbare Recovery-Volumes (RAR5: über die Nummer im
    /// Kopf; RAR3: Anzahl Dateien).
    pub usable: u32,
}

fn lower(s: &OsStr) -> String {
    s.to_string_lossy().to_lowercase()
}

impl RevInfo {
    /// Ordnet `.rev`-Dateien der Gruppe zu: gleicher Ordner, Name beginnt
    /// mit dem Namensstamm des Sets (`x.part1.rev`, `x.rev`, `x_1_3.rev`).
    pub fn discover(group: &VolumeGroup, rev_files: &[PathBuf]) -> Option<RevInfo> {
        if group.format != au_core::model::ArchiveFormat::Rar {
            return None;
        }
        let base = lower(&group.base_name);
        let mut files: Vec<PathBuf> = rev_files
            .iter()
            .filter(|p| p.parent() == Some(group.dir.as_path()))
            .filter(|p| {
                p.file_name().is_some_and(|n| {
                    let n = lower(n);
                    is_rev_name(OsStr::new(&n))
                        && n.strip_prefix(&base)
                            .is_some_and(|r| r.starts_with('.') || r.starts_with('_'))
                })
            })
            .cloned()
            .collect();
        if files.is_empty() {
            return None;
        }
        files.sort();
        let mut data_count = None;
        let mut nums = std::collections::BTreeSet::new();
        let mut rar3 = 0u32;
        for f in &files {
            match read_rev5_header(f) {
                Ok(Some(h)) => {
                    data_count.get_or_insert(h.data_count);
                    nums.insert(h.rec_num);
                }
                Ok(None) => rar3 += 1,
                Err(_) => {}
            }
        }
        let usable = u32::try_from(nums.len()).unwrap_or(u32::MAX) + rar3;
        Some(RevInfo {
            files,
            data_count,
            usable,
        })
    }

    /// Fehlende Daten-Volumes laut RAR5-Kopf (über die Nummerierung der
    /// Gruppe; berücksichtigt auch fehlende letzte Volumes).
    pub fn missing_indices(&self, group: &VolumeGroup) -> Vec<u32> {
        let max = match self.data_count {
            Some(n) => u32::from(n),
            None => group.max_numbered_index().map_or(0, |m| m + 1),
        };
        (0..max)
            .filter(|i| !group.volumes.contains_key(i))
            .collect()
    }
}

/// Ergebnis von [`restore_rev`] bzw. [`repair_record`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RarRepairReport {
    /// Wiederhergestellte bzw. reparierte Volumes.
    pub repaired: Vec<PathBuf>,
    /// Sicherungen der beschädigten Originale.
    pub backups: Vec<PathBuf>,
    /// Dauer.
    pub duration: Duration,
}

/// Stellt fehlende bzw. beschädigte Volumes aus den `.rev`-Dateien wieder
/// her. Beschädigte Volumes (UnRAR: `<name>.bad`) werden zu `<name>.bak`.
pub fn restore_rev(
    group: &VolumeGroup,
    rev: &RevInfo,
    opts: &RepairOptions,
    ctl: Arc<dyn RepairControl>,
) -> Result<RarRepairReport> {
    let t = Instant::now();
    if !ctl.wait_if_paused() {
        return Err(RepairError::Cancelled);
    }
    ctl.progress(RepairProgress {
        phase: RepairPhase::RarRestore,
        done: 0,
        total: None,
    });
    let start = group
        .first_volume()
        .map(Path::to_path_buf)
        .or_else(|| rev.files.first().cloned())
        .ok_or_else(|| RepairError::NotAvailable("kein Volume und kein .rev".into()))?;
    let names: Vec<PathBuf> = (0..rev
        .data_count
        .map(u32::from)
        .unwrap_or_else(|| group.max_numbered_index().map_or(1, |m| m + 1)))
        .map(|i| group.volume_path(i))
        .collect();
    let existed: Vec<bool> = names.iter().map(|p| p.exists()).collect();
    let ok = au_formats::rar_restore_from_rev(&start, opts.threads)
        .map_err(|e| RepairError::External(e.to_string()))?;
    if !ok {
        let missing = rev.missing_indices(group).len() as u32;
        return Err(RepairError::NotEnoughRecovery {
            needed: missing.max(1),
            available: rev.usable,
        });
    }
    let mut report = RarRepairReport::default();
    for (p, existed) in names.iter().zip(existed) {
        let mut bad = p.as_os_str().to_owned();
        bad.push(".bad");
        let bad = PathBuf::from(bad);
        if bad.exists() {
            if let Some(b) = settle_backup(&bad, p, opts.delete_backups)? {
                report.backups.push(b);
            }
            report.repaired.push(p.clone());
        } else if !existed && p.exists() {
            report.repaired.push(p.clone());
        }
    }
    report.duration = t.elapsed();
    Ok(report)
}

/// Standard-Suchorte für WinRARs Kommandozeilenprogramm.
fn default_rar_locations() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Some(p) = std::env::var_os(var) {
                v.push(PathBuf::from(p).join("WinRAR").join("Rar.exe"));
            }
        }
        v.push(PathBuf::from(r"C:\Program Files\WinRAR\Rar.exe"));
        v.push(PathBuf::from(r"C:\Program Files (x86)\WinRAR\Rar.exe"));
    }
    let exe = if cfg!(windows) { "Rar.exe" } else { "rar" };
    if let Some(path) = std::env::var_os("PATH") {
        v.extend(std::env::split_paths(&path).map(|d| d.join(exe)));
    }
    v
}

/// Sucht `rar`/`Rar.exe`: zuerst den konfigurierten Pfad (Datei oder
/// WinRAR-Ordner), dann `%ProgramFiles%\WinRAR\Rar.exe` u. ä. und `PATH`.
pub fn find_rar_exe(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(c) = configured {
        let cand = if c.is_dir() {
            c.join("Rar.exe")
        } else {
            c.to_path_buf()
        };
        if cand.is_file() {
            return Some(cand);
        }
        if c.is_dir() && c.join("rar").is_file() {
            return Some(c.join("rar"));
        }
    }
    default_rar_locations().into_iter().find(|p| p.is_file())
}

/// Erster Name im Ausgabeordner, den `rar r` erzeugt hat.
fn produced_file(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .next()
}

fn run_rar_r(exe: &Path, volume: &Path, out_dir: &Path, ctl: &dyn RepairControl) -> Result<()> {
    let mut dest: OsString = out_dir.as_os_str().to_owned();
    dest.push(std::path::MAIN_SEPARATOR_STR);
    let mut child = Command::new(exe)
        .arg("r")
        .arg("-y")
        .arg("-idq")
        .arg("--")
        .arg(volume)
        .arg(&dest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| RepairError::External(format!("{} starten: {e}", exe.display())))?;
    loop {
        if ctl.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(RepairError::Cancelled);
        }
        if let Some(st) = child.try_wait()? {
            if st.success() {
                return Ok(());
            }
            let mut err = String::new();
            if let Some(mut s) = child.stderr.take() {
                let _ = s.read_to_string(&mut err);
            }
            return Err(RepairError::External(format!(
                "rar r {}: Exitcode {:?} {}",
                volume.display(),
                st.code(),
                err.trim()
            )));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Repariert die Volumes über ihren Recovery-Record mit `rar r`. Für jedes
/// Volume, für das `rar` eine reparierte Fassung erzeugt, wird das Original
/// zu `<name>.bak` und die reparierte Fassung tritt an seine Stelle.
pub fn repair_record(
    exe: &Path,
    group: &VolumeGroup,
    opts: &RepairOptions,
    ctl: Arc<dyn RepairControl>,
) -> Result<RarRepairReport> {
    let t = Instant::now();
    let vols: Vec<PathBuf> = group
        .ordered_volumes()
        .into_iter()
        .map(Path::to_path_buf)
        .collect();
    let work = group.dir.join(format!(".au-repair-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)?;
    let res = (|| {
        let mut report = RarRepairReport::default();
        let mut pending = Vec::new();
        for (i, v) in vols.iter().enumerate() {
            if !ctl.wait_if_paused() {
                return Err(RepairError::Cancelled);
            }
            ctl.progress(RepairProgress {
                phase: RepairPhase::RarRecord,
                done: i as u64,
                total: Some(vols.len() as u64),
            });
            let out = work.join(i.to_string());
            std::fs::create_dir_all(&out)?;
            run_rar_r(exe, v, &out, ctl.as_ref())?;
            if let Some(fixed) = produced_file(&out) {
                pending.push((v.clone(), fixed));
            }
        }
        // Erst tauschen, wenn alle Läufe durch sind (Abbruch ⇒ nichts geändert).
        for (v, fixed) in pending {
            let bak = move_to_backup(&v)?;
            if let Err(e) = std::fs::rename(&fixed, &v) {
                let _ = std::fs::rename(&bak, &v);
                return Err(e.into());
            }
            if opts.delete_backups {
                std::fs::remove_file(&bak)?;
            } else {
                report.backups.push(bak);
            }
            report.repaired.push(v);
        }
        Ok(report)
    })();
    let _ = std::fs::remove_dir_all(&work);
    let mut report = res?;
    report.duration = t.elapsed();
    Ok(report)
}
