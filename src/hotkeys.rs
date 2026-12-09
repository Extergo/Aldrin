//! System-wide shortcuts: the Windows key on its own brings up the dock
//! instead of Start, and Win+Space opens the Apps window to search, like
//! ⌘-Space on a Mac.
//!
//! This is the decision logic only; `platform::keyboard` feeds it every key
//! press and carries out what it decides. Nothing here touches Windows.
//!
//! How Start is kept away: Start opens when the Windows key is pressed and
//! released with nothing in between. As soon as the key goes down, a key
//! with no meaning (the "mask" key) is sent, so to Windows every press is a
//! combination and Start never opens. Win+E, Win+L, Win+Shift+S and the
//! rest still work, because they are combinations anyway.

/// A shortcut the user pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hotkey {
    /// The Windows key, pressed and released on its own.
    Dock,
    /// Win+Space.
    Search,
}

/// What to do with one key event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decision {
    /// Hide this key event from every other program.
    pub swallow: bool,
    /// Send the mask key now, after this event.
    pub mask: bool,
    pub fire: Option<Hotkey>,
}

pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;
pub const VK_SPACE: u32 = 0x20;

/// Follows the Windows key through presses and releases.
#[derive(Debug, Default)]
pub struct Tracker {
    win_down: bool,
    /// Another key went down while the Windows key was held.
    chorded: bool,
    /// Space was swallowed going down, so its release must be too.
    space_down: bool,
}

impl Tracker {
    /// One physical key event. Keys sent by programs (including the mask
    /// key itself) must not be passed in.
    pub fn key(&mut self, vk: u32, down: bool) -> Decision {
        match (vk, down) {
            (VK_LWIN | VK_RWIN, true) => {
                if self.win_down {
                    // Auto-repeat while held.
                    return Decision::default();
                }
                self.win_down = true;
                self.chorded = false;
                Decision {
                    mask: true,
                    ..Decision::default()
                }
            }
            (VK_LWIN | VK_RWIN, false) => {
                let tapped = self.win_down && !self.chorded;
                self.win_down = false;
                Decision {
                    fire: tapped.then_some(Hotkey::Dock),
                    ..Decision::default()
                }
            }
            (VK_SPACE, true) if self.win_down => {
                self.chorded = true;
                // Fire once per press, not on auto-repeat.
                let first = !self.space_down;
                self.space_down = true;
                Decision {
                    swallow: true,
                    fire: first.then_some(Hotkey::Search),
                    ..Decision::default()
                }
            }
            (VK_SPACE, false) if self.space_down => {
                self.space_down = false;
                Decision {
                    swallow: true,
                    ..Decision::default()
                }
            }
            (_, true) if self.win_down => {
                self.chorded = true;
                Decision::default()
            }
            _ => Decision::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_E: u32 = 0x45;
    const KEY_A: u32 = 0x41;

    fn run(tracker: &mut Tracker, events: &[(u32, bool)]) -> Vec<Decision> {
        events
            .iter()
            .map(|&(vk, down)| tracker.key(vk, down))
            .collect()
    }

    fn fired(decisions: &[Decision]) -> Vec<Hotkey> {
        decisions.iter().filter_map(|d| d.fire).collect()
    }

    #[test]
    fn tapping_the_windows_key_opens_apps_and_masks_start() {
        let mut tracker = Tracker::default();
        let decisions = run(&mut tracker, &[(VK_LWIN, true), (VK_LWIN, false)]);
        assert!(
            decisions[0].mask,
            "Start must be masked as soon as Win goes down"
        );
        assert!(!decisions[0].swallow && !decisions[1].swallow);
        assert_eq!(fired(&decisions), [Hotkey::Dock]);
    }

    #[test]
    fn either_windows_key_works_and_auto_repeat_masks_once() {
        let mut tracker = Tracker::default();
        let decisions = run(
            &mut tracker,
            &[
                (VK_RWIN, true),
                (VK_RWIN, true),
                (VK_RWIN, true),
                (VK_RWIN, false),
            ],
        );
        assert_eq!(decisions.iter().filter(|d| d.mask).count(), 1);
        assert_eq!(fired(&decisions), [Hotkey::Dock]);
    }

    #[test]
    fn windows_shortcuts_pass_through_and_do_not_open_apps() {
        let mut tracker = Tracker::default();
        let decisions = run(
            &mut tracker,
            &[
                (VK_LWIN, true),
                (KEY_E, true),
                (KEY_E, false),
                (VK_LWIN, false),
            ],
        );
        assert!(decisions.iter().all(|d| !d.swallow));
        assert!(fired(&decisions).is_empty());
    }

    #[test]
    fn win_space_opens_search_once_and_hides_the_space() {
        let mut tracker = Tracker::default();
        let decisions = run(
            &mut tracker,
            &[
                (VK_LWIN, true),
                (VK_SPACE, true),
                (VK_SPACE, true), // auto-repeat
                (VK_SPACE, false),
                (VK_LWIN, false),
            ],
        );
        assert_eq!(fired(&decisions), [Hotkey::Search]);
        assert!(decisions[1..4].iter().all(|d| d.swallow));
        assert!(!decisions[4].swallow);
    }

    #[test]
    fn space_released_after_win_is_still_hidden() {
        let mut tracker = Tracker::default();
        let decisions = run(
            &mut tracker,
            &[
                (VK_LWIN, true),
                (VK_SPACE, true),
                (VK_LWIN, false),
                (VK_SPACE, false),
            ],
        );
        assert_eq!(fired(&decisions), [Hotkey::Search]);
        assert!(decisions[3].swallow);
    }

    #[test]
    fn ordinary_typing_is_untouched() {
        let mut tracker = Tracker::default();
        let decisions = run(
            &mut tracker,
            &[
                (KEY_A, true),
                (KEY_A, false),
                (VK_SPACE, true),
                (VK_SPACE, false),
            ],
        );
        assert!(decisions.iter().all(|d| *d == Decision::default()));
    }

    #[test]
    fn a_tap_after_a_shortcut_still_opens_apps() {
        let mut tracker = Tracker::default();
        run(
            &mut tracker,
            &[
                (VK_LWIN, true),
                (KEY_E, true),
                (KEY_E, false),
                (VK_LWIN, false),
            ],
        );
        let decisions = run(&mut tracker, &[(VK_LWIN, true), (VK_LWIN, false)]);
        assert_eq!(fired(&decisions), [Hotkey::Dock]);
    }
}
