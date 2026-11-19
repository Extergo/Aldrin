//! Command-line parsing.

pub const USAGE: &str = "\
Usage: andril [COMMAND]

  (none)    Replace the taskbar with the dock
  quit      Stop the running instance and bring the taskbar back
  restore   Bring the taskbar back, whatever state things are in
  autostart on|off
            Start Andril automatically at sign-in, or stop doing so
";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run,
    Quit,
    Restore,
    Autostart(bool),
    /// Internal: see `guardian.rs`.
    Guardian {
        process_id: u32,
        auto_hide: bool,
    },
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let args: Vec<String> = args.into_iter().collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => Ok(Command::Run),
        ["quit"] => Ok(Command::Quit),
        ["restore"] => Ok(Command::Restore),
        ["autostart", "on"] => Ok(Command::Autostart(true)),
        ["autostart", "off"] => Ok(Command::Autostart(false)),
        ["guardian", process_id, auto_hide @ ("0" | "1")] => process_id
            .parse()
            .map(|process_id| Command::Guardian {
                process_id,
                auto_hide: *auto_hide == "1",
            })
            .map_err(|_| format!("invalid process id: {process_id}")),
        _ => Err(format!("unrecognised arguments: {}", args.join(" "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn no_arguments_runs() {
        assert_eq!(parse_str(&[]), Ok(Command::Run));
    }

    #[test]
    fn simple_commands() {
        assert_eq!(parse_str(&["quit"]), Ok(Command::Quit));
        assert_eq!(parse_str(&["restore"]), Ok(Command::Restore));
    }

    #[test]
    fn autostart_needs_on_or_off() {
        assert_eq!(
            parse_str(&["autostart", "on"]),
            Ok(Command::Autostart(true))
        );
        assert_eq!(
            parse_str(&["autostart", "off"]),
            Ok(Command::Autostart(false))
        );
        assert!(parse_str(&["autostart"]).is_err());
        assert!(parse_str(&["autostart", "maybe"]).is_err());
    }

    #[test]
    fn guardian_arguments() {
        assert_eq!(
            parse_str(&["guardian", "4242", "1"]),
            Ok(Command::Guardian {
                process_id: 4242,
                auto_hide: true
            })
        );
        assert!(parse_str(&["guardian", "abc", "1"]).is_err());
        assert!(parse_str(&["guardian", "4242", "yes"]).is_err());
        assert!(parse_str(&["guardian", "4242"]).is_err());
    }

    #[test]
    fn anything_else_is_an_error() {
        assert!(parse_str(&["--help"]).is_err());
        assert!(parse_str(&["quit", "now"]).is_err());
    }
}
