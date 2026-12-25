//! The library crab: a periodic, crash-proof eater of runtime values.
//!
//! The CLI crab edits source files (with byte-exact backups). The library
//! crab never touches sources, processes or syntax at all — it eats the
//! values a host application registered with it. An eaten value simply
//! stops being available (`Crabbed::with` returns `None`), and the host
//! decides what the damaged object needs: a fallback, a respawn, a heal
//! via `restore`. Nothing here panics on the host's behalf: locks are
//! poison-tolerant and the eating itself only flips an internal state.
//!
//! ```
//! use rust_inquisitor::{Crab, CrabConfig};
//! use std::time::Duration;
//!
//! let crab = Crab::new(CrabConfig {
//!     interval: Duration::from_secs(3600),
//!     seed: 7,
//! });
//! let color = crab.guard("red");
//! assert_eq!(color.with(|c| *c), Some("red"));
//!
//! assert!(crab.bite()); // the crab eats — here, the only registered zone
//! let shown = color.with(|c| *c).unwrap_or("grey"); // damaged: fallback, no crash
//! assert_eq!(shown, "grey");
//!
//! color.restore("red"); // the host heals the object when it suits the game
//! assert_eq!(color.with(|c| *c), Some("red"));
//! ```

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How the library crab is clocked and seeded.
#[derive(Clone, Copy, Debug)]
pub struct CrabConfig {
    /// How often the background thread takes a bite.
    pub interval: Duration,
    /// Seed for the bite-target choice (0 falls back to a fixed constant —
    /// pass varied seeds from the host for varied appetites).
    pub seed: u64,
}

impl Default for CrabConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            seed: 0,
        }
    }
}

/// One registered eater: returns true when it actually ate a present value.
type Eater = Box<dyn FnMut() -> bool + Send>;

/// Value protected (and periodically nibbled) by a [`Crab`].
///
/// Wrap a field the game can survive losing — a colour, a buff, a pickup —
/// and read it through [`Crabbed::with`]: while intact you get the value,
/// once eaten you get `None` and decide the fallback yourself.
pub struct Crabbed<T> {
    state: Arc<Mutex<EatenState<T>>>,
    bites: Arc<std::sync::atomic::AtomicUsize>,
}

enum EatenState<T> {
    Present(T),
    Eaten,
}

/// Lock without ever panicking on a poisoned mutex.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Eat whatever is inside: true when a present value was eaten just now.
/// The eaten value is dropped after the lock is released.
fn eat_state<T>(state: &Arc<Mutex<EatenState<T>>>) -> bool {
    let taken = {
        let mut guard = lock(state);
        match std::mem::replace(&mut *guard, EatenState::Eaten) {
            EatenState::Present(value) => Some(value),
            EatenState::Eaten => None,
        }
    };
    let ate = taken.is_some();
    drop(taken);
    ate
}

impl<T> Crabbed<T> {
    /// Has the crab already eaten this value?
    #[must_use]
    pub fn is_eaten(&self) -> bool {
        matches!(*lock(&self.state), EatenState::Eaten)
    }

    /// Run `f` on the value while it is intact; `None` once eaten.
    #[must_use]
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let guard = lock(&self.state);
        match &*guard {
            EatenState::Present(value) => Some(f(value)),
            EatenState::Eaten => None,
        }
    }

    /// Mutable variant of [`Crabbed::with`].
    #[must_use]
    pub fn with_mut<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut guard = lock(&self.state);
        match &mut *guard {
            EatenState::Present(value) => Some(f(value)),
            EatenState::Eaten => None,
        }
    }

    /// Bite this value now: true when it was still present.
    #[must_use]
    pub fn eat(&self) -> bool {
        let ate = eat_state(&self.state);
        if ate {
            self.bites.fetch_add(1, Ordering::Relaxed);
        }
        ate
    }

    /// Put a (new) value back — healing, respawning, repainting red again.
    pub fn restore(&self, value: T) {
        let old = {
            let mut guard = lock(&self.state);
            std::mem::replace(&mut *guard, EatenState::Present(value))
        };
        drop(old);
    }
}

impl<T> Clone for Crabbed<T> {
    fn clone(&self) -> Self {
        Self {
            state: Arc::clone(&self.state),
            bites: Arc::clone(&self.bites),
        }
    }
}

impl<T> fmt::Debug for Crabbed<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_eaten() {
            write!(f, "Crabbed(eaten)")
        } else {
            write!(f, "Crabbed(present)")
        }
    }
}

