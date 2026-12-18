//! The animation clock of the chrome (UI revamp "Thread", spec section
//! 3.9; `compat/decisions/ui-revamp.md` UI-12).
//!
//! One clock per window. A transition moves one value from `from` to `to`
//! over a duration on a cubic Bézier curve (`theme::motion`). While any
//! transition of a window runs, a `SetTimer` of `motion::TICK` (15 ms)
//! repaints the window; when the last one ends the timer is killed, so
//! nothing ticks at rest.
//!
//! Motion runs only when Windows client-area animations are on
//! (`SPI_GETCLIENTAREAANIMATION`) and the Reading preferences "Reduce
//! motion" is off: callers pass that as `motion`. Without motion a state
//! change is drawn in its final state at once: [`start`] drops the
//! transition instead of starting it, and [`value`] returns `None`.
//!
//! Phase P2 used the clock only in the document tab strip: the thread
//! slide between tabs and the tab hover fades. Phase P8 adds the hover
//! fades of the owner-drawn buttons, the sidebar view selector's segment
//! slide, the find bar reveal and the sidebar show and hide (UI-58).
//!
//! The windows without the app state (owner-drawn buttons, the sidebar)
//! read the last known motion setting from [`allowed`]; the shell sets it
//! with [`set_allowed`] whenever it reads the Reading preferences.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HANDLE, HWND},
    Graphics::Gdi::InvalidateRect,
    UI::WindowsAndMessaging::{KillTimer, RemovePropW, SetPropW, SetTimer},
};

use crate::theme::motion;

/// The timer id of the clock in each window that uses it.
pub(super) const TIMER_ID: usize = 0x4D58_0A01;

// ---------------------------------------------------------------------------
// Pure part (unit tested)
// ---------------------------------------------------------------------------

/// The y of a cubic Bézier timing curve `curve` (control points `x1, y1,
/// x2, y2`, ends at (0, 0) and (1, 1), as CSS `cubic-bezier`) at the time
/// fraction `t` (0 to 1).
#[must_use]
pub(super) fn ease(curve: [f32; 4], t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let [x1, y1, x2, y2] = curve;
    let bezier = |a: f32, b: f32, s: f32| {
        let inverse = 1.0 - s;
        3.0 * inverse * inverse * s * a + 3.0 * inverse * s * s * b + s * s * s
    };
    // x(s) is monotonic for control x values in 0..=1: bisection finds the
    // curve parameter for the time fraction.
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..32 {
        let middle = (low + high) / 2.0;
        if bezier(x1, x2, middle) < t {
            low = middle;
        } else {
            high = middle;
        }
    }
    bezier(y1, y2, (low + high) / 2.0).clamp(0.0, 1.0)
}

/// `from` + (`to` - `from`) × `amount`.
#[must_use]
pub(super) fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

/// One running transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Transition {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
    curve: [f32; 4],
}

impl Transition {
    /// The value at `now`: `from` at the start, `to` once finished.
    #[must_use]
    pub(super) fn value(&self, now: Instant) -> f32 {
        if self.finished(now) {
            return self.to;
        }
        let elapsed = now.saturating_duration_since(self.start).as_secs_f32();
        let fraction = elapsed / self.duration.as_secs_f32();
        lerp(self.from, self.to, ease(self.curve, fraction))
    }

    #[must_use]
    pub(super) fn finished(&self, now: Instant) -> bool {
        self.duration.is_zero() || now.saturating_duration_since(self.start) >= self.duration
    }
}

/// The transitions of one window, by caller-chosen key.
#[derive(Debug, Default)]
pub(super) struct Clock {
    items: Vec<(u64, Transition)>,
}

impl Clock {
    /// Starts (or restarts) the transition `key`. Without `motion` the key
    /// is dropped instead: the caller draws the final state.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start(
        &mut self,
        key: u64,
        from: f32,
        to: f32,
        duration: Duration,
        curve: [f32; 4],
        now: Instant,
        motion: bool,
    ) {
        self.items.retain(|(candidate, _)| *candidate != key);
        if motion && !duration.is_zero() && from != to {
            self.items.push((
                key,
                Transition {
                    from,
                    to,
                    start: now,
                    duration,
                    curve,
                },
            ));
        }
    }

    /// The value of a running transition `key` at `now`.
    #[must_use]
    pub(super) fn value(&self, key: u64, now: Instant) -> Option<f32> {
        self.items
            .iter()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, transition)| transition.value(now))
    }

    /// Drops the finished transitions; `true` while any still runs.
    pub(super) fn tick(&mut self, now: Instant) -> bool {
        self.items
            .retain(|(_, transition)| !transition.finished(now));
        !self.items.is_empty()
    }

    #[must_use]
    pub(super) fn is_idle(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.items.clear();
    }
}

// ---------------------------------------------------------------------------
// The per-window clocks and their timer
// ---------------------------------------------------------------------------

