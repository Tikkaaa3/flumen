//! The command line around a tool: `--json`, `--out`, `--data-dir`, `--app`,
//! `help`, and the tool's name with its own arguments.

use std::ffi::OsString;
use std::path::PathBuf;

/// What one run of `flumen` was asked to do.
#[derive(Debug, Default, PartialEq)]
pub struct Invocation {
    /// Print the whole reply as JSON.
    pub json: bool,
    /// Where to save a picture the tool sends back.
    pub out: Option<PathBuf>,
    /// The Flumen data folder, from `--data-dir`.
    pub data_dir: Option<PathBuf>,
    /// The app to name in note history, from `--app`.
    pub app: Option<String>,
    pub command: Command,
}

#[derive(Debug, Default, PartialEq)]
pub enum Command {
    /// `flumen help`, `flumen help <tool>`, `flumen <tool> --help`, or no command at all.
    Help(Option<String>),
    #[default]
    Version,
    /// A tool by the name typed, and its arguments as typed.
    Tool { name: String, args: Vec<String> },
}

/// Reads the arguments after the program name. Options can come anywhere;
/// after a lone `--`, every word is a value, even one that starts with `--`.
pub fn parse(args: Vec<OsString>) -> Result<Invocation, String> {
    let mut inv = Invocation::default();
    let mut words: Vec<String> = Vec::new();
    let mut help = false;
    let mut version = false;
    let mut only_values = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let Some(arg) = arg.to_str().map(str::to_owned) else {
            return Err(format!(
                "{} isn't valid Unicode text",
                arg.to_string_lossy()
            ));
        };
        if only_values || !arg.starts_with('-') || arg == "-" {
            words.push(arg);
            continue;
        }
        if arg == "--" {
            only_values = true;
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (arg.clone(), None),
        };
        let mut value = |name: &str| -> Result<String, String> {
            match inline
                .clone()
                .or_else(|| args.next().and_then(|v| v.into_string().ok()))
            {
                Some(v) if !v.is_empty() => Ok(v),
                _ => Err(format!("{name} needs a value")),
            }
        };
        match flag.as_str() {
            "--json" if inline.is_none() => inv.json = true,
            "--out" => set_once(&mut inv.out, PathBuf::from(value("--out")?), "--out")?,
            "--data-dir" => set_once(
                &mut inv.data_dir,
                PathBuf::from(value("--data-dir")?),
                "--data-dir",
            )?,
            "--app" => set_once(&mut inv.app, value("--app")?, "--app")?,
            "--help" | "-h" if inline.is_none() => help = true,
            "--version" | "-V" if inline.is_none() => version = true,
            _ => {
                // A word like `-5` is a value, not an option.
                if !arg.starts_with("--") && arg[1..].parse::<f64>().is_ok() {
                    words.push(arg);
                    continue;
                }
                return Err(format!(
                    "unknown option {arg}. To pass a value that starts with -, put -- before it"
                ));
            }
        }
    }
    let mut words = words.into_iter();
    inv.command = match words.next() {
        None if version => Command::Version,
        None => Command::Help(None),
        Some(first) if first == "help" => {
            // Extra `name=value` arguments, such as the `model` an agent
            // gives every call, are no reason to fail.
            let mut words = words.filter(|word| !word.contains('='));
            let tool = words.next();
            if let Some(extra) = words.next() {
                return Err(format!("help takes one tool name, not also \"{extra}\""));
            }
            Command::Help(tool)
        }
        Some(name) if help => Command::Help(Some(name)),
        Some(name) => Command::Tool {
            name,
            args: words.collect(),
        },
    };
    Ok(inv)
}

fn set_once<T>(slot: &mut Option<T>, value: T, name: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("{name} is given twice"));
    }
    *slot = Some(value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Invocation, String> {
        parse(words.iter().map(OsString::from).collect())
    }

    #[test]
    fn no_words_is_help_and_help_takes_a_tool() {
        assert_eq!(parse_words(&[]).unwrap().command, Command::Help(None));
        assert_eq!(parse_words(&["help"]).unwrap().command, Command::Help(None));
        assert_eq!(
            parse_words(&["help", "create-page"]).unwrap().command,
            Command::Help(Some("create-page".into()))
        );
        assert_eq!(
            parse_words(&["search", "--help"]).unwrap().command,
            Command::Help(Some("search".into()))
        );
        assert!(parse_words(&["help", "a", "b"]).is_err());
        // Agents add `model` to every call; help ignores it.
        assert_eq!(
            parse_words(&["help", "create_page", "model=claude-opus-5-5"])
                .unwrap()
                .command,
            Command::Help(Some("create_page".into()))
        );
        assert_eq!(
            parse_words(&["help", "model=claude-haiku-5-5"])
                .unwrap()
                .command,
            Command::Help(None)
        );
        assert_eq!(
            parse_words(&["--version"]).unwrap().command,
            Command::Version
        );
    }

    #[test]
    fn options_come_anywhere_and_take_values_both_ways() {
        let inv = parse_words(&[
            "--data-dir",
            r"C:\scratch",
            "read",
            "Plans/Sync",
            "--json",
            "--out=shot.png",
            "--app",
            "codex",
        ])
        .unwrap();
        assert!(inv.json);
        assert_eq!(inv.out, Some(PathBuf::from("shot.png")));
        assert_eq!(inv.data_dir, Some(PathBuf::from(r"C:\scratch")));
        assert_eq!(inv.app.as_deref(), Some("codex"));
        assert_eq!(
            inv.command,
            Command::Tool {
                name: "read".into(),
                args: vec!["Plans/Sync".into()]
            }
        );
    }

    #[test]
    fn bad_options_are_usage_errors() {
        assert!(parse_words(&["search", "--nope"]).is_err());
        assert!(
            parse_words(&["search", "--out"]).is_err(),
            "a value is needed"
        );
        assert!(
            parse_words(&["search", "--out="]).is_err(),
            "an empty value too"
        );
        assert!(parse_words(&["--app", "a", "--app", "b", "x"]).is_err());
        assert!(parse_words(&["--json=yes", "x"]).is_err());
    }

    #[test]
    fn values_that_look_like_options() {
        let inv = parse_words(&["search", "--", "--literal", "-x"]).unwrap();
        assert_eq!(
            inv.command,
            Command::Tool {
                name: "search".into(),
                args: vec!["--literal".into(), "-x".into()]
            }
        );
        let inv = parse_words(&["move", "-5", "-"]).unwrap();
        assert_eq!(
            inv.command,
            Command::Tool {
                name: "move".into(),
                args: vec!["-5".into(), "-".into()]
            }
        );
    }
}
