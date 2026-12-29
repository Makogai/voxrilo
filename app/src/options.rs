use std::{ffi::OsString, path::PathBuf};

pub const USAGE: &str = "Usage: voxrilo [--toggle] [--data-dir FOLDER] [--fixture FILE.wav] [--trace FILE] [--show] [--install] [--uninstall]";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Overrides where settings and models are kept.
    pub data_dir: Option<PathBuf>,
    /// Plays a recording instead of opening the microphone.
    pub fixture: Option<PathBuf>,
    /// Writes step timings, never any text or audio.
    pub trace: Option<PathBuf>,
    /// Opens the settings at the start.
    pub show: bool,
    /// Installs this copy for the current account and starts it from there.
    pub install: bool,
    /// Removes the installed copy instead of starting.
    pub uninstall: bool,
    /// Asks the running copy to start or stop dictating.
    pub toggle: bool,
}

impl Options {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let slot = match arg.to_str() {
                Some("--show") => {
                    options.show = true;
                    continue;
                }
                Some("--install") => {
                    options.install = true;
                    continue;
                }
                Some("--uninstall") => {
                    options.uninstall = true;
                    continue;
                }
                Some("--toggle") => {
                    options.toggle = true;
                    continue;
                }
                Some("--data-dir") => &mut options.data_dir,
                Some("--fixture") => &mut options.fixture,
                Some("--trace") => &mut options.trace,
                _ => return Err(format!("Unknown option {}\n{USAGE}", arg.display())),
            };
            let value = args
                .next()
                .ok_or_else(|| format!("{} needs a value\n{USAGE}", arg.display()))?;
            *slot = Some(value.into());
        }
        Ok(options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn options_are_read_in_any_order() {
        let options = parse(&["--trace", "t.txt", "--data-dir", "d"]).unwrap();
        assert_eq!(options.trace, Some("t.txt".into()));
        assert_eq!(options.data_dir, Some("d".into()));
        assert!(!options.uninstall);
        assert!(parse(&["--uninstall"]).unwrap().uninstall);
        assert!(parse(&["--toggle"]).unwrap().toggle);
        assert!(parse(&["--show"]).unwrap().show);
        assert!(parse(&["--install"]).unwrap().install);
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["--trace"]).is_err());
    }
}
