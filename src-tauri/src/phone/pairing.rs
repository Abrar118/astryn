//! One-time 8-digit pairing codes for linking a phone.

// Used by the phone server added in the next step.
#![allow(dead_code)]

use std::sync::Mutex;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

const CODE_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_WRONG_TRIES: u8 = 5;
const CODE_MODULUS: u32 = 100_000_000;
const REJECT_AT: u32 = 4_200_000_000;

struct Code {
    hash: [u8; 32],
    created_at: Instant,
    wrong_tries: u8,
}

#[derive(Default)]
pub struct Pairing {
    inner: Mutex<Option<Code>>,
}

impl Pairing {
    /// Generates a new 8-digit pairing code, replacing any older code.
    pub fn start(&self, now: Instant) -> Option<String> {
        let digits = random_code()?;
        let hash = digest(&digits);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(Code {
            hash,
            created_at: now,
            wrong_tries: 0,
        });
        Some(digits)
    }

    /// Drops the active pairing code, if any.
    pub fn cancel(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }

    /// Checks a submitted pairing code in constant time.
    ///
    /// A matching code is consumed. An expired code or the 5th wrong try drops it.
    pub fn redeem(&self, given: &str, now: Instant) -> bool {
        let given_hash = digest(given);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(code) = guard.as_mut() else {
            return false;
        };
        if now.saturating_duration_since(code.created_at) >= CODE_TTL {
            *guard = None;
            return false;
        }
        if same_hash(&code.hash, &given_hash) {
            *guard = None;
            return true;
        }
        code.wrong_tries += 1;
        if code.wrong_tries >= MAX_WRONG_TRIES {
            *guard = None;
        }
        false
    }
}

fn random_code() -> Option<String> {
    let mut buf = [0u8; 4];
    loop {
        getrandom::fill(&mut buf).ok()?;
        let n = u32::from_le_bytes(buf);
        if n < REJECT_AT {
            return Some(format!("{:08}", n % CODE_MODULUS));
        }
    }
}

fn digest(value: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(value.as_bytes()));
    out
}

fn same_hash(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::thread;

    use super::*;

    #[test]
    fn generated_codes_are_eight_ascii_digits() {
        let pairing = Pairing::default();
        let now = Instant::now();
        for _ in 0..32 {
            let code = pairing.start(now).unwrap();
            assert_eq!(code.len(), 8);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn missing_and_cancelled_codes_fail() {
        let pairing = Pairing::default();
        let now = Instant::now();
        assert!(!pairing.redeem("12345678", now));

        let code = pairing.start(now).unwrap();
        pairing.cancel();
        assert!(!pairing.redeem(&code, now));
    }

    #[test]
    fn expired_code_fails_and_is_dropped() {
        let pairing = Pairing::default();
        let start = Instant::now();
        let code = pairing.start(start).unwrap();
        assert!(!pairing.redeem(&code, start + CODE_TTL));
        // Once expired and dropped, even an earlier instant cannot redeem it.
        assert!(!pairing.redeem(&code, start));

        let fresh = pairing.start(start).unwrap();
        assert!(pairing.redeem(&fresh, start + CODE_TTL - Duration::from_secs(1)));
    }

    #[test]
    fn reused_code_fails() {
        let pairing = Pairing::default();
        let now = Instant::now();
        let code = pairing.start(now).unwrap();
        assert!(pairing.redeem(&code, now));
        assert!(!pairing.redeem(&code, now));
    }

    #[test]
    fn replaced_code_invalidates_older_code() {
        let pairing = Pairing::default();
        let now = Instant::now();
        let first = pairing.start(now).unwrap();
        let second = pairing.start(now).unwrap();
        if first != second {
            assert!(!pairing.redeem(&first, now));
        }
        assert!(pairing.redeem(&second, now));
    }

    #[test]
    fn five_wrong_tries_drop_the_code_and_block_the_right_one() {
        let pairing = Pairing::default();
        let now = Instant::now();
        let code = pairing.start(now).unwrap();
        let wrong = if code == "00000000" {
            "00000001"
        } else {
            "00000000"
        };

        for _ in 0..4 {
            assert!(!pairing.redeem(wrong, now));
        }
        assert!(pairing.redeem(&code, now));

        let code2 = pairing.start(now).unwrap();
        let wrong2 = if code2 == "00000000" {
            "00000001"
        } else {
            "00000000"
        };
        for _ in 0..5 {
            assert!(!pairing.redeem(wrong2, now));
        }
        assert!(!pairing.redeem(&code2, now));
    }

    #[test]
    fn eight_threads_redeem_one_code_and_exactly_one_wins() {
        let pairing = Arc::new(Pairing::default());
        let barrier = Arc::new(Barrier::new(8));
        let now = Instant::now();
        let code = pairing.start(now).unwrap();

        let handles: Vec<_> = (0..8)
            .map(|_| {
                let pairing = Arc::clone(&pairing);
                let barrier = Arc::clone(&barrier);
                let code = code.clone();
                thread::spawn(move || {
                    barrier.wait();
                    pairing.redeem(&code, now)
                })
            })
            .collect();

        let wins = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|won| *won)
            .count();
        assert_eq!(wins, 1);
    }
}
