//! When the dock is on screen.
//!
//! A pure state machine: callers feed it pointer samples and clock ticks with
//! explicit timestamps, and read back a visibility between 0 (off screen) and
//! 1 (fully shown). It never touches a window, so every rule is unit tested.
//!
//! Revealing takes *pressure*: the pointer has to sit on the screen edge and
//! keep pushing into it for a moment. That is what lets an app's own
//! bottom-edge controls stay usable, and why a fullscreen app needs a much
//! firmer push.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Raw mouse travel into the edge needed to reveal.
    pub reveal_push: i32,
    /// How long the pointer must stay on the edge before revealing.
    pub reveal_dwell: Duration,
    pub fullscreen_reveal_push: i32,
    pub fullscreen_reveal_dwell: Duration,
    /// Grace period after the pointer leaves before hiding starts.
    pub hide_delay: Duration,
    pub slide: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            reveal_push: 20,
            reveal_dwell: Duration::from_millis(80),
            fullscreen_reveal_push: 250,
            fullscreen_reveal_dwell: Duration::from_millis(400),
            hide_delay: Duration::from_millis(300),
            slide: Duration::from_millis(200),
        }
    }
}

/// One pointer sample, already interpreted against the dock's geometry.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pointer {
    /// On the screen edge the dock lives on.
    pub at_edge: bool,
    /// Over the dock, or the strip between it and the edge.
    pub over_dock: bool,
    /// Raw mouse travel into the edge since the last sample.
    pub push: i32,
    pub fullscreen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Shown,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Hidden,
    Sliding {
        from: f32,
        toward: Target,
        started: Instant,
    },
    Shown {
        left_at: Option<Instant>,
    },
}

pub struct AutoHide {
    timing: Timing,
    phase: Phase,
    pressure: i32,
    edge_since: Option<Instant>,
    /// Whether the last pointer sample was somewhere that keeps the dock up.
    held: bool,
    /// Brought up from the keyboard: stays up without the pointer until the
    /// pointer has visited it, or it is dismissed.
    summoned: bool,
    /// Kept up by something attached to the dock (the window picker), even
    /// with the pointer away from it.
    pinned: bool,
}

impl AutoHide {
    pub fn new(timing: Timing) -> Self {
        Self {
            timing,
            phase: Phase::Hidden,
            pressure: 0,
            edge_since: None,
            held: false,
            summoned: false,
            pinned: false,
        }
    }

    /// Keeps the dock up while something attached to it is open, such as
    /// the window picker above an icon. Unpinning lets it hide as usual if
    /// the pointer is away.
    pub fn set_pinned(&mut self, now: Instant, pinned: bool) {
        self.settle(now);
        self.pinned = pinned;
        if let Phase::Shown { left_at } = self.phase {
            let away = !(self.held || self.summoned || self.pinned);
            self.phase = Phase::Shown {
                left_at: if away { left_at.or(Some(now)) } else { None },
            };
        }
    }

    /// Brings the dock up without the pointer, as the Windows key does. It
    /// stays until [`dismiss`](Self::dismiss), or until the pointer has been
    /// over it and left, after which the usual rules apply.
    pub fn summon(&mut self, now: Instant) {
        self.settle(now);
        self.summoned = true;
        match self.phase {
            Phase::Hidden
            | Phase::Sliding {
                toward: Target::Hidden,
                ..
            } => self.slide(Target::Shown, now),
            Phase::Shown { .. } => self.phase = Phase::Shown { left_at: None },
            Phase::Sliding {
                toward: Target::Shown,
                ..
            } => {}
        }
    }

    /// Sends the dock away now, however it came up.
    pub fn dismiss(&mut self, now: Instant) {
        self.settle(now);
        self.summoned = false;
        if self.is_showing() {
            self.slide(Target::Hidden, now);
        }
    }