/// Deterministic xorshift64* — the crab's appetite dice.
fn next_rand(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = 0x9e37_79b9_7f4a_7c15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// Take one bite out of a non-empty registry of eaters.
fn bite_locked(eaters: &mut [Eater], rng: &Mutex<u64>) -> bool {
    if eaters.is_empty() {
        return false;
    }
    let span = u64::try_from(eaters.len()).unwrap_or(u64::MAX);
    let roll = {
        let mut state = lock(rng);
        next_rand(&mut state)
    };
    let idx = usize::try_from(roll % span).unwrap_or(0);
    eaters[idx]()
}

/// The library crab itself: spawn it, register values with
/// [`Crab::guard`], and it periodically eats one of them. Stopping is
/// explicit via [`Crab::stop`] or implicit on drop.
pub struct Crab {
    eaters: Arc<Mutex<Vec<Eater>>>,
    rng: Arc<Mutex<u64>>,
    bites: Arc<std::sync::atomic::AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Crab {
    /// Wake the crab: starts the background thread immediately.
    #[must_use]
    pub fn new(config: CrabConfig) -> Self {
        let interval = if config.interval.is_zero() {
            Duration::from_millis(1)
        } else {
            config.interval
        };
        let eaters: Arc<Mutex<Vec<Eater>>> = Arc::new(Mutex::new(Vec::new()));
        let rng = Arc::new(Mutex::new(config.seed));
        let bites = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_eaters = Arc::clone(&eaters);
        let thread_rng = Arc::clone(&rng);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let mut due = Instant::now() + interval;
            while !thread_stop.load(Ordering::Relaxed) {
                let now = Instant::now();
                if now >= due {
                    {
                        let mut registry = lock(&thread_eaters);
                        bite_locked(&mut registry, &thread_rng);
                    }
                    due = Instant::now() + interval;
                    continue;
                }
                let remaining = due - now;
                thread::sleep(remaining.min(Duration::from_millis(10)));
            }
        });
        Self {
            eaters,
            rng,
            bites,
            stop,
            handle: Some(handle),
        }
    }

    /// Register a value under the crab's protection (such as it is).
    /// The zone stays readable until the crab grows hungry.
    pub fn guard<T: Send + 'static>(&self, value: T) -> Crabbed<T> {
        let state = Arc::new(Mutex::new(EatenState::Present(value)));
        let weak: Weak<Mutex<EatenState<T>>> = Arc::downgrade(&state);
        let bites = Arc::clone(&self.bites);
        let eater: Eater = Box::new(move || {
            let Some(shared) = weak.upgrade() else {
                return false;
            };
            let ate = eat_state(&shared);
            if ate {
                bites.fetch_add(1, Ordering::Relaxed);
            }
            ate
        });
        lock(&self.eaters).push(eater);
        Crabbed {
            state,
            bites: Arc::clone(&self.bites),
        }
    }

    /// Take one bite right now (synchronously): true when a present value
    /// was eaten. The periodic thread uses the same bite.
    #[must_use]
    pub fn bite(&self) -> bool {
        let mut registry = lock(&self.eaters);
        bite_locked(&mut registry, &self.rng)
    }

    /// Number of values registered so far (eaten ones included).
    #[must_use]
    pub fn zones(&self) -> usize {
        lock(&self.eaters).len()
    }

    /// How many values the crab has successfully eaten so far.
    #[must_use]
    pub fn bites(&self) -> usize {
        self.bites.load(Ordering::Relaxed)
    }

    /// Shut the crab down and wait for its thread to finish.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Crab {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_bite_fallback_and_restore() {
        let crab = Crab::new(CrabConfig {
            interval: Duration::from_secs(3600),
            seed: 7,
        });
        let color = crab.guard("red");
        assert_eq!(color.with(|c| *c), Some("red"));
        assert!(!color.is_eaten());
        assert!(crab.bite(), "the only zone gets eaten");
        assert!(color.is_eaten());
        assert_eq!(color.with(|c| *c), None);
        assert_eq!(crab.bites(), 1);
        color.restore("green");
        assert_eq!(color.with(|c| *c), Some("green"));
        assert!(!color.is_eaten());
    }

    #[test]
    fn eat_is_idempotent_and_bite_reaches_every_zone() {
        let crab = Crab::new(CrabConfig {
            interval: Duration::from_secs(3600),
            seed: 3,
        });
        let first = crab.guard(1_u32);
        let second = crab.guard(2_u32);
        assert!(first.eat());
        assert!(!first.eat(), "already eaten stays eaten");
        for _ in 0..50 {
            if second.is_eaten() {
                break;
            }
            let _ = crab.bite();
        }
        assert!(second.is_eaten());
        assert_eq!(crab.zones(), 2);
        assert_eq!(crab.bites(), 2);
        first.restore(10);
        assert_eq!(
            first.with_mut(|v| {
                *v += 5;
                *v
            }),
            Some(15)
        );
        let cloned = first.clone();
        assert_eq!(cloned.with(|v| *v), Some(15));
    }

    #[test]
    fn thread_eats_periodically_without_crashing() {
        let crab = Crab::new(CrabConfig {
            interval: Duration::from_millis(10),
            seed: 9,
        });
        let zone = crab.guard("red");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !zone.is_eaten() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(zone.is_eaten(), "the thread should have bitten by now");
        assert_eq!(zone.with(|v| *v), None);
    }
}