thread_local! {
    static CLOCKS: RefCell<Vec<(isize, Clock)>> = const { RefCell::new(Vec::new()) };
    /// The last known motion setting; off until the shell has read it.
    static ALLOWED: Cell<bool> = const { Cell::new(false) };
}

/// Whether motion runs (spec 3.9): Windows client-area animations are on
/// and Reading preferences "Reduce motion" is off. Pure: the gate of every
/// transition.
#[must_use]
pub(super) fn motion_allowed(client_area_animation: bool, reduce_motion: bool) -> bool {
    client_area_animation && !reduce_motion
}

/// Records the motion setting (`!ReadingPreferences::effective(..)
/// .reduce_motion`). Turning it off ends every running transition of the
/// thread's windows at once.
pub(super) fn set_allowed(allowed: bool) {
    if !ALLOWED.with(|cell| cell.replace(allowed)) || allowed {
        return;
    }
    let windows: Vec<isize> = CLOCKS.with(|clocks| {
        clocks
            .try_borrow()
            .map(|clocks| clocks.iter().map(|(window, _)| *window).collect())
            .unwrap_or_default()
    });
    for window in windows {
        stop(HWND(window as *mut std::ffi::c_void));
    }
}

/// The last motion setting given to [`set_allowed`].
#[must_use]
pub(super) fn allowed() -> bool {
    ALLOWED.with(Cell::get)
}

/// Starts a fade of `window`'s transition `key` towards `on` (1.0) or off
/// (0.0) from where it is now: `FAST` decelerating in, its exit time
/// accelerating out.
pub(super) fn fade(window: HWND, key: u64, on: bool, motion: bool) {
    let target = if on { 1.0 } else { 0.0 };
    let from = value(window, key).unwrap_or(1.0 - target);
    let (duration, curve) = if on {
        (motion::FAST, motion::DECELERATE)
    } else {
        (motion::exit(motion::FAST), motion::ACCELERATE)
    };
    start(window, key, from, target, duration, curve, motion);
}

fn with_clock<R>(window: HWND, apply: impl FnOnce(&mut Clock) -> R) -> Option<R> {
    CLOCKS.with(|clocks| {
        let mut clocks = clocks.try_borrow_mut().ok()?;
        let key = window.0 as isize;
        let index = match clocks.iter().position(|(candidate, _)| *candidate == key) {
            Some(index) => index,
            None => {
                clocks.push((key, Clock::default()));
                clocks.len() - 1
            }
        };
        Some(apply(&mut clocks[index].1))
    })
}

/// Starts the transition `key` of `window` (see [`Clock::start`]) and the
/// window's timer when it runs. Without `motion` nothing ticks.
#[allow(clippy::too_many_arguments)]
pub(super) fn start(
    window: HWND,
    key: u64,
    from: f32,
    to: f32,
    duration: Duration,
    curve: [f32; 4],
    motion: bool,
) {
    let running = with_clock(window, |clock| {
        clock.start(key, from, to, duration, curve, Instant::now(), motion);
        !clock.is_idle()
    })
    .unwrap_or(false);
    if running {
        let period = u32::try_from(motion::TICK.as_millis()).unwrap_or(15);
        // SAFETY: a timer on this thread's own window; repeated calls with
        // the same id only reset it.
        unsafe { SetTimer(Some(window), TIMER_ID, period, None) };
        // The `MarknexiaMotion` window property marks a running clock, for
        // the native gates (a reduced-motion change must never set it).
        // SAFETY: a property of this thread's own window; removed in
        // `stop`.
        let _ = unsafe {
            SetPropW(
                window,
                MOTION_PROPERTY,
                Some(HANDLE(std::ptr::without_provenance_mut(1))),
            )
        };
    }
}

/// The window property set while a window's clock runs.
const MOTION_PROPERTY: windows::core::PCWSTR = windows::core::w!("MarknexiaMotion");

/// The current value of the transition `key` of `window`; `None` when it
/// does not run (the caller draws the final state).
#[must_use]
pub(super) fn value(window: HWND, key: u64) -> Option<f32> {
    CLOCKS.with(|clocks| {
        let clocks = clocks.try_borrow().ok()?;
        let key_window = window.0 as isize;
        clocks
            .iter()
            .find(|(candidate, _)| *candidate == key_window)
            .and_then(|(_, clock)| clock.value(key, Instant::now()))
    })
}

/// `WM_TIMER` with [`TIMER_ID`]: repaints `window` and stops the timer
/// once every transition has finished.
pub(super) fn on_timer(window: HWND) {
    let running = with_clock(window, |clock| clock.tick(Instant::now())).unwrap_or(false);
    // SAFETY: repaint request for this thread's own window (the final
    // frame too).
    let _ = unsafe { InvalidateRect(Some(window), None, false) };
    if !running {
        stop(window);
    }
}

