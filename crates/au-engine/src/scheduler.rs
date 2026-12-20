//! Auswahl der nächsten Jobs (reine Logik, ohne Zustandsmaschine).
//!
//! Regeln:
//! * Höchstens `max_parallel` Jobs insgesamt; globale Pause startet nichts.
//! * Ordner pausiert bzw. Set pausiert ⇒ nicht starten.
//! * [`QueueMode::Serial`]: höchstens ein Job je Ordner.
//! * [`QueueMode::Parallel`]: beliebig viele je Ordner (bis zum globalen Limit).
//! * [`QueueMode::WaitForIdle`]: nur starten, wenn gerade kein Job läuft;
//!   danach startet in diesem Durchgang nichts weiter.
//! * Fairness (Alterung): Wartet ein `WaitForIdle`-Set länger als
//!   [`Load::idle_starvation`], startet nichts anderes mehr, bis das System
//!   leer ist; dann startet dieses Set. So verhungert es nicht hinter einem
//!   steten Strom paralleler Jobs.
//! * Netzwerk-Freigaben: höchstens [`Load::max_per_share`] Jobs je
//!   Freigabe (Quelle oder Ziel), damit SMB-Verbindungen nicht überlastet
//!   werden.
//! * Reihenfolge: aufsteigende `priority`, bei Gleichstand innere Archive
//!   zuerst, dann manuelle Reihenfolge `order`, dann Entdeckung `seq`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use au_core::config::QueueMode;
use au_core::ids::{InputDirId, VolumeSetId};

/// Ein startbereites Set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Set.
    pub set: VolumeSetId,
    /// Eingangsordner.
    pub input: InputDirId,
    /// Kleinere Werte zuerst (vom Benutzer gesetzt, Standard 0).
    pub priority: i32,
    /// Inneres Archiv (bei gleicher Priorität vor äußeren Sets).
    pub nested: bool,
    /// Manuelle Reihenfolge innerhalb gleicher Priorität (kleiner zuerst).
    pub order: u64,
    /// Entdeckungsreihenfolge.
    pub seq: u64,
    /// Wie lange das Set schon startbereit wartet.
    pub waiting: Duration,
    /// Netzwerk-Freigaben, die der Job berührt (Quelle/Ziel).
    pub shares: Vec<PathBuf>,
    /// Queue-Modus des Ordners.
    pub queue_mode: QueueMode,
    /// Ordner pausiert.
    pub input_paused: bool,
    /// Set pausiert.
    pub set_paused: bool,
}

/// Aktuelle Auslastung.
#[derive(Debug, Clone, Default)]
pub struct Load {
    /// Globale Obergrenze.
    pub max_parallel: usize,
    /// Globale Pause.
    pub global_paused: bool,
    /// Laufende Jobs je Ordner.
    pub running: HashMap<InputDirId, usize>,
    /// Ab dieser Wartezeit wird ein `WaitForIdle`-Set bevorzugt; `None` = nie.
    pub idle_starvation: Option<Duration>,
    /// Laufende Jobs je Netzwerk-Freigabe.
    pub running_shares: HashMap<PathBuf, usize>,
    /// Höchstens so viele Jobs je Freigabe; `0` = unbegrenzt.
    pub max_per_share: usize,
}

impl Load {
    /// Laufende Jobs insgesamt.
    pub fn total(&self) -> usize {
        self.running.values().sum()
    }
}

/// Sortierschlüssel der Warteschlange (kleiner = früher).
pub fn queue_key(priority: i32, nested: bool, order: u64, seq: u64) -> (i32, bool, u64, u64) {
    (priority, !nested, order, seq)
}

