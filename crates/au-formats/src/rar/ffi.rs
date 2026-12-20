//! Dünne, sichere Hülle um die UnRAR-DLL-Schnittstelle (`unrar-ng-sys`).
//!
//! Einziger Ort mit `unsafe` in `au-formats`. Begründung: Das `unrar`-Crate
//! liefert entpackte Daten nur als `Vec<u8>` im Speicher oder schreibt selbst
//! auf die Platte; für Hashing im Datenstrom brauchen wir den
//! `UCM_PROCESSDATA`-Callback direkt.
//!
//! Sicherheitsinvarianten:
//! * Der Callback-Zustand ([`CbState`]) liegt in einer `Box`, deren Adresse
//!   als `UserData` an UnRAR geht; die Box lebt so lange wie das [`Handle`]
//!   (Feldreihenfolge: Handle wird in `Drop` zuerst geschlossen).
//! * Der Daten-Callback wird nur für die Dauer von [`Handle::process`]
//!   hinterlegt und danach wieder entfernt.
//! * Panics im Callback werden abgefangen (kein Unwinding über FFI) und nach
//!   der Rückkehr aus UnRAR erneut ausgelöst.
//! * Ein `Handle` ist nicht `Send` (roher Zeiger); Backends öffnen je
//!   Operation ein eigenes Handle.

#![allow(unsafe_code)]

use std::any::Any;
use std::ffi::{OsStr, OsString, c_int, c_void};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;

use unrar_ng_sys as sys;

/// Öffnungsmodus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Nur Header lesen (geteilte Dateien einmal).
    List,
    /// Testen/Entpacken.
    Extract,
}

/// Operation für [`Handle::process`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Skip,
    /// Dekodieren und prüfen; Daten nur über den Callback (nichts auf Platte).
    Test,
}

/// Datenziel für [`Handle::process`]; `Err` bricht ab.
pub(crate) type DataFn<'a> = dyn FnMut(&[u8]) -> io::Result<()> + 'a;

#[derive(Default)]
pub(crate) struct CbState {
    password: Option<Vec<sys::WCHAR>>,
    /// Passwort wurde von UnRAR angefordert.
    pub password_requested: bool,
    /// Von UnRAR angefordertes, aber fehlendes Volume (RAR_VOL_ASK).
    pub missing_volume: Option<OsString>,
    /// Bei jedem Volume-Wechsel abbrechen (Tail-Probe) und Namen merken.
    pub abort_on_volume_change: bool,
    /// Name des nächsten Volumes bei `abort_on_volume_change`.
    pub next_volume: Option<OsString>,
    /// Zeiger auf `&mut DataFn` (nur während `process`).
    data: *mut c_void,
    /// Fehler aus dem Daten-Callback.
    pub data_error: Option<io::Error>,
    /// Bytes, die der Daten-Callback gesehen hat (seit `process`-Start).
    pub data_bytes: u64,
    panic: Option<Box<dyn Any + Send>>,
    /// Angefordertes Wörterbuch (KiB), falls UnRAR wegen Größe nachfragte.
    pub large_dict_kb: Option<u64>,
}

/// Flags aus `RAROpenArchiveDataEx`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ArcFlags(pub u32);

impl ArcFlags {
    pub fn volume(self) -> bool {
        self.0 & sys::ROADF_VOLUME != 0
    }
    pub fn locked(self) -> bool {
        self.0 & sys::ROADF_LOCK != 0
    }
    pub fn solid(self) -> bool {
        self.0 & sys::ROADF_SOLID != 0
    }
    pub fn recovery(self) -> bool {
        self.0 & sys::ROADF_RECOVERY != 0
    }
    pub fn enc_headers(self) -> bool {
        self.0 & sys::ROADF_ENCHEADERS != 0
    }
}

/// Ein gelesener Datei-Header.
#[derive(Debug, Clone)]
pub(crate) struct Header {
    pub name: OsString,
    pub flags: u32,
    pub pack_size: u64,
    pub unp_size: u64,
    pub crc: u32,
    pub unp_ver: u32,
    pub hash_type: u32,
    pub redir_type: u32,
    pub mtime_ft: u64,
}

impl Header {
    pub fn is_dir(&self) -> bool {
        self.flags & sys::RHDF_DIRECTORY != 0
    }
    pub fn encrypted(&self) -> bool {
        self.flags & sys::RHDF_ENCRYPTED != 0
    }
    pub fn split_after(&self) -> bool {
        self.flags & sys::RHDF_SPLITAFTER != 0
    }
}

