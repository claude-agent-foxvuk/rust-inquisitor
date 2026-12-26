//! The library crab: a periodic, crash-proof eater of runtime values.
//!
//! The CLI crab edits source files (with byte-exact backups). The library
//! crab never touches sources, processes or syntax at all — it eats the
//! values a host application registered with it. An eaten value simply
//! stops being available (`Crabbed::with` returns `None`), and the host
//! decides what the damaged object needs: a fallback, a respawn, a heal
//! via `restore`. Zones registered with [`Crab::guard_replace`] follow
//! the second appetite instead: a bite does not empty them, it secretly
//! swaps the value for whatever the host's replacer closure returns —
//! reads keep succeeding, with the wrong value inside. Nothing here
//! panics on the host's behalf: locks are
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

/// Host-supplied swapper for replace-mode zones: old value in, fresh
/// random roll alongside, replacement value out.
type Replacer<T> = Box<dyn FnMut(&T, u64) -> T + Send>;

/// Value protected (and periodically nibbled) by a [`Crab`].
///
/// Wrap a field the game can survive losing — a colour, a buff, a pickup —
/// and read it through [`Crabbed::with`]: while intact you get the value,
/// once eaten you get `None` and decide the fallback yourself. Zones
/// registered via [`Crab::guard_replace`] instead get secretly swapped
/// on each bite: `with` keeps answering, with the wrong value.
pub struct Crabbed<T> {
    state: Arc<Mutex<EatenState<T>>>,
    replacer: Arc<Mutex<Option<Replacer<T>>>>,
    bites: Arc<std::sync::atomic::AtomicUsize>,
    rng: Arc<Mutex<u64>>,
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

/// Bite a slot according to its mode: eat-mode slots lose the value,
/// replace-mode slots swap it via the replacer (old value + roll in,
/// replacement out). True when a present value was bitten. A replacer
/// that panics is caught — the value stays put and the bite counts as
/// missed, so no thread dies on the host's behalf. The eaten or replaced
/// old value is dropped after the locks are released.
fn bite_slot<T>(
    state: &Arc<Mutex<EatenState<T>>>,
    replacer: &Arc<Mutex<Option<Replacer<T>>>>,
    roll: u64,
) -> bool {
    let mut state_guard = lock(state);
    if matches!(*state_guard, EatenState::Eaten) {
        return false;
    }
    let mut replacer_guard = lock(replacer);
    if let Some(replace) = replacer_guard.as_mut() {
        let EatenState::Present(old) = &*state_guard else {
            return false;
        };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| replace(old, roll)));
        match outcome {
            Ok(new) => {
                let old_taken = std::mem::replace(&mut *state_guard, EatenState::Present(new));
                drop(replacer_guard);
                drop(state_guard);
                drop(old_taken);
                true
            }
            Err(_) => false,
        }
    } else {
        drop(replacer_guard);
        let taken = std::mem::replace(&mut *state_guard, EatenState::Eaten);
        drop(state_guard);
        drop(taken);
        true
    }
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

    /// Statement-style mutation: run `f` on the value while it is intact,
    /// do nothing once eaten. Returns nothing, so `v.edit(|x| *x += 1)`
    /// as a plain statement is warning-free — unlike `with_mut`, whose
    /// result must be used and would be flagged (and a strict wrapper
    /// escalated) when discarded.
    pub fn edit(&self, f: impl FnOnce(&mut T)) {
        let mut guard = lock(&self.state);
        if let EatenState::Present(value) = &mut *guard {
            f(value);
        }
    }

    /// Bite this value now, whatever its mode: eat-mode zones lose the
    /// value, replace-mode zones swap it (see [`Crab::guard_replace`]).
    /// True when a present value was bitten.
    #[must_use]
    pub fn eat(&self) -> bool {
        let roll = {
            let mut rng = lock(&self.rng);
            next_rand(&mut rng)
        };
        let bit = bite_slot(&self.state, &self.replacer, roll);
        if bit {
            self.bites.fetch_add(1, Ordering::Relaxed);
        }
        bit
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
            replacer: Arc::clone(&self.replacer),
            bites: Arc::clone(&self.bites),
            rng: Arc::clone(&self.rng),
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
    /// The zone stays readable until the crab grows hungry — then it is
    /// eaten outright (see [`Crab::guard_replace`] for the swap mode).
    pub fn guard<T: Send + 'static>(&self, value: T) -> Crabbed<T> {
        self.register(value, None)
    }

    /// Register a value in replace mode: bites do not empty this zone,
    /// they secretly swap the value. On each bite the `replace` closure
    /// receives the old value and a fresh random roll from the crab's
    /// dice, and its return value becomes the new one — so
    /// [`Crabbed::with`] keeps answering `Some(..)` with the wrong value
    /// inside, and `is_eaten()` stays false. Map the roll however you
    /// like (`|_old, roll| i32::try_from(roll % 900).unwrap_or(0) + 100`); the closure runs
    /// under the slot lock, so it must not call back into the same slot,
    /// and a panicking closure is caught (value untouched, bite missed).
    /// `restore` heals the zone once the host notices the damage.
    ///
    /// ```
    /// use rust_inquisitor::{Crab, CrabConfig};
    /// use std::time::Duration;
    ///
    /// let crab = Crab::new(CrabConfig {
    ///     interval: Duration::from_secs(3600),
    ///     seed: 7,
    /// });
    /// let score = crab.guard_replace(100_i32, |_old, roll| i32::try_from(roll % 900).unwrap_or(0) + 100);
    /// assert!(crab.bite());
    /// assert!(!score.is_eaten(), "swapped, not eaten");
    /// let now = score.with(|v| *v).expect("corrupted, not gone");
    /// assert!((100..1000).contains(&now));
    /// ```
    pub fn guard_replace<T: Send + 'static>(
        &self,
        value: T,
        replace: impl FnMut(&T, u64) -> T + Send + 'static,
    ) -> Crabbed<T> {
        self.register(value, Some(Box::new(replace)))
    }

    /// Shared registration path for both appetites.
    fn register<T: Send + 'static>(&self, value: T, replacer: Option<Replacer<T>>) -> Crabbed<T> {
        let state = Arc::new(Mutex::new(EatenState::Present(value)));
        let replacer_slot = Arc::new(Mutex::new(replacer));
        let weak_state: Weak<Mutex<EatenState<T>>> = Arc::downgrade(&state);
        let weak_replacer: Weak<Mutex<Option<Replacer<T>>>> = Arc::downgrade(&replacer_slot);
        let bites = Arc::clone(&self.bites);
        let rng = Arc::clone(&self.rng);
        let eater: Eater = Box::new(move || {
            let (Some(shared_state), Some(shared_replacer)) =
                (weak_state.upgrade(), weak_replacer.upgrade())
            else {
                return false;
            };
            let roll = {
                let mut state = lock(&rng);
                next_rand(&mut state)
            };
            let bit = bite_slot(&shared_state, &shared_replacer, roll);
            if bit {
                bites.fetch_add(1, Ordering::Relaxed);
            }
            bit
        });
        lock(&self.eaters).push(eater);
        Crabbed {
            state,
            replacer: replacer_slot,
            bites: Arc::clone(&self.bites),
            rng: Arc::clone(&self.rng),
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
    fn edit_mutates_present_and_ignores_eaten() {
        let crab = Crab::new(CrabConfig {
            interval: Duration::from_secs(3600),
            seed: 5,
        });
        let v = crab.guard(1_u32);
        v.edit(|x| *x += 1);
        assert_eq!(v.with(|x| *x), Some(2));
        assert!(v.eat());
        v.edit(|x| *x += 1);
        assert_eq!(v.with(|x| *x), None);
    }

    #[test]
    fn replace_mode_swaps_value_and_stays_present() {
        let crab = Crab::new(CrabConfig {
            interval: Duration::from_secs(3600),
            seed: 7,
        });
        let score = crab.guard_replace(100_i32, |_old, roll| {
            i32::try_from(roll % 900).unwrap_or(0) + 100
        });
        assert!(crab.bite());
        assert!(!score.is_eaten(), "swapped, not eaten");
        let now = score.with(|v| *v).expect("corrupted, not gone");
        assert!((100..1000).contains(&now), "roll-mapped replacement");
        assert_eq!(crab.bites(), 1);
    }

    #[test]
    fn replace_mode_eat_swaps_and_replacer_sees_old_value() {
        let crab = Crab::new(CrabConfig {
            interval: Duration::from_secs(3600),
            seed: 5,
        });
        let counter = crab.guard_replace(0_i32, |old, _roll| old + 1);
        assert!(counter.eat());
        assert!(counter.eat());
        assert_eq!(counter.with(|v| *v), Some(2));
        assert!(!counter.is_eaten());
        counter.restore(41);
        assert_eq!(counter.with(|v| *v), Some(41), "restore heals either mode");
    }

    #[test]
    fn modes_mix_in_one_crab() {
        let crab = Crab::new(CrabConfig {
            interval: Duration::from_secs(3600),
            seed: 3,
        });
        let gone = crab.guard(1_i32);
        let swapped = crab.guard_replace(0_i32, |old, _roll| old + 1);
        for _ in 0..50 {
            if gone.is_eaten() && swapped.with(|v| *v).is_some_and(|v| v > 0) {
                break;
            }
            let _ = crab.bite();
        }
        assert!(gone.is_eaten(), "eat-mode zone vanished");
        let now = swapped.with(|v| *v).expect("replace-mode zone survives");
        assert!(now > 0 && now <= 50, "swapped repeatedly, got {now}");
        assert!(!swapped.is_eaten());
        assert!(crab.bites() >= 2);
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