    /// On screen or on its way there.
    pub fn is_showing(&self) -> bool {
        matches!(
            self.phase,
            Phase::Shown { .. }
                | Phase::Sliding {
                    toward: Target::Shown,
                    ..
                }
        )
    }

    /// Up because of [`summon`](Self::summon), not the pointer.
    pub fn is_summoned(&self) -> bool {
        self.summoned
    }

    pub fn on_pointer(&mut self, now: Instant, pointer: Pointer) {
        self.held = pointer.over_dock || pointer.at_edge;
        if self.held && self.is_showing() {
            // The pointer found the summoned dock: from now on it decides.
            self.summoned = false;
        }
        self.settle(now);
        match self.phase {
            Phase::Hidden
            | Phase::Sliding {
                toward: Target::Hidden,
                ..
            } => {
                self.track_push(now, pointer);
            }
            Phase::Shown { left_at } => {
                let left_at = if self.held || self.summoned || self.pinned {
                    None
                } else {
                    left_at.or(Some(now))
                };
                self.phase = Phase::Shown { left_at };
            }
            Phase::Sliding {
                toward: Target::Shown,
                ..
            } => {}
        }
    }

    /// Advances time-driven transitions. Call regularly while
    /// [`is_active`](Self::is_active) is true.
    pub fn on_tick(&mut self, now: Instant) {
        self.settle(now);
        if let Phase::Shown {
            left_at: Some(left_at),
        } = self.phase
            && now.duration_since(left_at) >= self.timing.hide_delay
        {
            self.slide(Target::Hidden, now);
        }
    }

    /// 0 when off screen, 1 when fully shown, eased in between.
    pub fn visibility(&self, now: Instant) -> f32 {
        match self.phase {
            Phase::Hidden => 0.0,
            Phase::Shown { .. } => 1.0,
            Phase::Sliding {
                from,
                toward,
                started,
            } => {
                let t = now.duration_since(started).as_secs_f32() / self.timing.slide.as_secs_f32();
                let to = if toward == Target::Shown { 1.0 } else { 0.0 };
                from + (to - from) * ease_out_cubic(t.clamp(0.0, 1.0))
            }
        }
    }

    /// True whenever the dock is on screen and needs clock ticks.
    pub fn is_active(&self) -> bool {
        self.phase != Phase::Hidden
    }

    fn track_push(&mut self, now: Instant, pointer: Pointer) {
        if !pointer.at_edge {
            self.pressure = 0;
            self.edge_since = None;
            return;
        }
        let since = *self.edge_since.get_or_insert(now);
        self.pressure = self.pressure.saturating_add(pointer.push.max(0));

        let (push, dwell) = if pointer.fullscreen {
            (
                self.timing.fullscreen_reveal_push,
                self.timing.fullscreen_reveal_dwell,
            )
        } else {
            (self.timing.reveal_push, self.timing.reveal_dwell)
        };
        if self.pressure >= push && now.duration_since(since) >= dwell {
            self.slide(Target::Shown, now);
        }
    }

    /// Finishes a slide whose time is up.
    fn settle(&mut self, now: Instant) {
        if let Phase::Sliding {
            toward, started, ..
        } = self.phase
            && now.duration_since(started) >= self.timing.slide
        {
            self.phase = match toward {
                Target::Hidden => Phase::Hidden,
                Target::Shown => Phase::Shown {
                    left_at: (!self.held && !self.summoned && !self.pinned).then_some(now),
                },
            };
        }
    }

