//! Inputs, outputs and workflow commands, as `@actions/core` reads and writes them.
//!
//! The runner hands a JavaScript action each input as `INPUT_<NAME>`: the name upper-cased with
//! spaces turned to `_` (a `-` stays). Outputs are appended to the file `GITHUB_OUTPUT` names,
//! each as `name<<delimiter`, the value, and the delimiter, on lines of their own. Messages are
//! lines on standard output: `::warning::text` and the like, with `%`, CR and LF escaped.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Error;
use crate::js;

/// Where inputs and settings are read from.
pub trait Env {
    /// The variable `key`, or `None` when it is not set.
    fn var(&self, key: &str) -> Option<String>;
}

/// The process environment. A value that is not UTF-8 is read lossily, as Node reads it.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessEnv;

impl Env for ProcessEnv {
    fn var(&self, key: &str) -> Option<String> {
        std::env::var_os(key).map(|value| value.to_string_lossy().into_owned())
    }
}

impl Env for BTreeMap<String, String> {
    fn var(&self, key: &str) -> Option<String> {
        self.get(key).cloned()
    }
}

impl Env for [(&str, &str)] {
    fn var(&self, key: &str) -> Option<String> {
        self.iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| (*value).to_owned())
    }
}

/// The variable the runner sets for the input `name`.
pub fn input_key(name: &str) -> String {
    format!("INPUT_{}", name.replace(' ', "_").to_uppercase())
}

/// The input `name` untrimmed: its variable, or `default` when the variable is not set at all.
///
/// The runner sets every input the action's `action.yml` declares, filling in its default, so
/// `default` only matters when the binary runs without the action around it.
fn raw_input(env: &(impl Env + ?Sized), name: &str, default: &str) -> String {
    env.var(&input_key(name))
        .unwrap_or_else(|| default.to_owned())
}

/// `core.getInput(name, { required })`: trimmed; a required input fails when empty before trimming.
pub fn get_input(
    env: &(impl Env + ?Sized),
    name: &str,
    default: &str,
    required: bool,
) -> Result<String, Error> {
    let value = raw_input(env, name, default);
    if required && value.is_empty() {
        return Err(Error::Required(name.to_owned()));
    }
    Ok(js::trim(&value).to_owned())
}

/// `core.getBooleanInput(name)`: one of `true`, `True`, `TRUE`, `false`, `False`, `FALSE`.
pub fn get_boolean_input(
    env: &(impl Env + ?Sized),
    name: &str,
    default: &str,
) -> Result<bool, Error> {
    match get_input(env, name, default, false)?.as_str() {
        "true" | "True" | "TRUE" => Ok(true),
        "false" | "False" | "FALSE" => Ok(false),
        _ => Err(Error::NotBoolean(name.to_owned())),
    }
}

/// A message's text with `%`, CR and LF escaped.
pub fn escape_data(text: &str) -> String {
    text.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// A command property's value with `%`, CR, LF, `:` and `,` escaped.
pub fn escape_property(text: &str) -> String {
    escape_data(text).replace(':', "%3A").replace(',', "%2C")
}

/// The line `::command key=value,...::message`; properties with empty values are left out.
pub fn command(name: &str, properties: &[(&str, &str)], message: &str) -> String {
    let mut line = format!("::{name}");
    let mut first = true;
    for (key, value) in properties.iter().filter(|(_, value)| !value.is_empty()) {
        line.push(if first { ' ' } else { ',' });
        first = false;
        line.push_str(key);
        line.push('=');
        line.push_str(&escape_property(value));
    }
    line.push_str("::");
    line.push_str(&escape_data(message));
    line
}

static FAILED: AtomicBool = AtomicBool::new(false);

/// A line the actions write, to be written in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Log {
    /// `core.debug`: shown only when step debug logging is on.
    Debug(String),
    /// `core.info`: a plain line.
    Info(String),
    /// `core.notice`.
    Notice(String),
    /// `core.warning`.
    Warning(String),
    /// `core.error`.
    Error(String),
    /// `core.setFailed`: an error line, and the step ends failed while it carries on.
    Failed(String),
}

impl Log {
    /// The line as it goes to standard output.
    pub fn line(&self) -> String {
        match self {
            Self::Debug(text) => command("debug", &[], text),
            Self::Info(text) => text.clone(),
            Self::Notice(text) => command("notice", &[], text),
            Self::Warning(text) => command("warning", &[], text),
            Self::Error(text) | Self::Failed(text) => command("error", &[], text),
        }
    }

    /// Writes the line; a [`Log::Failed`] also marks the step failed.
    pub fn emit(&self) {
        if matches!(self, Self::Failed(_)) {
            FAILED.store(true, Ordering::Relaxed);
        }
        println!("{}", self.line());
    }
}

/// `core.debug`.
pub fn debug(message: &str) {
    Log::Debug(message.to_owned()).emit();
}

/// `core.info`.
pub fn info(message: &str) {
    Log::Info(message.to_owned()).emit();
}

/// `core.notice`.
pub fn notice(message: &str) {
    Log::Notice(message.to_owned()).emit();
}

/// `core.warning`.
pub fn warning(message: &str) {
    Log::Warning(message.to_owned()).emit();
}

/// `core.error`.
pub fn error(message: &str) {
    Log::Error(message.to_owned()).emit();
}

/// `core.setFailed`: writes the error and marks the step failed; the caller carries on.
pub fn set_failed(message: &str) {
    Log::Failed(message.to_owned()).emit();
}