/// Ends every transition of `window` and kills its timer: motion was
/// turned off, or the window is being destroyed.
pub(super) fn stop(window: HWND) {
    let _ = with_clock(window, Clock::clear);
    // SAFETY: kills this thread's own timer; harmless when none runs.
    let _ = unsafe { KillTimer(Some(window), TIMER_ID) };
    // SAFETY: removes the property `start` set; harmless when unset.
    let _ = unsafe { RemovePropW(window, MOTION_PROPERTY) };
}

/// `WM_DESTROY`: forgets the clock of `window`.
pub(super) fn forget(window: HWND) {
    stop(window);
    CLOCKS.with(|clocks| {
        if let Ok(mut clocks) = clocks.try_borrow_mut() {
            clocks.retain(|(candidate, _)| *candidate != window.0 as isize);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Clock, ease, lerp, motion_allowed};
    use crate::theme::motion;

    #[test]
    fn easing_runs_from_zero_to_one_and_never_turns_back() {
        for curve in [motion::DECELERATE, motion::ACCELERATE] {
            assert_eq!(ease(curve, 0.0), 0.0);
            assert_eq!(ease(curve, 1.0), 1.0);
            assert_eq!(ease(curve, -1.0), 0.0);
            assert_eq!(ease(curve, 2.0), 1.0);
            let mut previous = 0.0;
            for step in 0..=100 {
                let value = ease(curve, step as f32 / 100.0);
                assert!(value + 1e-4 >= previous, "{curve:?} at {step}");
                assert!((0.0..=1.0).contains(&value));
                previous = value;
            }
        }
        // Decelerate is ahead of linear time, accelerate behind it.
        assert!(ease(motion::DECELERATE, 0.5) > 0.7);
        assert!(ease(motion::ACCELERATE, 0.5) < 0.3);
        // A linear curve is the identity.
        let linear = [0.25, 0.25, 0.75, 0.75];
        for step in 1..10 {
            let t = step as f32 / 10.0;
            assert!((ease(linear, t) - t).abs() < 1e-3);
        }
        assert_eq!(lerp(10.0, 20.0, 0.5), 15.0);
    }

    #[test]
    fn a_transition_ends_at_its_target_and_the_clock_stops() {
        let start = Instant::now();
        let mut clock = Clock::default();
        assert!(clock.is_idle());
        clock.start(1, 0.0, 1.0, motion::NORMAL, motion::DECELERATE, start, true);
        assert!(!clock.is_idle());
        assert_eq!(clock.value(1, start), Some(0.0));
        let middle = clock.value(1, start + motion::NORMAL / 2).unwrap();
        assert!(middle > 0.5 && middle < 1.0, "{middle}");
        assert!(clock.tick(start + motion::NORMAL / 2));
        // After the duration: the final value, then nothing runs.
        assert_eq!(clock.value(1, start + motion::NORMAL), Some(1.0));
        assert!(!clock.tick(start + motion::NORMAL + Duration::from_millis(1)));
        assert!(clock.is_idle());
        assert_eq!(clock.value(1, start + motion::NORMAL), None);
    }

    /// Spec 3.9: motion only with Windows client-area animations on and
    /// "Reduce motion" off; either one gives the final state at once.
    #[test]
    fn reduced_motion_or_no_client_area_animation_turns_motion_off() {
        assert!(motion_allowed(true, false));
        assert!(!motion_allowed(true, true));
        assert!(!motion_allowed(false, false));
        assert!(!motion_allowed(false, true));
        let now = Instant::now();
        let mut clock = Clock::default();
        clock.start(
            9,
            0.0,
            44.0,
            motion::SLOW,
            motion::DECELERATE,
            now,
            motion_allowed(true, true),
        );
        assert!(clock.is_idle(), "reduced motion starts no transition");
        assert_eq!(
            clock.value(9, now),
            None,
            "the caller draws the final state"
        );
    }

    #[test]
    fn without_motion_nothing_runs_and_a_running_key_ends_at_once() {
        let now = Instant::now();
        let mut clock = Clock::default();
        clock.start(7, 0.0, 1.0, motion::FAST, motion::DECELERATE, now, false);
        assert!(clock.is_idle());
        assert_eq!(clock.value(7, now), None);
        clock.start(7, 0.0, 1.0, motion::FAST, motion::DECELERATE, now, true);
        assert!(!clock.is_idle());
        // Motion turned off while it runs: the final state at once.
        clock.start(7, 0.0, 1.0, motion::FAST, motion::DECELERATE, now, false);
        assert!(clock.is_idle());
        // A restart replaces the running transition of the same key.
        clock.start(3, 1.0, 0.0, motion::FAST, motion::ACCELERATE, now, true);
        clock.start(3, 0.5, 0.0, motion::FAST, motion::ACCELERATE, now, true);
        assert_eq!(clock.value(3, now), Some(0.5));
        // Nothing to animate: no transition.
        clock.start(4, 1.0, 1.0, motion::FAST, motion::DECELERATE, now, true);
        assert_eq!(clock.value(4, now), None);
        clock.clear();
        assert!(clock.is_idle());
    }
}
