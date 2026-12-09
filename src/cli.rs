//! Command-line parsing.

pub const USAGE: &str = "\
Usage: andril [COMMAND]

  (none)    Replace the taskbar with the dock
  quit      Stop the running instance and bring the taskbar back
  restore   Bring the taskbar back, whatever state things are in
  catalog [QUERY]
            List registered apps, optionally filtering their names
  launch-app APP_ID
            Open an exact app ID returned by catalog
  preview-drawer FILE.bmp [--tab=N] [--list] [QUERY]
            Render the Apps window to an image (development aid)
  autostart on|off
            Start Andril automatically at sign-in, or stop doing so
  agent on|off|status|check
            Load Andril's agent into Explorer (the Windows key stops opening
            Start), take it out again, say whether it is running, or only
            resolve what it needs without loading it
  menu-bar auto-hide|always-shown
            Hide the menu bar until the pointer reaches the top edge, or
            keep it on screen (the default)
  preview-menubar FILE.bmp [--open] [APP NAME]
            Render the menu bar to an image (development aid)
  preview-panel FILE.bmp control-center|sound|network|battery|clock
            Render one of the menu bar's panels to an image (development aid)
";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum AgentAction {
    On,
    Off,
    Status,
    Check,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run,
    Quit,
    Restore,
    Catalog(String),
    LaunchApp(String),
    PreviewDrawer {
        path: String,
        query: String,
        tab: usize,
        list: bool,
    },
    Autostart(bool),
    Agent(AgentAction),
    MenuBar(crate::menubar::settings::Visibility),
    PreviewMenuBar {
        path: String,
        app_name: String,
        /// Draw the system menu highlighted, as when its menu is open.
        open: bool,
    },
    PreviewPanel {
        path: String,
        kind: crate::menubar::sheet::Kind,
    },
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
        ["catalog", query @ ..] => Ok(Command::Catalog(query.join(" "))),
        ["launch-app", app_id] => Ok(Command::LaunchApp((*app_id).into())),
        ["preview-drawer", path, rest @ ..] => {
            let tab = rest
                .iter()
                .find_map(|arg| arg.strip_prefix("--tab="))
                .map(|n| n.parse().map_err(|_| format!("invalid tab: {n}")))
                .transpose()?
                .unwrap_or(0);
            let list = rest.contains(&"--list");
            let query: Vec<&str> = rest
                .iter()
                .copied()
                .filter(|arg| !arg.starts_with("--"))
                .collect();
            Ok(Command::PreviewDrawer {
                path: (*path).into(),
                query: query.join(" "),
                tab,
                list,
            })
        }
        ["menu-bar", setting] => crate::menubar::settings::Visibility::parse(setting)
            .map(Command::MenuBar)
            .ok_or_else(|| format!("menu-bar takes auto-hide or always-shown, not {setting}")),
        ["preview-menubar", path, rest @ ..] => {
            let name: Vec<&str> = rest
                .iter()
                .copied()
                .filter(|arg| !arg.starts_with("--"))
                .collect();
            Ok(Command::PreviewMenuBar {
                path: (*path).into(),
                app_name: name.join(" "),
                open: rest.contains(&"--open"),
            })
        }
        ["preview-panel", path, kind] => {
            use crate::menubar::sheet::Kind;
            let kind = match *kind {
                "control-center" => Kind::ControlCenter,
                "sound" => Kind::Sound,
                "network" => Kind::Network,
                "battery" => Kind::Battery,
                "clock" => Kind::Clock,
                other => return Err(format!("no panel called {other}")),
            };
            Ok(Command::PreviewPanel {
                path: (*path).into(),
                kind,
            })
        }
        ["autostart", "on"] => Ok(Command::Autostart(true)),
        ["autostart", "off"] => Ok(Command::Autostart(false)),
        ["agent", "on"] => Ok(Command::Agent(AgentAction::On)),
        ["agent", "off"] => Ok(Command::Agent(AgentAction::Off)),
        ["agent", "status"] => Ok(Command::Agent(AgentAction::Status)),
        ["agent", "check"] => Ok(Command::Agent(AgentAction::Check)),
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
    fn catalog_queries_and_launch_targets_preserve_arguments() {
        assert_eq!(parse_str(&["catalog"]), Ok(Command::Catalog(String::new())));
        assert_eq!(
            parse_str(&["catalog", "visual", "studio"]),
            Ok(Command::Catalog("visual studio".into()))
        );
        assert_eq!(
            parse_str(&["launch-app", "andril:this-pc"]),
            Ok(Command::LaunchApp("andril:this-pc".into()))
        );
        assert!(parse_str(&["launch-app"]).is_err());
        assert_eq!(
            parse_str(&["preview-drawer", "out.bmp", "visual", "studio"]),
            Ok(Command::PreviewDrawer {
                path: "out.bmp".into(),
                query: "visual studio".into(),
                tab: 0,
                list: false,
            })
        );
        assert_eq!(
            parse_str(&["preview-drawer", "out.bmp", "--tab=3", "--list"]),
            Ok(Command::PreviewDrawer {
                path: "out.bmp".into(),
                query: String::new(),
                tab: 3,
                list: true,
            })
        );
        assert!(parse_str(&["preview-drawer", "out.bmp", "--tab=x"]).is_err());
        assert!(parse_str(&["preview-drawer"]).is_err());
        assert!(parse_str(&["launch-app", "one", "two"]).is_err());
    }

    #[test]
    fn menu_bar_setting_and_preview() {
        use crate::menubar::settings::Visibility;
        assert_eq!(
            parse_str(&["menu-bar", "auto-hide"]),
            Ok(Command::MenuBar(Visibility::AutoHide))
        );
        assert!(parse_str(&["menu-bar", "sometimes"]).is_err());
        assert_eq!(
            parse_str(&["preview-menubar", "bar.bmp", "--open", "Google", "Chrome"]),
            Ok(Command::PreviewMenuBar {
                path: "bar.bmp".into(),
                app_name: "Google Chrome".into(),
                open: true,
            })
        );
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
