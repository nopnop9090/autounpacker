//! Kooperativer Abbruch.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Abbruch-Signal, billig klonbar und threadsicher.
///
/// Backends prüfen das Token zwischen Datenblöcken; ein gesetztes Token
/// beendet das Entpacken mit [`crate::FormatError::Cancelled`].
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// Neues, nicht gesetztes Token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fordert den Abbruch an.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Wurde der Abbruch angefordert?
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_state() {
        let a = CancelToken::new();
        let b = a.clone();
        assert!(!b.is_cancelled());
        a.cancel();
        assert!(b.is_cancelled());
    }
}
