//! Plattformabhängige Abfragen: Laufwerks-/Netzwerkerkennung und freier Platz.
//!
//! Dies ist das einzige Modul des Workspaces, das `unsafe` verwenden darf
//! (Windows-FFI bzw. `libc::statvfs`); jeder `unsafe`-Block ist kommentiert.
//! Die Klassifizierung der Unix-Mount-Tabelle ([`classify_proc_mounts`]) ist
//! reine Logik und auf allen Plattformen testbar.
#![allow(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Art des Datenträgers, auf dem ein Pfad liegt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VolumeKind {
    /// Lokaler, fest eingebauter Datenträger.
    Local,
    /// Wechseldatenträger (USB, optisches Laufwerk). Unter Unix nicht erkennbar.
    Removable,
    /// Netzlaufwerk (SMB/NFS/…). `unc_root` ist, sofern bekannt, die
    /// Freigabe: unter Windows `\\server\share`, unter Unix die
    /// Geräteangabe der Mount-Tabelle (`//server/share`, `host:/export`).
    Network {
        /// Remote-Freigabe, sofern ermittelbar.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unc_root: Option<PathBuf>,
    },
    /// Nicht ermittelbar.
    Unknown,
}

impl VolumeKind {
    /// `true` für Netzlaufwerke (Polling statt Events, kleinere Puffer, …).
    pub fn is_network(&self) -> bool {
        matches!(self, VolumeKind::Network { .. })
    }
}

/// Dateisystemtypen, die als Netzwerk gelten (Unix-Mount-Tabelle).
const NETWORK_FS: &[&str] = &[
    "cifs",
    "smb3",
    "smbfs",
    "nfs",
    "nfs4",
    "afs",
    "ncpfs",
    "9p",
    "ceph",
    "glusterfs",
    "lustre",
    "davfs",
    "fuse.sshfs",
    "fuse.davfs",
    "fuse.glusterfs",
    "fuse.rclone",
    "fuse.s3fs",
];