/// Whether [`set_failed`] was called.
pub fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

/// The exit code the step ends with: 1 once [`set_failed`] was called, else 0.
pub fn exit_code() -> std::process::ExitCode {
    if failed() {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

/// A fresh `ghadelimiter_<random UUID>`.
pub fn delimiter() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut bytes))
        .map_err(Error::Random)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "ghadelimiter_{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// The text appended to the output file for one output, ending in a newline.
pub fn output_record(name: &str, value: &str, delimiter: &str) -> Result<String, Error> {
    if name.contains(delimiter) {
        return Err(Error::DelimiterInName(delimiter.to_owned()));
    }
    if value.contains(delimiter) {
        return Err(Error::DelimiterInValue(delimiter.to_owned()));
    }
    Ok(format!("{name}<<{delimiter}\n{value}\n{delimiter}\n"))
}

/// `core.setOutput`: appended to the `GITHUB_OUTPUT` file, or, with no such file named, written
/// as the old `::set-output` command after an empty line.
pub fn set_output(env: &(impl Env + ?Sized), name: &str, value: &str) -> Result<(), Error> {
    let path = env.var("GITHUB_OUTPUT").unwrap_or_default();
    if path.is_empty() {
        println!();
        println!("{}", command("set-output", &[("name", name)], value));
        return Ok(());
    }
    if !std::path::Path::new(&path).exists() {
        return Err(Error::MissingOutputFile(path));
    }
    let record = output_record(name, value, &delimiter()?)?;
    OpenOptions::new()
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(record.as_bytes()))
        .map_err(|source| Error::Output { path, source })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_names_are_upper_cased_with_spaces_turned_to_underscores() {
        assert_eq!(input_key("if-no-files-found"), "INPUT_IF-NO-FILES-FOUND");
        assert_eq!(input_key("my input"), "INPUT_MY_INPUT");
    }

    #[test]
    fn inputs_are_trimmed_and_required_ones_checked_before_trimming() {
        let env = [("INPUT_PATH", "  dist/ \n"), ("INPUT_BLANK", "   ")];
        assert_eq!(get_input(&env[..], "path", "", true).unwrap(), "dist/");
        assert_eq!(get_input(&env[..], "blank", "", true).unwrap(), "");
        assert_eq!(
            get_input(&env[..], "missing", "", true)
                .unwrap_err()
                .to_string(),
            "Input required and not supplied: missing"
        );
        assert_eq!(
            get_input(&env[..], "missing", "artifact", false).unwrap(),
            "artifact"
        );
    }

    #[test]
    fn booleans_take_six_spellings() {
        let env = [("INPUT_A", "True"), ("INPUT_B", "yes"), ("INPUT_C", "")];
        assert!(get_boolean_input(&env[..], "a", "false").unwrap());
        for name in ["b", "c"] {
            let error = get_boolean_input(&env[..], name, "false")
                .unwrap_err()
                .to_string();
            assert_eq!(
                error,
                format!(
                    "Input does not meet YAML 1.2 \"Core Schema\" specification: {name}\nSupport boolean input list: `true | True | TRUE | false | False | FALSE`"
                )
            );
        }
    }

    #[test]
    fn commands_escape_data_and_properties() {
        assert_eq!(
            Log::Warning("50% done\r\nnext".into()).line(),
            "::warning::50%25 done%0D%0Anext"
        );
        assert_eq!(Log::Debug("a:b".into()).line(), "::debug::a:b");
        assert_eq!(Log::Failed("bad".into()).line(), "::error::bad");
        assert_eq!(Log::Info("plain %".into()).line(), "plain %");
        assert_eq!(
            command(
                "error",
                &[("file", "a,b:c"), ("line", ""), ("col", "3")],
                "m"
            ),
            "::error file=a%2Cb%3Ac,col=3::m"
        );
    }

    #[test]
    fn outputs_use_a_heredoc_with_a_fresh_delimiter() {
        let delimiter = delimiter().unwrap();
        assert_eq!(delimiter.len(), "ghadelimiter_".len() + 36);
        assert_eq!(&delimiter[13 + 14..13 + 15], "4");
        assert_eq!(
            output_record("artifact-id", "12", "D").unwrap(),
            "artifact-id<<D\n12\nD\n"
        );
        assert!(matches!(
            output_record("x", "aDb", "D"),
            Err(Error::DelimiterInValue(_))
        ));
        assert!(matches!(
            output_record("xD", "a", "D"),
            Err(Error::DelimiterInName(_))
        ));
    }

    #[test]
    fn set_output_appends_to_the_named_file() {
        let dir = std::env::temp_dir().join(format!("inputs-output-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("output");
        std::fs::write(&file, "before\n").unwrap();
        let path = file.to_string_lossy().into_owned();
        let env = [("GITHUB_OUTPUT", path.as_str())];
        set_output(&env[..], "download-path", "/w/out").unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "before");
        assert!(lines[1].starts_with("download-path<<ghadelimiter_"));
        assert_eq!(lines[2], "/w/out");
        assert_eq!(lines[3], &lines[1]["download-path<<".len()..]);
        let gone = [("GITHUB_OUTPUT", "/nonexistent/output")];
        assert_eq!(
            set_output(&gone[..], "a", "b").unwrap_err().to_string(),
            "Missing file at path: /nonexistent/output"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
