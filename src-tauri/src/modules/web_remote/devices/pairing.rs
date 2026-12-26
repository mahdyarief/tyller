//! The one-time pairing code.

use super::*;

/// `A-Z2-9` without the characters people confuse: no I, O, 0 or 1.
pub(super) const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub const CODE_LEN: usize = 6;

pub const PAIRING_TTL: Duration = Duration::from_secs(10 * 60);

pub const PAIRING_ATTEMPTS: u32 = 5;

/// How many pairing codes can be open at the same time.
pub const PAIRING_OPEN_CODES: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum PairError {
    NotStarted,
    NotReady,
    Expired,
    TooManyAttempts,
    Wrong,
}

impl PairError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotStarted => "No pairing is in progress.",
            Self::NotReady => "Tyller is still starting. Try this code again in a moment.",
            Self::Expired => "That pairing code expired. Start pairing again.",
            Self::TooManyAttempts => "Too many attempts. Start pairing again.",
            Self::Wrong => "That code is not right.",
        }
    }
}

struct Pending {
    code: String,
    expires: Instant,
    /// The seeded QA fixture code: `start()` (a fresh desktop code) must
    /// never reset the wrong-attempt counter past it or push it out.
    seeded: bool,
    /// First-device code from a headless host: grants full access if no
    /// stored device already holds it when the code is used.
    full: bool,
}

#[derive(Default)]
struct Open {
    codes: Vec<Pending>,
    /// Wrong answers since the last code was made, across every open code.
    attempts: u32,
}

/// Several one-time codes can be open at once, so more than one device can
/// pair without a restart. Wrong answers are counted across all of them, and
/// too many end every open code.
#[derive(Default)]
pub struct Pairing {
    open: Mutex<Open>,
}

impl Pairing {
    /// Makes a new code. Earlier codes keep working until they expire, are
    /// used, or are pushed out by newer ones past `PAIRING_OPEN_CODES`.
    pub fn start(&self) -> String {
        self.issue(false)
    }

    /// Makes a first-device code for a headless host; using it grants full
    /// access and every existing Space only while no device has full access.
    pub fn start_full(&self) -> String {
        self.issue(true)
    }

    fn issue(&self, full: bool) -> String {
        let code = self.new_code();
        let mut open = self.open.lock().unwrap();
        let now = Instant::now();
        open.codes.retain(|entry| entry.expires > now);
        while open.codes.len() >= PAIRING_OPEN_CODES {
            // A seeded QA code is never the one pushed out by newer codes.
            match open.codes.iter().position(|entry| !entry.seeded) {
                Some(pos) => {
                    open.codes.remove(pos);
                }
                None => break,
            }
        }
        open.codes.push(Pending {
            code: code.clone(),
            expires: now + PAIRING_TTL,
            seeded: false,
            full,
        });
        open.attempts = 0;
        code
    }

    /// Seeds one known code (QA fixture only). The code must be exactly
    /// `CODE_LEN` characters from `CODE_ALPHABET` after normalization;
    /// anything else is refused so a mistyped fixture cannot silently
    /// widen the surface. Seeded codes expire and are consumed exactly
    /// like codes from [`Self::start`].
    pub fn seed(&self, code: &str) -> bool {
        // Deliberately stricter than consume: the fixture must name exactly
        // one 6-char alphabet code, never a longer string silently cut down.
        let filtered: String = code
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if filtered.len() != CODE_LEN || !filtered.bytes().all(|byte| CODE_ALPHABET.contains(&byte))
        {
            return false;
        }
        let normalized = filtered;
        let mut open = self.open.lock().unwrap();
        let now = Instant::now();
        open.codes.retain(|entry| entry.expires > now);
        if open.codes.iter().any(|entry| entry.code == normalized) {
            return true;
        }
        while open.codes.len() >= PAIRING_OPEN_CODES {
            match open.codes.iter().position(|entry| !entry.seeded) {
                Some(pos) => {
                    open.codes.remove(pos);
                }
                None => break,
            }
        }
        open.codes.push(Pending {
            code: normalized,
            expires: now + PAIRING_TTL,
            seeded: true,
            full: false,
        });
        true
    }

    /// Answers a code once, and only while it is fresh and the wrong-attempt
    /// limit has not been reached. Returns whether the code was a full one.
    /// A full code stays open until the host has at least one Space.
    pub fn consume(&self, code: &str, has_spaces: bool) -> Result<bool, PairError> {
        let mut open = self.open.lock().unwrap();
        let now = Instant::now();
        let before = open.codes.len();
        open.codes.retain(|entry| entry.expires > now);
        if open.codes.is_empty() {
            return Err(if before > 0 {
                PairError::Expired
            } else {
                PairError::NotStarted
            });
        }
        if open.attempts >= PAIRING_ATTEMPTS {
            open.codes.clear();
            return Err(PairError::TooManyAttempts);
        }
        let entered = normalize_code(code);
        // Compare against every code so the time taken does not say which matched.
        let mut matched = None;
        for (index, entry) in open.codes.iter().enumerate() {
            if constant_time_eq(&entry.code, &entered) && matched.is_none() {
                matched = Some(index);
            }
        }
        match matched {
            Some(index) => {
                let full = open.codes[index].full;
                if full && !has_spaces {
                    return Err(PairError::NotReady);
                }
                open.codes.remove(index);
                Ok(full)
            }
            None => {
                open.attempts += 1;
                Err(PairError::Wrong)
            }
        }
    }

    #[cfg(test)]
    pub(super) fn expire(&self) {
        let past = Instant::now() - Duration::from_secs(1);
        for entry in self.open.lock().unwrap().codes.iter_mut() {
            entry.expires = past;
        }
    }

    fn new_code(&self) -> String {
        let mut bytes = [0u8; CODE_LEN];
        if getrandom::fill(&mut bytes).is_err() {
            log::error!("getrandom failed for a pairing code; falling back to time");
            let seed = now();
            for (index, byte) in bytes.iter_mut().enumerate() {
                *byte = (seed >> (index * 8)) as u8;
            }
        }
        bytes
            .iter()
            .map(|byte| CODE_ALPHABET[*byte as usize % CODE_ALPHABET.len()] as char)
            .collect()
    }
}

/// People type codes in either case, sometimes with spaces or dashes.
pub(crate) fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .take(CODE_LEN)
        .collect()
}
