//! Robuste Dateioperationen für Netzlaufwerke (SMB/NFS): Erkennung
//! vorübergehender Fehler, Wiederholen mit Backoff, verifiziertes Kopieren
//! über Datenträgergrenzen.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use au_core::hash::{Blake3Hash, HashingWriter};
use au_core::paths::to_extended_length;

/// Anzahl Wiederholungen bei vorübergehenden Fehlern.
pub const IO_RETRIES: u32 = 4;
/// Erste Wartezeit; verdoppelt sich je Versuch (höchstens [`BACKOFF_MAX`]).
pub const BACKOFF_BASE: Duration = Duration::from_millis(250);
/// Längste Wartezeit zwischen zwei Versuchen.
pub const BACKOFF_MAX: Duration = Duration::from_secs(8);
/// Schreibpuffer für lokale Ziele.
pub const LOCAL_WRITE_BUFFER: usize = 1024 * 1024;
/// Schreibpuffer für Netzwerk-Ziele (weniger, größere SMB-Schreibvorgänge).
pub const NETWORK_WRITE_BUFFER: usize = 4 * 1024 * 1024;

/// Windows-Fehlercodes, die bei Netzlaufwerken typischerweise vorübergehend
/// sind (Verbindung kurz weg, Zeitüberschreitung, Freigabe überlastet,
/// Datei kurz von Virenscanner o. Ä. gesperrt).
const WIN_TRANSIENT: &[i32] = &[
    32,   // ERROR_SHARING_VIOLATION
    33,   // ERROR_LOCK_VIOLATION
    51,   // ERROR_REM_NOT_LIST
    53,   // ERROR_BAD_NETPATH
    54,   // ERROR_NETWORK_BUSY
    55,   // ERROR_DEV_NOT_EXIST
    58,   // ERROR_BAD_NET_RESP
    59,   // ERROR_UNEXP_NET_ERR
    64,   // ERROR_NETNAME_DELETED
    67,   // ERROR_BAD_NET_NAME
    88,   // ERROR_NET_WRITE_FAULT
    121,  // ERROR_SEM_TIMEOUT
    240,  // ERROR_VC_DISCONNECTED
    1231, // ERROR_NETWORK_UNREACHABLE
    1232, // ERROR_HOST_UNREACHABLE
    1236, // ERROR_CONNECTION_ABORTED
    1460, // ERROR_TIMEOUT
];

/// Unix-`errno`-Werte, die als vorübergehend gelten (Linux-Nummern).
const UNIX_TRANSIENT: &[i32] = &[
    5,   // EIO
    11,  // EAGAIN
    100, // ENETDOWN
    101, // ENETUNREACH
    103, // ECONNABORTED
    104, // ECONNRESET
    110, // ETIMEDOUT
    112, // EHOSTDOWN
    113, // EHOSTUNREACH
    116, // ESTALE
];

/// Ist der Fehler vermutlich vorübergehend (Netzwerk, Zeitüberschreitung,
/// kurzzeitige Sperre)? Abbruch (`Interrupted`) zählt nicht dazu.
pub fn is_transient(e: &io::Error) -> bool {
    use io::ErrorKind as K;
    let e = root_cause(e);
    if matches!(
        e.kind(),
        K::TimedOut
            | K::ConnectionReset
            | K::ConnectionAborted
            | K::NetworkDown
            | K::NetworkUnreachable
            | K::HostUnreachable
            | K::StaleNetworkFileHandle
    ) {
        return true;
    }
    match e.raw_os_error() {
        Some(code) if cfg!(windows) => WIN_TRANSIENT.contains(&code),
        Some(code) if cfg!(target_os = "linux") => UNIX_TRANSIENT.contains(&code),
        _ => false,
    }
}

/// Wartezeit vor Versuch `attempt` (0-basiert).
pub fn backoff(attempt: u32) -> Duration {
    BACKOFF_BASE
        .saturating_mul(1u32 << attempt.min(16))
        .min(BACKOFF_MAX)
}

