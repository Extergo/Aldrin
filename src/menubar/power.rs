//! The session commands at the bottom of the system menu, and the words
//! macOS uses to confirm them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Sleep,
    Restart,
    ShutDown,
    Lock,
    LogOut,
}

impl Power {
    /// The question asked before going ahead, or `None` if macOS does it
    /// straight away.
    pub fn question(self) -> Option<&'static str> {
        match self {
            Power::Sleep | Power::Lock => None,
            Power::Restart => Some("Are you sure you want to restart your computer now?"),
            Power::ShutDown => Some("Are you sure you want to shut down your computer now?"),
            Power::LogOut => {
                Some("Are you sure you want to quit all applications and log out now?")
            }
        }
    }

    /// The dialog's action button.
    pub fn action(self) -> &'static str {
        match self {
            Power::Sleep => "Sleep",
            Power::Restart => "Restart",
            Power::ShutDown => "Shut Down",
            Power::Lock => "Lock Screen",
            Power::LogOut => "Log Out",
        }
    }

    /// The line under the question, counting down.
    pub fn countdown(self, seconds: u64) -> String {
        let unit = if seconds == 1 { "second" } else { "seconds" };
        match self {
            Power::LogOut => {
                format!(
                    "If you do nothing, you will be logged out automatically in {seconds} {unit}."
                )
            }
            Power::Restart => format!(
                "If you do nothing, the computer will restart automatically in {seconds} {unit}."
            ),
            _ => format!(
                "If you do nothing, the computer will shut down automatically in {seconds} {unit}."
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_leaving_the_session_asks_first() {
        assert!(Power::Sleep.question().is_none());
        assert!(Power::Lock.question().is_none());
        for power in [Power::Restart, Power::ShutDown, Power::LogOut] {
            assert!(power.question().is_some(), "{power:?}");
        }
    }

    #[test]
    fn countdown_counts_in_words() {
        assert_eq!(
            Power::ShutDown.countdown(60),
            "If you do nothing, the computer will shut down automatically in 60 seconds."
        );
        assert!(Power::Restart.countdown(1).ends_with("in 1 second."));
        assert!(Power::LogOut.countdown(5).contains("logged out"));
    }
}