    fn slide(&mut self, toward: Target, now: Instant) {
        // Starting from the current visibility lets a slide reverse smoothly.
        let from = self.visibility(now);
        self.phase = Phase::Sliding {
            from,
            toward,
            started: now,
        };
        self.pressure = 0;
        self.edge_since = None;
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDGE: Pointer = Pointer {
        at_edge: true,
        over_dock: false,
        push: 10,
        fullscreen: false,
    };
    const AWAY: Pointer = Pointer {
        at_edge: false,
        over_dock: false,
        push: 0,
        fullscreen: false,
    };
    const OVER: Pointer = Pointer {
        at_edge: false,
        over_dock: true,
        push: 0,
        fullscreen: false,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Pushes into the edge every 10 ms for `duration`.
    fn push_for(a: &mut AutoHide, start: Instant, duration: Duration, pointer: Pointer) -> Instant {
        let mut now = start;
        while now.duration_since(start) < duration {
            a.on_pointer(now, pointer);
            now += ms(10);
        }
        now
    }

    fn shown(a: &mut AutoHide, start: Instant) -> Instant {
        let now = push_for(a, start, ms(100), EDGE) + ms(250);
        a.on_tick(now);
        assert_eq!(a.visibility(now), 1.0);
        now
    }

    #[test]
    fn a_pinned_dock_stays_up_until_unpinned() {
        let mut a = AutoHide::new(Timing::default());
        let now = shown(&mut a, Instant::now());
        a.set_pinned(now, true);
        a.on_pointer(now + ms(10), AWAY);
        a.on_tick(now + Duration::from_secs(5));
        assert_eq!(a.visibility(now + Duration::from_secs(5)), 1.0);
        let unpinned = now + Duration::from_secs(5);
        a.set_pinned(unpinned, false);
        a.on_tick(unpinned + ms(301));
        let gone = unpinned + ms(301) + ms(250);
        a.on_tick(gone);
        assert_eq!(a.visibility(gone), 0.0);
    }

    #[test]
    fn a_summoned_dock_stays_up_without_the_pointer() {
        let mut a = AutoHide::new(Timing::default());
        let start = Instant::now();
        a.summon(start);
        a.on_pointer(start + ms(50), AWAY);
        let later = start + Duration::from_secs(30);
        a.on_tick(later);
        assert_eq!(a.visibility(later), 1.0);
        assert!(a.is_summoned());
    }

    #[test]
    fn a_summoned_dock_follows_the_pointer_once_it_has_visited() {
        let mut a = AutoHide::new(Timing::default());
        let start = Instant::now();
        a.summon(start);
        let shown_at = start + ms(250);
        a.on_tick(shown_at);
        a.on_pointer(shown_at, OVER);
        assert!(!a.is_summoned());
        let left = shown_at + ms(10);
        a.on_pointer(left, AWAY);
        a.on_tick(left + ms(301));
        let gone = left + ms(301) + ms(250);
        a.on_tick(gone);
        assert_eq!(a.visibility(gone), 0.0);
    }

    #[test]
    fn dismissing_sends_a_summoned_dock_away() {
        let mut a = AutoHide::new(Timing::default());
        let start = Instant::now();
        a.summon(start);
        let up = start + ms(250);
        a.on_tick(up);
        a.dismiss(up);
        assert!(!a.is_summoned());
        let gone = up + ms(250);
        a.on_tick(gone);
        assert_eq!(a.visibility(gone), 0.0);
        assert!(!a.is_active());
    }

    #[test]
    fn summoning_keeps_a_dock_the_pointer_brought_up() {
        let mut a = AutoHide::new(Timing::default());
        let now = shown(&mut a, Instant::now());
        a.summon(now);
        a.on_pointer(now + ms(10), AWAY);
        let later = now + Duration::from_secs(5);
        a.on_tick(later);
        assert_eq!(a.visibility(later), 1.0);
    }

    #[test]
    fn starts_hidden_and_idle() {
        let a = AutoHide::new(Timing::default());
        assert_eq!(a.visibility(Instant::now()), 0.0);
        assert!(!a.is_active());
    }

    #[test]
    fn a_glancing_touch_does_not_reveal() {
        let mut a = AutoHide::new(Timing::default());
        let t = Instant::now();
        // Plenty of travel, but all at once: no dwell.
        a.on_pointer(t, Pointer { push: 500, ..EDGE });
        assert!(!a.is_active());
        // Leaving the edge forgets the pressure.
        a.on_pointer(t + ms(10), AWAY);
        a.on_pointer(t + ms(200), Pointer { push: 1, ..EDGE });
        assert!(!a.is_active());
    }

    #[test]
    fn resting_on_the_edge_without_pushing_does_not_reveal() {
        let mut a = AutoHide::new(Timing::default());
        let t = Instant::now();
        push_for(&mut a, t, ms(500), Pointer { push: 0, ..EDGE });
        assert!(!a.is_active());
    }

    #[test]
    fn a_sustained_push_reveals_and_slides_in() {
        let mut a = AutoHide::new(Timing::default());
        let t = Instant::now();
        let now = push_for(&mut a, t, ms(100), EDGE);
        assert!(a.is_active());
        let mid = a.visibility(now + ms(50));
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(a.visibility(now + ms(250)), 1.0);
    }

    #[test]
    fn fullscreen_needs_a_firmer_push() {
        let mut a = AutoHide::new(Timing::default());
        let t = Instant::now();
        let fullscreen = Pointer {
            fullscreen: true,
            ..EDGE
        };
        let now = push_for(&mut a, t, ms(200), fullscreen);
        assert!(!a.is_active());
        push_for(&mut a, now, ms(400), fullscreen);
        assert!(a.is_active());
    }

    #[test]
    fn hides_after_the_pointer_leaves_and_the_delay_passes() {
        let mut a = AutoHide::new(Timing::default());
        let now = shown(&mut a, Instant::now());

        a.on_pointer(now, AWAY);
        a.on_tick(now + ms(100));
        assert_eq!(a.visibility(now + ms(100)), 1.0);

        let hiding = now + ms(310);
        a.on_tick(hiding);
        assert!(a.visibility(hiding + ms(50)) < 1.0);

        let done = hiding + ms(250);
        a.on_tick(done);
        assert_eq!(a.visibility(done), 0.0);
        assert!(!a.is_active());
    }

    #[test]
    fn stays_up_while_the_pointer_is_over_it() {
        let mut a = AutoHide::new(Timing::default());
        let now = shown(&mut a, Instant::now());
        a.on_pointer(now, OVER);
        a.on_tick(now + ms(5_000));
        assert_eq!(a.visibility(now + ms(5_000)), 1.0);
    }

    #[test]
    fn returning_before_the_delay_cancels_the_hide() {
        let mut a = AutoHide::new(Timing::default());
        let now = shown(&mut a, Instant::now());
        a.on_pointer(now, AWAY);
        a.on_pointer(now + ms(200), OVER);
        a.on_tick(now + ms(1_000));
        assert_eq!(a.visibility(now + ms(1_000)), 1.0);
    }

    #[test]
    fn hides_if_the_pointer_left_during_the_reveal() {
        let mut a = AutoHide::new(Timing::default());
        let t = Instant::now();
        let now = push_for(&mut a, t, ms(100), EDGE);
        a.on_pointer(now, AWAY);
        a.on_tick(now + ms(250));
        a.on_tick(now + ms(600));
        assert!(a.visibility(now + ms(650)) < 1.0);
    }

    #[test]
    fn a_hide_in_progress_reverses_from_where_it_is() {
        let mut a = AutoHide::new(Timing::default());
        let now = shown(&mut a, Instant::now());
        a.on_pointer(now, AWAY);
        let hiding = now + ms(310);
        a.on_tick(hiding);

        let partway = a.visibility(hiding + ms(60));
        assert!(partway > 0.0 && partway < 1.0);
        let back = push_for(&mut a, hiding + ms(60), ms(100), EDGE);
        // It turned around instead of finishing the hide first.
        assert!(a.visibility(back) > 0.0);
        assert_eq!(a.visibility(back + ms(250)), 1.0);
    }
}
