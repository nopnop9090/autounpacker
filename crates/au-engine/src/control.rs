//! Pausen und Abbruch für laufende Jobs.
//!
//! Jede Ebene (global, Eingangsordner, VolumeSet) hat ein [`PauseGate`]. Ein
//! laufender Job prüft zwischen zwei Datenblöcken alle Gates seiner Ebenen
//! ([`JobControl::checkpoint`]) und schläft, solange eines davon geschlossen
//! ist. Ein Job wird durch eine Pause also angehalten, nicht abgebrochen.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use au_formats::CancelToken;

/// Wie oft ein pausierter Job auf Abbruch prüft.
const PAUSE_POLL: Duration = Duration::from_millis(100);

/// Pausen-Schalter einer Ebene.
#[derive(Debug, Default)]
pub struct PauseGate {
    paused: Mutex<bool>,
    cv: Condvar,
}

impl PauseGate {
    /// Neues, offenes Gate hinter einem `Arc`.
    pub fn shared(paused: bool) -> Arc<Self> {
        Arc::new(Self {
            paused: Mutex::new(paused),
            cv: Condvar::new(),
        })
    }

    /// Pausiert bzw. setzt fort.
    pub fn set_paused(&self, paused: bool) {
        let mut p = self.paused.lock().unwrap_or_else(|e| e.into_inner());
        *p = paused;
        self.cv.notify_all();
    }

    /// Ist das Gate geschlossen?
    pub fn is_paused(&self) -> bool {
        *self.paused.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wartet höchstens `timeout`, solange pausiert ist. `true`, wenn offen.
    fn wait_open(&self, timeout: Duration) -> bool {
        let p = self.paused.lock().unwrap_or_else(|e| e.into_inner());
        if !*p {
            return true;
        }
        let (p, _) = self
            .cv
            .wait_timeout_while(p, timeout, |p| *p)
            .unwrap_or_else(|e| e.into_inner());
        !*p
    }
}

/// Steuerung eines laufenden Jobs: Pausen-Gates aller Ebenen und Abbruch.
#[derive(Debug, Clone, Default)]
pub struct JobControl {
    gates: Vec<Arc<PauseGate>>,
    cancel: CancelToken,
}

impl JobControl {
    /// Steuerung über die angegebenen Gates mit neuem Abbruch-Token.
    pub fn new(gates: Vec<Arc<PauseGate>>) -> Self {
        Self {
            gates,
            cancel: CancelToken::new(),
        }
    }

    /// Abbruch-Token (für die Backends).
    pub fn cancel_token(&self) -> &CancelToken {
        &self.cancel
    }

    /// Fordert den Abbruch an.
    pub fn cancel(&self) {
        self.cancel.cancel();
        // Schlafende Jobs wecken.
        for g in &self.gates {
            g.cv.notify_all();
        }
    }

    /// Abbruch angefordert?
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Ist mindestens eine Ebene pausiert?
    pub fn is_paused(&self) -> bool {
        self.gates.iter().any(|g| g.is_paused())
    }

    /// Blockiert, solange eine Ebene pausiert ist. `false` bei Abbruch.
    pub fn checkpoint(&self) -> bool {
        loop {
            if self.is_cancelled() {
                return false;
            }
            match self.gates.iter().find(|g| g.is_paused()) {
                None => return true,
                Some(g) => {
                    g.wait_open(PAUSE_POLL);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn open_gates_pass() {
        let c = JobControl::new(vec![PauseGate::shared(false), PauseGate::shared(false)]);
        assert!(c.checkpoint());
        assert!(!c.is_paused());
    }

    #[test]
    fn paused_blocks_until_resumed() {
        let g = PauseGate::shared(true);
        let c = JobControl::new(vec![PauseGate::shared(false), g.clone()]);
        assert!(c.is_paused());
        let g2 = g.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            g2.set_paused(false);
        });
        let start = Instant::now();
        assert!(c.checkpoint());
        assert!(start.elapsed() >= Duration::from_millis(100));
        t.join().unwrap();
    }

    #[test]
    fn cancel_releases_paused_job() {
        let c = JobControl::new(vec![PauseGate::shared(true)]);
        let c2 = c.clone();
        let t = std::thread::spawn(move || c2.checkpoint());
        std::thread::sleep(Duration::from_millis(50));
        c.cancel();
        assert!(!t.join().unwrap());
        assert!(c.cancel_token().is_cancelled());
    }
}