/// UnRAR-Fehlercode (`ERAR_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Code(pub c_int);

impl Code {
    pub fn message(self) -> &'static str {
        match self.0 {
            sys::ERAR_END_ARCHIVE => "Archivende",
            sys::ERAR_NO_MEMORY => "zu wenig Speicher",
            sys::ERAR_BAD_DATA => "beschädigte Daten / CRC-Fehler",
            sys::ERAR_BAD_ARCHIVE => "kein gültiges RAR-Archiv",
            sys::ERAR_UNKNOWN_FORMAT => "unbekanntes Archivformat",
            sys::ERAR_EOPEN => "Volume kann nicht geöffnet werden",
            sys::ERAR_ECREATE => "Datei kann nicht erstellt werden",
            sys::ERAR_ECLOSE => "Datei kann nicht geschlossen werden",
            sys::ERAR_EREAD => "Lesefehler",
            sys::ERAR_EWRITE => "Schreibfehler",
            sys::ERAR_SMALL_BUF => "Puffer zu klein",
            sys::ERAR_UNKNOWN => "unbekannter Fehler / Abbruch",
            sys::ERAR_MISSING_PASSWORD => "Passwort fehlt",
            sys::ERAR_EREFERENCE => "Referenzdatei fehlt",
            sys::ERAR_BAD_PASSWORD => "falsches Passwort",
            sys::ERAR_LARGE_DICT => "Wörterbuch zu groß",
            _ => "unbekannter UnRAR-Code",
        }
    }
}

fn to_wide(s: &str) -> Vec<sys::WCHAR> {
    #[cfg(windows)]
    {
        s.encode_utf16().collect()
    }
    #[cfg(not(windows))]
    {
        s.chars().map(|c| c as u32 as sys::WCHAR).collect()
    }
}

fn from_wide(units: &[sys::WCHAR]) -> OsString {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    let units = &units[..end];
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        // WCHAR ist unter Windows u16.
        OsString::from_wide(units)
    }
    #[cfg(not(windows))]
    {
        units
            .iter()
            .map(|&u| char::from_u32(u as u32).unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
            .into()
    }
}