/// Wählt die zu startenden Sets in Startreihenfolge.
pub fn pick(cands: &[Candidate], load: &Load) -> Vec<VolumeSetId> {
    if load.global_paused {
        return Vec::new();
    }
    let mut order: Vec<&Candidate> = cands
        .iter()
        .filter(|c| !c.input_paused && !c.set_paused)
        .collect();
    order.sort_by_key(|c| queue_key(c.priority, c.nested, c.order, c.seq));
    let mut total = load.total();
    // Alterung: ein lange wartendes WaitForIdle-Set lässt das System leerlaufen.
    if let Some(limit) = load.idle_starvation {
        let starving = order
            .iter()
            .filter(|c| c.queue_mode == QueueMode::WaitForIdle && c.waiting >= limit)
            .max_by_key(|c| c.waiting);
        if let Some(c) = starving {
            return if total == 0 { vec![c.set] } else { Vec::new() };
        }
    }
    let mut running = load.running.clone();
    let mut shares = load.running_shares.clone();
    let mut out = Vec::new();
    for c in order {
        if total >= load.max_parallel.max(1) {
            break;
        }
        let here = running.get(&c.input).copied().unwrap_or(0);
        let ok = match c.queue_mode {
            QueueMode::Parallel => true,
            QueueMode::Serial => here == 0,
            QueueMode::WaitForIdle => total == 0,
        };
        let share_full = load.max_per_share > 0
            && c.shares
                .iter()
                .any(|s| shares.get(s).copied().unwrap_or(0) >= load.max_per_share);
        if !ok || share_full {
            continue;
        }
        for s in &c.shares {
            *shares.entry(s.clone()).or_default() += 1;
        }
        out.push(c.set);
        *running.entry(c.input).or_default() += 1;
        total += 1;
        if c.queue_mode == QueueMode::WaitForIdle {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(input: InputDirId, seq: u64, mode: QueueMode) -> Candidate {
        Candidate {
            set: VolumeSetId::new(),
            input,
            priority: 0,
            nested: false,
            order: seq,
            seq,
            waiting: Duration::ZERO,
            shares: Vec::new(),
            queue_mode: mode,
            input_paused: false,
            set_paused: false,
        }
    }

    fn load(max: usize) -> Load {
        Load {
            max_parallel: max,
            ..Default::default()
        }
    }

    #[test]
    fn serial_one_per_input_parallel_up_to_limit() {
        let a = InputDirId::new();
        let b = InputDirId::new();
        let c = vec![
            cand(a, 1, QueueMode::Serial),
            cand(a, 2, QueueMode::Serial),
            cand(b, 3, QueueMode::Parallel),
            cand(b, 4, QueueMode::Parallel),
            cand(b, 5, QueueMode::Parallel),
        ];
        let p = pick(&c, &load(3));
        assert_eq!(p, [c[0].set, c[2].set, c[3].set]);
        let mut l = load(10);
        l.running.insert(a, 1);
        let p = pick(&c, &l);
        assert_eq!(p, [c[2].set, c[3].set, c[4].set]);
    }

    #[test]
    fn pauses_and_global_pause() {
        let a = InputDirId::new();
        let mut c = vec![
            cand(a, 1, QueueMode::Parallel),
            cand(a, 2, QueueMode::Parallel),
        ];
        c[0].set_paused = true;
        assert_eq!(pick(&c, &load(5)), [c[1].set]);
        c[1].input_paused = true;
        assert!(pick(&c, &load(5)).is_empty());
        let mut l = load(5);
        l.global_paused = true;
        assert!(pick(&[cand(a, 1, QueueMode::Parallel)], &l).is_empty());
    }

    #[test]
    fn wait_for_idle() {
        let a = InputDirId::new();
        let b = InputDirId::new();
        let c = vec![
            cand(a, 1, QueueMode::WaitForIdle),
            cand(b, 2, QueueMode::Parallel),
        ];
        // leer ⇒ WaitForIdle startet allein
        assert_eq!(pick(&c, &load(4)), [c[0].set]);
        // etwas läuft ⇒ WaitForIdle wartet, andere laufen
        let mut l = load(4);
        l.running.insert(b, 1);
        assert_eq!(pick(&c, &l), [c[1].set]);
    }

    #[test]
    fn priority_before_seq() {
        let a = InputDirId::new();
        let mut c = vec![cand(a, 1, QueueMode::Serial), cand(a, 2, QueueMode::Serial)];
        c[1].priority = -1;
        assert_eq!(pick(&c, &load(4)), [c[1].set]);
    }

    #[test]
    fn nested_first_then_manual_order() {
        let a = InputDirId::new();
        let mut c = vec![
            cand(a, 1, QueueMode::Parallel),
            cand(a, 2, QueueMode::Parallel),
            cand(a, 3, QueueMode::Parallel),
        ];
        // manuell: Set 3 vor Set 1
        c[2].order = 0;
        assert_eq!(pick(&c, &load(1)), [c[2].set]);
        // inneres Archiv bei gleicher Priorität zuerst
        c[1].nested = true;
        assert_eq!(pick(&c, &load(1)), [c[1].set]);
        // höhere Priorität schlägt inneres Archiv
        c[0].priority = -5;
        assert_eq!(pick(&c, &load(1)), [c[0].set]);
    }

    #[test]
    fn wait_for_idle_ages_and_drains() {
        let a = InputDirId::new();
        let b = InputDirId::new();
        let mut c = vec![
            cand(a, 1, QueueMode::WaitForIdle),
            cand(b, 2, QueueMode::Parallel),
        ];
        let mut l = load(4);
        l.idle_starvation = Some(Duration::from_secs(60));
        l.running.insert(b, 1);
        // noch jung: andere laufen weiter
        c[0].waiting = Duration::from_secs(10);
        assert_eq!(pick(&c, &l), [c[1].set]);
        // gealtert: nichts Neues starten, bis das System leer ist
        c[0].waiting = Duration::from_secs(61);
        assert!(pick(&c, &l).is_empty());
        l.running.clear();
        assert_eq!(pick(&c, &l), [c[0].set]);
        // pausiert zählt nicht
        c[0].set_paused = true;
        l.running.insert(b, 1);
        assert_eq!(pick(&c, &l), [c[1].set]);
    }

    #[test]
    fn limit_per_network_share() {
        let a = InputDirId::new();
        let share = PathBuf::from(r"\\nas\downloads");
        let mut c = vec![
            cand(a, 1, QueueMode::Parallel),
            cand(a, 2, QueueMode::Parallel),
            cand(a, 3, QueueMode::Parallel),
        ];
        c[0].shares = vec![share.clone()];
        c[1].shares = vec![share.clone()];
        let mut l = load(4);
        l.max_per_share = 1;
        assert_eq!(pick(&c, &l), [c[0].set, c[2].set]);
        l.running_shares.insert(share.clone(), 1);
        assert_eq!(pick(&c, &l), [c[2].set]);
        l.max_per_share = 0;
        assert_eq!(pick(&c, &l).len(), 3);
    }
}