fn decode_mount_escapes(s: &str) -> String {
    // /proc/mounts maskiert Leerzeichen etc. als \040, \011, \012, \134.
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            let v = (u32::from(b[i + 1] - b'0') << 6)
                | (u32::from(b[i + 2] - b'0') << 3)
                | u32::from(b[i + 3] - b'0');
            if let Ok(byte) = u8::try_from(v) {
                out.push(byte);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Klassifiziert `path` anhand einer Tabelle im Format von `/proc/mounts`
/// (`device mountpoint fstype options dump pass`). Der Pfad muss bereits
/// kanonisch/absolut sein. Der längste passende Mountpunkt gewinnt (bei
/// Gleichstand der spätere Eintrag). Plattformneutral.
pub fn classify_proc_mounts(table: &str, path: &Path) -> VolumeKind {
    let mut best: Option<(usize, VolumeKind)> = None;
    for line in table.lines() {
        let mut it = line.split_whitespace();
        let (Some(dev), Some(mp), Some(fs)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let mp = PathBuf::from(decode_mount_escapes(mp));
        if !path.starts_with(&mp) {
            continue;
        }
        let depth = mp.components().count();
        if best.as_ref().is_some_and(|(d, _)| *d > depth) {
            continue;
        }
        let kind = if NETWORK_FS.contains(&fs) {
            VolumeKind::Network {
                unc_root: Some(PathBuf::from(decode_mount_escapes(dev))),
            }
        } else {
            VolumeKind::Local
        };
        best = Some((depth, kind));
    }
    best.map_or(VolumeKind::Unknown, |(_, k)| k)
}

/// Ermittelt den Datenträgertyp, auf dem `path` liegt (der Pfad muss nicht
/// existieren; es wird der nächste existierende Vorfahre betrachtet).
///
/// * Windows: UNC-Pfade sind direkt `Network`; Laufwerksbuchstaben über
///   `GetDriveTypeW`, bei Netzlaufwerken wird per `WNetGetConnectionW` die
///   UNC-Freigabe aufgelöst.
/// * Unix: Heuristik über `/proc/mounts` (cifs, nfs, smb3, fuse.sshfs, …).
pub fn volume_kind(path: &Path) -> VolumeKind {
    imp::volume_kind(path)
}

/// Freier Speicherplatz in Bytes für den aktuellen Benutzer auf dem
/// Datenträger von `path` (nächster existierender Vorfahre wird verwendet).
pub fn free_space(path: &Path) -> io::Result<u64> {
    imp::free_space(path)
}

/// Liegt `path` auf einem Laufwerksbuchstaben, den es in diesem Prozess
/// nicht gibt? Liefert dann den Buchstaben (`'M'`).
///
/// Typischer Fall: Ein Netzlaufwerk wurde nur in einer anderen
/// Anmeldesitzung bzw. Rechtestufe verbunden (Programm läuft „als
/// Administrator“ oder als Dienst) – Windows meldet dann „Pfad nicht
/// gefunden“ (os error 3). Unter Unix immer `None`.
pub fn missing_drive(path: &Path) -> Option<char> {
    imp::missing_drive(path)
}

/// Nächster existierender Verzeichnis-Vorfahre von `path` (inkl. `path` selbst).
fn existing_dir(path: &Path) -> io::Result<PathBuf> {
    let abs = std::path::absolute(path)?;
    let mut cur: &Path = &abs;
    loop {
        if cur.is_dir() {
            return Ok(cur.to_path_buf());
        }
        match cur.parent() {
            Some(p) if !p.as_os_str().is_empty() => cur = p,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "kein existierendes Verzeichnis im Pfad",
                ));
            }
        }
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    pub fn missing_drive(_path: &Path) -> Option<char> {
        None
    }

    pub fn volume_kind(path: &Path) -> VolumeKind {
        let Ok(dir) = existing_dir(path) else {
            return VolumeKind::Unknown;
        };
        let canon = std::fs::canonicalize(&dir).unwrap_or(dir);
        match std::fs::read("/proc/mounts") {
            Ok(bytes) => classify_proc_mounts(&String::from_utf8_lossy(&bytes), &canon),
            Err(_) => VolumeKind::Unknown,
        }
    }

    pub fn free_space(path: &Path) -> io::Result<u64> {
        let dir = existing_dir(path)?;
        let c = CString::new(dir.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL im Pfad"))?;
        // SAFETY: `statvfs` ist eine reine C-Struktur, für die Nullen ein
        // gültiger Anfangszustand sind; `c` ist ein gültiger NUL-terminierter
        // String, der den Aufruf überlebt, und `st` ein gültiger Zeiger.
        let st = unsafe {
            let mut st: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c.as_ptr(), &mut st) != 0 {
                return Err(io::Error::last_os_error());
            }
            st
        };
        #[allow(clippy::unnecessary_cast)]
        let (avail, frsize) = (st.f_bavail as u64, st.f_frsize as u64);
        Ok(avail.saturating_mul(frsize))
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Foundation::NO_ERROR;
    use windows_sys::Win32::NetworkManagement::WNet::WNetGetConnectionW;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};

    // Rückgabewerte von GetDriveTypeW (winbase.h).
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_CDROM: u32 = 5;
    const DRIVE_RAMDISK: u32 = 6;

    fn nul_terminated(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn drive_kind(letter: u8) -> VolumeKind {
        let letter = char::from(letter.to_ascii_uppercase());
        let root: Vec<u16> = format!("{letter}:\\")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: `root` ist ein gültiger, NUL-terminierter UTF-16-String.
        let ty = unsafe { GetDriveTypeW(root.as_ptr()) };
        match ty {
            DRIVE_REMOVABLE | DRIVE_CDROM => VolumeKind::Removable,
            DRIVE_FIXED | DRIVE_RAMDISK => VolumeKind::Local,
            DRIVE_REMOTE => VolumeKind::Network {
                unc_root: mapped_unc(letter),
            },
            _ => VolumeKind::Unknown,
        }
    }

    fn mapped_unc(letter: char) -> Option<PathBuf> {
        let local: Vec<u16> = format!("{letter}:").encode_utf16().chain(Some(0)).collect();
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `local` ist NUL-terminiert; `buf` hat `len` schreibbare
        // u16-Elemente, `len` zeigt auf eine gültige u32.
        let rc = unsafe { WNetGetConnectionW(local.as_ptr(), buf.as_mut_ptr(), &mut len) };
        if rc != NO_ERROR {
            return None;
        }
        let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
        Some(PathBuf::from(OsString::from_wide(&buf[..end])))
    }

    // GetDriveTypeW: Wurzel existiert nicht.
    const DRIVE_NO_ROOT_DIR: u32 = 1;

    pub fn missing_drive(path: &Path) -> Option<char> {
        let Some(Component::Prefix(p)) = path.components().next() else {
            return None;
        };
        let (Prefix::Disk(l) | Prefix::VerbatimDisk(l)) = p.kind() else {
            return None;
        };
        let letter = char::from(l.to_ascii_uppercase());
        let root: Vec<u16> = format!("{letter}:\\")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: `root` ist ein gültiger, NUL-terminierter UTF-16-String.
        let ty = unsafe { GetDriveTypeW(root.as_ptr()) };
        (ty == DRIVE_NO_ROOT_DIR).then_some(letter)
    }

    pub fn volume_kind(path: &Path) -> VolumeKind {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let Some(Component::Prefix(p)) = abs.components().next() else {
            return VolumeKind::Unknown;
        };
        match p.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                let mut root = OsString::from(r"\\");
                root.push(server);
                root.push(r"\");
                root.push(share);
                VolumeKind::Network {
                    unc_root: Some(PathBuf::from(root)),
                }
            }
            Prefix::Disk(l) | Prefix::VerbatimDisk(l) => drive_kind(l),
            _ => VolumeKind::Unknown,
        }
    }

    pub fn free_space(path: &Path) -> io::Result<u64> {
        let dir = existing_dir(path)?;
        let w = nul_terminated(dir.as_os_str());
        let mut avail: u64 = 0;
        // SAFETY: `w` ist NUL-terminiert; `avail` ist ein gültiger Zeiger, die
        // beiden übrigen Ausgabeparameter dürfen null sein.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                w.as_ptr(),
                &mut avail,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(avail)
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::*;

    pub fn volume_kind(_path: &Path) -> VolumeKind {
        VolumeKind::Unknown
    }

    pub fn missing_drive(_path: &Path) -> Option<char> {
        None
    }

    pub fn free_space(_path: &Path) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "free_space auf dieser Plattform nicht unterstützt",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
/dev/sda1 / ext4 rw,relatime 0 0
proc /proc proc rw 0 0
//nas/media /mnt/nas cifs rw,vers=3.0 0 0
//nas/\\040mit\\040Leerzeichen /mnt/测试\\040share smb3 rw 0 0
nas:/export/dl /srv/dl nfs4 rw 0 0
sshfs#me@box:/home /mnt/ssh fuse.sshfs rw 0 0
/dev/sdb1 /mnt/nas/lokal ext4 rw 0 0
";

    #[test]
    fn mounts_local_root() {
        assert_eq!(
            classify_proc_mounts(TABLE, Path::new("/home/user/x")),
            VolumeKind::Local
        );
    }

    #[test]
    fn mounts_network_types() {
        let k = classify_proc_mounts(TABLE, Path::new("/mnt/nas/downloads/a.rar"));
        assert_eq!(
            k,
            VolumeKind::Network {
                unc_root: Some(PathBuf::from("//nas/media"))
            }
        );
        assert!(classify_proc_mounts(TABLE, Path::new("/srv/dl/x")).is_network());
        assert!(classify_proc_mounts(TABLE, Path::new("/mnt/ssh")).is_network());
    }

    #[test]
    fn mounts_escapes_and_unicode() {
        let k = classify_proc_mounts(TABLE, Path::new("/mnt/测试 share/sub dir"));
        assert_eq!(
            k,
            VolumeKind::Network {
                unc_root: Some(PathBuf::from("//nas/ mit Leerzeichen"))
            }
        );
    }

    #[test]
    fn mounts_longest_prefix_wins() {
        // Lokales Dateisystem unterhalb eines SMB-Mounts
        assert_eq!(
            classify_proc_mounts(TABLE, Path::new("/mnt/nas/lokal/f")),
            VolumeKind::Local
        );
        // Präfix muss komponentenweise passen
        assert_eq!(
            classify_proc_mounts(TABLE, Path::new("/mnt/nas2/x")),
            VolumeKind::Local
        );
    }

    #[test]
    fn mounts_empty_table_unknown() {
        assert_eq!(
            classify_proc_mounts("", Path::new("/x")),
            VolumeKind::Unknown
        );
    }

    #[test]
    fn escape_decoding() {
        assert_eq!(decode_mount_escapes(r"a\040b\134c"), "a b\\c");
        assert_eq!(decode_mount_escapes(r"plain\04"), r"plain\04");
    }

    #[test]
    fn volume_kind_serde() {
        let k = VolumeKind::Network {
            unc_root: Some(PathBuf::from(r"\\nas\downloads")),
        };
        let json = serde_json::to_string(&k).unwrap();
        assert_eq!(serde_json::from_str::<VolumeKind>(&json).unwrap(), k);
        assert_eq!(
            serde_json::to_string(&VolumeKind::Local).unwrap(),
            r#"{"kind":"local"}"#
        );
    }

    #[test]
    fn free_space_of_temp_dir_and_missing_child() {
        let dir = tempfile::tempdir().unwrap();
        let a = free_space(dir.path()).unwrap();
        let b = free_space(&dir.path().join("neu").join("测试 archiv (1)")).unwrap();
        assert!(a > 0);
        // Beide beziehen sich auf denselben Datenträger (Toleranz für Parallelität).
        assert!(a.abs_diff(b) < 1 << 30);
    }

    #[test]
    fn volume_kind_of_temp_dir_is_not_network() {
        let dir = tempfile::tempdir().unwrap();
        let k = volume_kind(dir.path());
        assert!(!k.is_network(), "{k:?}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_unc_is_network_without_io() {
        let k = volume_kind(Path::new(r"\\nas\downloads\test1 hier\x"));
        assert_eq!(
            k,
            VolumeKind::Network {
                unc_root: Some(PathBuf::from(r"\\nas\downloads"))
            }
        );
        let k = volume_kind(Path::new(r"\\?\UNC\nas\downloads\x"));
        assert!(k.is_network());
    }

    #[cfg(windows)]
    #[test]
    fn windows_missing_drive_detection() {
        assert_eq!(missing_drive(Path::new(r"C:\Windows")), None);
        assert_eq!(missing_drive(Path::new(r"\\nas\share\x")), None);
        // Einen sicher nicht belegten Buchstaben suchen.
        let free = (b'D'..=b'Z')
            .rev()
            .map(char::from)
            .find(|l| !Path::new(&format!("{l}:\\")).exists());
        if let Some(l) = free {
            let p = format!(r"{l}:\bad pw\x.rar");
            // Ein leeres optisches Laufwerk „existiert“ auch nicht.
            let removable = volume_kind(Path::new(&p)) == VolumeKind::Removable;
            assert!(missing_drive(Path::new(&p)) == Some(l) || removable);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_system_drive_is_local() {
        let sys = std::env::var_os("SystemDrive").unwrap();
        let mut p = PathBuf::from(sys);
        p.push(r"\");
        assert_eq!(volume_kind(&p), VolumeKind::Local);
    }
}