/// Liest einen nullterminierten Wide-String aus UnRAR-Speicher.
///
/// # Safety
/// `p` muss null sein oder auf mindestens `max` lesbare `WCHAR` bzw. einen
/// früher endenden nullterminierten String zeigen.
unsafe fn wide_ptr_to_os(p: *const sys::WCHAR, max: usize) -> OsString {
    if p.is_null() {
        return OsString::new();
    }
    let mut len = 0;
    // SAFETY: laut Vertrag lesbar bis zum Nullzeichen oder `max`.
    while len < max && unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` Elemente wurden eben gelesen.
    from_wide(unsafe { std::slice::from_raw_parts(p, len) })
}

extern "C" fn callback(
    msg: sys::UINT,
    user: sys::LPARAM,
    p1: sys::LPARAM,
    p2: sys::LPARAM,
) -> c_int {
    if user == 0 {
        return -1;
    }
    // SAFETY: `user` ist die Adresse der `Box<CbState>` des Handles, die
    // länger lebt als jeder UnRAR-Aufruf über dieses Handle. UnRAR ruft den
    // Callback nur synchron aus diesen Aufrufen auf.
    let state = unsafe { &mut *(user as *mut CbState) };
    if state.panic.is_some() {
        return -1;
    }
    let r = catch_unwind(AssertUnwindSafe(|| handle_message(state, msg, p1, p2)));
    match r {
        Ok(v) => v,
        Err(p) => {
            state.panic = Some(p);
            -1
        }
    }
}

fn handle_message(state: &mut CbState, msg: sys::UINT, p1: sys::LPARAM, p2: sys::LPARAM) -> c_int {
    match msg {
        sys::UCM_CHANGEVOLUMEW => {
            // SAFETY: p1 zeigt auf einen nullterminierten Puffer (MAXPATHSIZE).
            let name = unsafe { wide_ptr_to_os(p1 as *const sys::WCHAR, 0x10000) };
            let name = Path::new(&name)
                .file_name()
                .map(OsStr::to_os_string)
                .unwrap_or(name);
            if p2 == sys::RAR_VOL_ASK {
                state.missing_volume = Some(name);
                -1
            } else if state.abort_on_volume_change {
                state.next_volume = Some(name);
                -1
            } else {
                0
            }
        }
        // ANSI-Varianten: Namen nicht ändern bzw. kein ANSI-Passwort.
        sys::UCM_CHANGEVOLUME => {
            if p2 == sys::RAR_VOL_ASK {
                -1
            } else {
                0
            }
        }
        sys::UCM_NEEDPASSWORD => -1,
        sys::UCM_NEEDPASSWORDW => {
            state.password_requested = true;
            let Some(pw) = &state.password else {
                return -1;
            };
            let cap = usize::try_from(p2).unwrap_or(0);
            if p1 == 0 || cap == 0 {
                return -1;
            }
            let n = pw.len().min(cap - 1);
            // SAFETY: UnRAR übergibt einen beschreibbaren Puffer mit `cap` WCHAR.
            unsafe {
                let dst = p1 as *mut sys::WCHAR;
                std::ptr::copy_nonoverlapping(pw.as_ptr(), dst, n);
                *dst.add(n) = 0;
            }
            1
        }
        sys::UCM_PROCESSDATA => {
            if state.data.is_null() {
                return 0;
            }
            let len = usize::try_from(p2).unwrap_or(0);
            let data: &[u8] = if len == 0 || p1 == 0 {
                &[]
            } else {
                // SAFETY: UnRAR übergibt `len` gültige Bytes, gültig bis zur Rückkehr.
                unsafe { std::slice::from_raw_parts(p1 as *const u8, len) }
            };
            // SAFETY: `data` zeigt während `process` auf eine lebende
            // `&mut DataFn` auf dem Stack von `process`.
            let f = unsafe { &mut *(state.data as *mut &mut DataFn<'_>) };
            state.data_bytes += data.len() as u64;
            match f(data) {
                Ok(()) => 0,
                Err(e) => {
                    state.data_error = Some(e);
                    -1
                }
            }
        }
        sys::UCM_LARGEDICT => {
            state.large_dict_kb = u64::try_from(p1).ok();
            0 // ablehnen
        }
        _ => 0,
    }
}

/// Offenes UnRAR-Archiv-Handle.
pub(crate) struct Handle {
    raw: *const sys::Handle,
    /// Zustand des Callbacks; muss nach `raw` freigegeben werden.
    state: Box<CbState>,
    pub flags: ArcFlags,
    pub comment: Option<String>,
    /// Fehlercode des letzten `process`-Aufrufs (siehe `read_header`).
    last_process_error: c_int,
}

/// Fehler beim Öffnen mit dem Callback-Zustand (z. B. fehlendes Volume).
pub(crate) struct OpenFailure {
    pub code: Code,
    pub state: Box<CbState>,
}

impl Handle {
    /// Öffnet `path`. `password` wird über `UCM_NEEDPASSWORDW` (Unicode)
    /// geliefert, nicht über `RARSetPassword` (ANSI).
    pub fn open(
        path: &Path,
        mode: Mode,
        password: Option<&str>,
        abort_on_volume_change: bool,
    ) -> Result<Handle, OpenFailure> {
        let mut state = Box::new(CbState {
            password: password.map(|p| {
                let mut w = to_wide(p);
                w.truncate(511);
                w
            }),
            abort_on_volume_change,
            ..Default::default()
        });
        #[cfg(windows)]
        let (name_a, name_w): (Vec<std::ffi::c_char>, Vec<sys::WCHAR>) = {
            use std::os::windows::ffi::OsStrExt;
            let mut w: Vec<sys::WCHAR> = path.as_os_str().encode_wide().collect();
            w.push(0);
            (Vec::new(), w)
        };
        #[cfg(not(windows))]
        let (name_a, name_w): (Vec<std::ffi::c_char>, Vec<sys::WCHAR>) = {
            let bytes = au_core::pathenc::os_str_to_bytes(path.as_os_str());
            let mut a: Vec<std::ffi::c_char> =
                bytes.iter().map(|&b| b as std::ffi::c_char).collect();
            a.push(0);
            (a, Vec::new())
        };
        let mut cmt: Vec<sys::WCHAR> = vec![0; 64 * 1024];
        let mut data = sys::OpenArchiveDataEx {
            archive_name: if name_a.is_empty() {
                std::ptr::null()
            } else {
                name_a.as_ptr()
            },
            archive_name_w: if name_w.is_empty() {
                std::ptr::null()
            } else {
                name_w.as_ptr()
            },
            open_mode: match mode {
                Mode::List => sys::RAR_OM_LIST,
                Mode::Extract => sys::RAR_OM_EXTRACT,
            },
            open_result: 0,
            comment_buffer: std::ptr::null_mut(),
            comment_buffer_size: cmt.len() as u32,
            comment_size: 0,
            comment_state: 0,
            flags: 0,
            callback: Some(callback),
            user_data: (&mut *state as *mut CbState) as sys::LPARAM,
            op_flags: 0,
            comment_buffer_w: cmt.as_mut_ptr(),
            mark_of_the_web: std::ptr::null_mut(),
            reserved: [0; 23],
        };
        // SAFETY: `data` und die referenzierten Puffer (Name, Kommentar)
        // leben bis nach dem Aufruf; `state` lebt im Handle weiter.
        // Die Bindung deklariert `*const`, UnRAR schreibt aber hinein: Zeiger
        // daher aus einem `*mut` ableiten.
        let raw = unsafe { sys::RAROpenArchiveEx(std::ptr::addr_of_mut!(data).cast_const()) };
        let result = data.open_result as c_int;
        if let Some(p) = state.panic.take() {
            if !raw.is_null() {
                // SAFETY: gültiges Handle aus RAROpenArchiveEx.
                unsafe { sys::RARCloseArchive(raw) };
            }
            resume_unwind(p);
        }
        if raw.is_null() || result != sys::ERAR_SUCCESS {
            if !raw.is_null() {
                // UnRAR liefert bei manchen Fehlern dennoch ein Handle.
                // SAFETY: gültiges Handle aus RAROpenArchiveEx.
                unsafe { sys::RARCloseArchive(raw) };
            }
            let code = if result == sys::ERAR_SUCCESS {
                sys::ERAR_UNKNOWN
            } else {
                result
            };
            return Err(OpenFailure {
                code: Code(code),
                state,
            });
        }
        let comment = (data.comment_state == 1 && data.comment_size > 0)
            .then(|| from_wide(&cmt).to_string_lossy().into_owned())
            .filter(|c| !c.is_empty());
        Ok(Handle {
            raw,
            state,
            flags: ArcFlags(data.flags),
            comment,
            last_process_error: sys::ERAR_SUCCESS,
        })
    }

    /// Callback-Zustand.
    pub fn state(&self) -> &CbState {
        &self.state
    }

    /// Nächsten Datei-Header lesen; `Ok(None)` am Archivende.
    pub fn read_header(&mut self) -> Result<Option<Header>, Code> {
        let mut h = Box::<sys::HeaderDataEx>::default();
        let mut name_buf: Vec<sys::WCHAR> = vec![0; 4096];
        h.file_name_ex = name_buf.as_mut_ptr();
        h.file_name_ex_size = name_buf.len() as u32;
        // SAFETY: `raw` ist gültig; `h` und `name_buf` leben bis nach dem Aufruf.
        let r = unsafe {
            sys::RARReadHeaderEx(self.raw, (&mut *h as *mut sys::HeaderDataEx).cast_const())
        };
        self.rethrow();
        let stale = std::mem::replace(&mut self.last_process_error, sys::ERAR_SUCCESS);
        let name = from_wide(&name_buf);
        let name = if name.is_empty() {
            let w = h.filename_w;
            from_wide(&w)
        } else {
            name
        };
        match r {
            sys::ERAR_SUCCESS => {}
            sys::ERAR_END_ARCHIVE => return Ok(None),
            // UnRAR-Eigenheit: RARReadHeaderEx liefert am Ende `DllError`
            // zurück, das nur RARProcessFile zurücksetzt. Nach einem
            // Eintragsfehler (z. B. CRC) meldet der nächste, erfolgreich
            // gelesene Header daher denselben Code. Ein gefüllter Name zeigt,
            // dass der Header tatsächlich gelesen wurde.
            c if c == stale && !name.is_empty() => {}
            c => return Err(Code(c)),
        }
        Ok(Some(Header {
            name,
            flags: h.flags,
            pack_size: (u64::from(h.pack_size_high) << 32) | u64::from(h.pack_size),
            unp_size: (u64::from(h.unp_size_high) << 32) | u64::from(h.unp_size),
            crc: h.file_crc,
            unp_ver: h.unp_ver,
            hash_type: h.hash_type,
            redir_type: h.redir_type,
            mtime_ft: (u64::from(h.mtime_high) << 32) | u64::from(h.mtime_low),
        }))
    }

    /// Verarbeitet die Datei hinter dem zuletzt gelesenen Header. Bei
    /// [`Op::Test`] gehen die entpackten Daten an `on_data`.
    pub fn process(&mut self, op: Op, on_data: Option<&mut DataFn<'_>>) -> Result<(), Code> {
        self.state.data_error = None;
        self.state.data_bytes = 0;
        let mut holder: Option<&mut DataFn<'_>> = on_data;
        self.state.data = match holder.as_mut() {
            Some(f) => f as *mut &mut DataFn<'_> as *mut c_void,
            None => std::ptr::null_mut(),
        };
        let operation = match op {
            Op::Skip => sys::RAR_SKIP,
            Op::Test => sys::RAR_TEST,
        };
        // SAFETY: `raw` ist gültig; Zielpfade null (Test schreibt nichts).
        let r = unsafe {
            sys::RARProcessFileW(self.raw, operation, std::ptr::null(), std::ptr::null())
        };
        self.state.data = std::ptr::null_mut();
        self.rethrow();
        self.last_process_error = r;
        if r == sys::ERAR_SUCCESS {
            Ok(())
        } else {
            Err(Code(r))
        }
    }

    /// Nimmt einen Fehler aus dem Daten-Callback.
    pub fn take_data_error(&mut self) -> Option<io::Error> {
        self.state.data_error.take()
    }

    fn rethrow(&mut self) {
        if let Some(p) = self.state.panic.take() {
            resume_unwind(p);
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: `raw` stammt aus RAROpenArchiveEx und wird genau einmal
        // geschlossen; `state` wird erst danach freigegeben.
        unsafe { sys::RARCloseArchive(self.raw) };
    }
}

/// Version der eingebundenen UnRAR-DLL-Schnittstelle.
pub(crate) fn dll_version() -> i32 {
    // SAFETY: reine Abfrage ohne Zustand.
    unsafe { sys::RARGetDllVersion() }
}

/// Ergebnis von [`recvol_restore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecVolResult {
    /// Fehlende bzw. beschädigte Volumes wurden wiederhergestellt.
    Restored,
    /// Nicht möglich bzw. nicht nötig (keine/zu wenige `.rev`, nichts fehlt).
    NotRestored,
    /// UnRAR-Fehler (`RAR_EXIT`-Code bzw. -1000 Speicher, -1001 unbekannt).
    Error(i32),
}

/// Stellt fehlende bzw. beschädigte RAR-Volumes aus `*.rev`-Dateien wieder
/// her (UnRAR `RecVolumesRestore`). `path`: ein Volume oder `.rev` des Sets.
/// Beschädigte Volumes benennt UnRAR in `<name>.bad` um.
pub(crate) fn recvol_restore(path: &Path, threads: usize) -> io::Result<RecVolResult> {
    #[cfg(windows)]
    let wide: Vec<sys::WCHAR> = {
        use std::os::windows::ffi::OsStrExt;
        let mut w: Vec<sys::WCHAR> = path.as_os_str().encode_wide().collect();
        w.push(0);
        w
    };
    #[cfg(not(windows))]
    let wide: Vec<sys::WCHAR> = {
        let s = path.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Pfad ist kein gültiges UTF-8 (für .rev-Wiederherstellung nötig)",
            )
        })?;
        let mut w = to_wide(s);
        w.push(0);
        w
    };
    if wide[..wide.len() - 1].contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Pfad enthält ein Nullzeichen",
        ));
    }
    let threads = c_int::try_from(threads).unwrap_or(0);
    // SAFETY: `wide` ist nullterminiert und lebt bis zum Ende des Aufrufs;
    // die C++-Seite fängt alle Ausnahmen ab (kein Unwinding über FFI).
    let rc = unsafe { sys::AuRecVolumesRestore(wide.as_ptr(), threads) };
    Ok(match rc {
        1 => RecVolResult::Restored,
        0 => RecVolResult::NotRestored,
        e => RecVolResult::Error(-e),
    })
}