/// Führt `op` aus und wiederholt sie bei vorübergehenden Fehlern bis zu
/// [`IO_RETRIES`]-mal mit wachsender Wartezeit.
pub fn retry<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_with(IO_RETRIES, &mut op, std::thread::sleep)
}

/// Wie [`retry`], mit wählbarer Anzahl und Schlaffunktion (Tests).
pub fn retry_with<T>(
    retries: u32,
    op: &mut dyn FnMut() -> io::Result<T>,
    sleep: impl Fn(Duration),
) -> io::Result<T> {
    let mut attempt = 0;
    loop {
        match op() {
            Err(e) if attempt < retries && is_transient(&e) => {
                tracing::debug!("vorübergehender E/A-Fehler ({e}), neuer Versuch");
                sleep(backoff(attempt));
                attempt += 1;
            }
            other => return other,
        }
    }
}

fn ext(p: &Path) -> PathBuf {
    to_extended_length(p)
}

// ---------------------------------------------------------------------------
// Fehler mit Kontext
// ---------------------------------------------------------------------------

/// E/A-Fehler einer Dateioperation mit Operation und Pfaden, z. B.
/// „Verschieben fehlgeschlagen: C:\in\x.rar → \\nas\q\x.rar: … (os error 3)“.
/// Die Ursache bleibt über [`std::error::Error::source`] bzw. [`root_cause`]
/// erreichbar (Klassifizierung als vorübergehend, `raw_os_error`).
#[derive(Debug)]
pub struct OpError {
    /// Operation („Verschieben“, „Löschen“, …).
    pub op: &'static str,
    /// Betroffener Pfad bzw. Quelle.
    pub path: PathBuf,
    /// Ziel (Verschieben/Kopieren).
    pub dest: Option<PathBuf>,
    /// Ursache.
    pub source: io::Error,
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} fehlgeschlagen: {}", self.op, self.path.display())?;
        if let Some(d) = &self.dest {
            write!(f, " → {}", d.display())?;
        }
        write!(f, ": {}", self.source)?;
        if let Some(h) = hint(&self.source, &self.path, self.dest.as_deref()) {
            write!(f, " – {h}")?;
        }
        Ok(())
    }
}

impl std::error::Error for OpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Erläuterung für typische Ursachen (nicht verbundenes Laufwerk, Datei
/// noch geöffnet).
fn hint(e: &io::Error, path: &Path, dest: Option<&Path>) -> Option<String> {
    let root = root_cause(e);
    for p in std::iter::once(path).chain(dest) {
        if let Some(l) = au_core::platform::missing_drive(p) {
            return Some(format!(
                "Laufwerk {l}: ist für autounpacker nicht verbunden (Netzlaufwerk nur in \
                 einer anderen Sitzung bzw. Rechtestufe verbunden?) – besser den UNC-Pfad \
                 \\\\server\\freigabe\\… verwenden"
            ));
        }
    }
    if cfg!(windows) && root.raw_os_error() == Some(32) {
        return Some("die Datei ist noch von einem anderen Programm geöffnet".into());
    }
    None
}

/// Verpackt `e` mit Operation und Pfaden (siehe [`OpError`]); bereits
/// verpackte Fehler bleiben unverändert.
pub fn op_error(op: &'static str, path: &Path, dest: Option<&Path>, e: io::Error) -> io::Error {
    if e.get_ref().is_some_and(|r| r.is::<OpError>()) {
        return e;
    }
    io::Error::new(
        e.kind(),
        OpError {
            op,
            path: path.to_path_buf(),
            dest: dest.map(Path::to_path_buf),
            source: e,
        },
    )
}

/// Innerster E/A-Fehler (durch [`OpError`]-Hüllen hindurch).
pub fn root_cause(e: &io::Error) -> &io::Error {
    let mut cur = e;
    while let Some(op) = cur.get_ref().and_then(|r| r.downcast_ref::<OpError>()) {
        cur = &op.source;
    }
    cur
}

/// Legt `dir` samt Eltern an (mit Wiederholung bei vorübergehenden
/// Fehlern); Fehler nennen den Ordner.
pub fn create_dir_all(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() {
        return Ok(());
    }
    retry(|| std::fs::create_dir_all(ext(dir)))
        .map_err(|e| op_error("Ordner anlegen", dir, None, e))
}

/// Legt den Elternordner von `p` an, falls nötig.
fn create_parent(p: &Path) -> io::Result<()> {
    match p.parent() {
        Some(parent) if !parent.as_os_str().is_empty() && !parent.is_dir() => {
            create_dir_all(parent)
        }
        _ => Ok(()),
    }
}

/// Löscht eine Datei (mit Wiederholung); Fehler nennen den Pfad.
pub fn remove_file(p: &Path) -> io::Result<()> {
    retry(|| std::fs::remove_file(ext(p))).map_err(|e| op_error("Löschen", p, None, e))
}

fn hash_file(p: &Path) -> io::Result<(Blake3Hash, u64)> {
    let mut f = File::open(ext(p))?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; NETWORK_WRITE_BUFFER];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Ok((h.finalize().into(), n))
}

fn copy_verified_raw(src: &Path, dst: &Path) -> io::Result<u64> {
    let mut tmp_name = dst.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(crate::scan::PARTIAL_SUFFIX);
    let tmp = dst.with_file_name(tmp_name);
    let res = (|| {
        let mut input = File::open(ext(src))?;
        let out = File::create(ext(&tmp))?;
        let mut w = HashingWriter::new(io::BufWriter::with_capacity(NETWORK_WRITE_BUFFER, out));
        io::copy(&mut input, &mut w)?;
        let (buf, src_hash, n) = w.finalize();
        let file = buf.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.sync_all()?;
        drop(file);
        let (dst_hash, m) = hash_file(&tmp)?;
        if dst_hash != src_hash || m != n {
            return Err(io::Error::other(
                "Prüfung nach dem Kopieren fehlgeschlagen (Inhalt weicht ab)",
            ));
        }
        std::fs::rename(ext(&tmp), ext(dst))?;
        Ok(n)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(ext(&tmp));
    }
    res
}

/// Kopiert `src` nach `dst` (über Datenträgergrenzen) und prüft das
/// Ergebnis: BLAKE3 der Quelle wird beim Kopieren berechnet, das Ziel wird
/// danach erneut gelesen und verglichen. Geschrieben wird in eine temporäre
/// Datei neben dem Ziel, die erst nach erfolgreicher Prüfung umbenannt
/// wird. Der Zielordner wird bei Bedarf angelegt. Die Quelle bleibt erhalten.
pub fn copy_verified(src: &Path, dst: &Path) -> io::Result<u64> {
    create_parent(dst)?;
    copy_verified_raw(src, dst).map_err(|e| op_error("Kopieren", src, Some(dst), e))
}

/// Darf ein gescheitertes Umbenennen durch Kopieren + Löschen ersetzt
/// werden? Nur, wenn das Umbenennen an Datenträger-/Freigabegrenzen bzw.
/// am Dateisystem scheitert – nicht bei fehlenden Pfaden oder gesperrten
/// Dateien (dort würde auch das Löschen danach scheitern).
fn copy_fallback_allowed(e: &io::Error) -> bool {
    use io::ErrorKind as K;
    if matches!(
        e.kind(),
        K::CrossesDevices | K::Unsupported | K::PermissionDenied
    ) {
        return true;
    }
    match e.raw_os_error() {
        // ERROR_NOT_SAME_DEVICE, ERROR_NOT_SUPPORTED, ERROR_ACCESS_DENIED
        Some(17 | 50 | 5) if cfg!(windows) => true,
        // EXDEV, EPERM, EACCES
        Some(18 | 1 | 13) if cfg!(unix) => true,
        _ => false,
    }
}

/// Verschiebt eine Datei: Umbenennen (mit Wiederholung bei vorübergehenden
/// Fehlern), über Datenträgergrenzen verifiziertes Kopieren + Löschen. Der
/// Zielordner wird bei Bedarf angelegt. Lässt sich die Quelle nach dem
/// Kopieren nicht löschen, wird die Kopie wieder entfernt (keine doppelten
/// Archive). Fehler nennen Quelle und Ziel.
pub fn move_file(src: &Path, dst: &Path) -> io::Result<()> {
    let ctx = |e| op_error("Verschieben", src, Some(dst), e);
    create_parent(dst).map_err(ctx)?;
    let renamed = retry(|| std::fs::rename(ext(src), ext(dst)));
    match renamed {
        Ok(()) => Ok(()),
        Err(e) if copy_fallback_allowed(&e) && src.is_file() => {
            retry(|| copy_verified_raw(src, dst)).map_err(ctx)?;
            if let Err(e) = retry(|| std::fs::remove_file(ext(src))) {
                let _ = std::fs::remove_file(ext(dst));
                return Err(ctx(e));
            }
            Ok(())
        }
        Err(e) => Err(ctx(e)),
    }
}

/// Liegt `path` (bzw. sein nächster existierender Vorfahre) auf einem
/// Netzlaufwerk?
pub fn is_network_path(path: &Path) -> bool {
    au_core::platform::volume_kind(existing_ancestor(path)).is_network()
}

/// Nächster existierender Vorfahre (oder der Pfad selbst).
pub fn existing_ancestor(path: &Path) -> &Path {
    path.ancestors().find(|p| p.exists()).unwrap_or(path)
}

/// Schlüssel der Netzwerk-Freigabe eines Pfads (`\\server\share` bzw.
/// Geräteangabe der Mount-Tabelle); `None` für lokale Pfade.
pub fn share_key(path: &Path) -> Option<PathBuf> {
    let p = existing_ancestor(path);
    match au_core::platform::volume_kind(p) {
        au_core::platform::VolumeKind::Network { unc_root } => {
            Some(unc_root.unwrap_or_else(|| {
                // Ohne bekannte Freigabe: Laufwerk bzw. oberster Ordner.
                p.ancestors()
                    .filter(|a| a.parent().is_some())
                    .last()
                    .unwrap_or(p)
                    .to_path_buf()
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn transient_classification() {
        assert!(is_transient(&io::Error::from(io::ErrorKind::TimedOut)));
        assert!(!is_transient(&io::Error::from(io::ErrorKind::Interrupted)));
        assert!(!is_transient(&io::Error::from(io::ErrorKind::NotFound)));
        #[cfg(target_os = "linux")]
        assert!(is_transient(&io::Error::from_raw_os_error(5)));
        #[cfg(windows)]
        assert!(is_transient(&io::Error::from_raw_os_error(64)));
        assert_eq!(backoff(0), BACKOFF_BASE);
        assert_eq!(backoff(30), BACKOFF_MAX);
    }

    #[test]
    fn retry_until_success_or_permanent() {
        let calls = Cell::new(0);
        let slept = Cell::new(Duration::ZERO);
        let r = retry_with(
            4,
            &mut || {
                calls.set(calls.get() + 1);
                if calls.get() < 3 {
                    Err(io::Error::from(io::ErrorKind::TimedOut))
                } else {
                    Ok(7)
                }
            },
            |d| slept.set(slept.get() + d),
        );
        assert_eq!(r.unwrap(), 7);
        assert_eq!(calls.get(), 3);
        assert_eq!(slept.get(), backoff(0) + backoff(1));
        // dauerhafte Fehler: kein Neuversuch
        calls.set(0);
        let r: io::Result<()> = retry_with(
            4,
            &mut || {
                calls.set(calls.get() + 1);
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            },
            |_| {},
        );
        assert!(r.is_err());
        assert_eq!(calls.get(), 1);
        // Obergrenze
        calls.set(0);
        let r: io::Result<()> = retry_with(
            2,
            &mut || {
                calls.set(calls.get() + 1);
                Err(io::Error::from(io::ErrorKind::TimedOut))
            },
            |_| {},
        );
        assert!(r.is_err());
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn move_creates_missing_parent_dirs() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("测试 archiv (1).part01.rar");
        std::fs::write(&src, b"daten").unwrap();
        let dst = t
            .path()
            .join("bad pw/测试 ziel (1)/neu/测试 archiv (1).part01.rar");
        move_file(&src, &dst).unwrap();
        assert!(!src.exists());
        assert_eq!(std::fs::read(&dst).unwrap(), b"daten");
        // Kopieren legt den Zielordner ebenfalls an
        let dst2 = t.path().join("kopie ü/x/y.rar");
        assert_eq!(copy_verified(&dst, &dst2).unwrap(), 5);
        assert!(dst2.exists() && dst.exists());
    }

    #[test]
    fn errors_name_operation_and_paths() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("fehlt 测试.rar");
        let dst = t.path().join("ziel ü/x.rar");
        let e = move_file(&src, &dst).unwrap_err();
        let msg = e.to_string();
        assert!(msg.starts_with("Verschieben fehlgeschlagen: "), "{msg}");
        assert!(msg.contains(&src.display().to_string()), "{msg}");
        assert!(msg.contains(&format!("→ {}", dst.display())), "{msg}");
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert_eq!(root_cause(&e).kind(), io::ErrorKind::NotFound);
        assert!(root_cause(&e).raw_os_error().is_some());
        // kein doppeltes Einpacken
        let again = op_error("Löschen", &src, None, e);
        assert!(again.to_string().starts_with("Verschieben"), "{again}");
        // Klassifizierung sieht durch die Hülle
        let wrapped = op_error(
            "Kopieren",
            &src,
            Some(&dst),
            io::Error::from(io::ErrorKind::TimedOut),
        );
        assert!(is_transient(&wrapped));
        let e = remove_file(&src).unwrap_err();
        assert!(e.to_string().contains("Löschen fehlgeschlagen"), "{e}");
    }

    #[test]
    fn copy_fallback_only_across_devices() {
        assert!(copy_fallback_allowed(&io::Error::from(
            io::ErrorKind::CrossesDevices
        )));
        assert!(!copy_fallback_allowed(&io::Error::from(
            io::ErrorKind::NotFound
        )));
        #[cfg(unix)]
        assert!(copy_fallback_allowed(&io::Error::from_raw_os_error(18)));
        #[cfg(windows)]
        {
            assert!(copy_fallback_allowed(&io::Error::from_raw_os_error(17)));
            // Freigabeverletzung: Kopieren hilft nicht (Löschen scheitert auch)
            assert!(!copy_fallback_allowed(&io::Error::from_raw_os_error(32)));
            assert!(!copy_fallback_allowed(&io::Error::from_raw_os_error(3)));
        }
    }

    /// Wie UnRAR: Datei ohne `FILE_SHARE_DELETE` geöffnet ⇒ Umbenennen
    /// scheitert; die Meldung nennt die Ursache, es bleibt keine Kopie
    /// zurück. Nach dem Schließen klappt es.
    #[cfg(windows)]
    #[test]
    fn move_with_open_handle_without_share_delete() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("测试 archiv (1).part01.rar");
        std::fs::write(&src, b"daten").unwrap();
        let dst = t.path().join("bad pw/测试 archiv (1).part01.rar");
        let h = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&src)
            .unwrap();
        let e = move_file(&src, &dst).unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("Verschieben fehlgeschlagen"), "{msg}");
        assert!(msg.contains("geöffnet"), "{msg}");
        assert!(src.exists());
        assert!(!dst.exists());
        drop(h);
        move_file(&src, &dst).unwrap();
        assert!(dst.exists() && !src.exists());
    }

    #[test]
    fn verified_copy_and_move() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("测试 archiv (1).part01.rar");
        std::fs::write(&src, vec![7u8; 100_000]).unwrap();
        let dst = t.path().join("ziel ü.rar");
        assert_eq!(copy_verified(&src, &dst).unwrap(), 100_000);
        assert_eq!(std::fs::read(&dst).unwrap().len(), 100_000);
        assert!(src.exists());
        assert!(!t.path().join("ziel ü.rar.au-partial").exists());
        let d2 = t.path().join("sub");
        std::fs::create_dir_all(&d2).unwrap();
        move_file(&src, &d2.join("x.rar")).unwrap();
        assert!(!src.exists());
        assert!(d2.join("x.rar").exists());
        assert!(share_key(t.path()).is_none());
    }
}
