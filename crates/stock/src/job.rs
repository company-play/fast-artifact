//! A step of a JavaScript action run as a runner runs it: `node <runs.main>` in the workspace,
//! the inputs as `INPUT_<NAME>` with their defaults filled in, and the runner's variables, among
//! them the results service URL and the runtime token, pointed at a fake.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fake_github::Fake;

use crate::{Action, Error};

/// A runtime token, as the runner hands one to a step, whose scope names `run` and `job` as the
/// results service's run and job.
pub fn runtime_token(run: &str, job: &str) -> String {
    let claims = format!(r#"{{"scp":"Actions.ExampleScope Actions.Results:{run}:{job}"}}"#);
    format!("e30.{}.signature", URL_SAFE_NO_PAD.encode(claims))
}

/// The job a step runs in: what the runner sets for every step, and its directories.
#[derive(Clone, Debug)]
pub struct Job {
    /// `ACTIONS_RESULTS_URL`.
    pub results_url: String,
    /// `ACTIONS_RUNTIME_TOKEN`.
    pub runtime_token: String,
    /// `GITHUB_API_URL`.
    pub api_url: String,
    /// `github.token`, which the runner gives inputs that default to it.
    pub token: String,
    /// `GITHUB_REPOSITORY`, `owner/repo`.
    pub repository: String,
    /// `GITHUB_RUN_ID`.
    pub run_id: String,
    /// `GITHUB_WORKSPACE`, where the step runs.
    pub workspace: PathBuf,
    /// `HOME`.
    pub home: PathBuf,
    /// `RUNNER_TEMP`; the outputs files go here too.
    pub temp: PathBuf,
    /// `RUNNER_DEBUG=1`: the step writes its debug lines.
    pub debug: bool,
    /// The Node program.
    pub node: PathBuf,
    /// More variables, set last.
    pub extra: Vec<(String, String)>,
}

impl Job {
    /// A job against `fake`, of its run and job, with its workspace, home and temporary
    /// directories made under `root`.
    pub fn on(fake: &Fake, root: &Path) -> Result<Self, Error> {
        let made = |name: &str| {
            let path = root.join(name);
            fs::create_dir_all(&path).map_err(|source| Error::Prepare { path: path.clone(), source })?;
            Ok::<_, Error>(path)
        };
        Ok(Self {
            results_url: format!("{}/", fake.addr),
            runtime_token: runtime_token(fake_github::RUN, fake_github::JOB),
            api_url: fake.api(),
            token: fake.inner().rest_token.clone(),
            repository: "o/r".to_owned(),
            run_id: "7".to_owned(),
            workspace: made("workspace")?,
            home: made("home")?,
            temp: made("temp")?,
            debug: false,
            node: PathBuf::from("node"),
            extra: Vec::new(),
        })
    }

    /// The value of a `${{ ... }}` default, for the expressions a runner gives these actions.
    fn evaluate(&self, input: &str, default: &str) -> Result<String, Error> {
        let Some(expression) = default.trim().strip_prefix("${{").and_then(|rest| rest.strip_suffix("}}")) else {
            if default.contains("${{") {
                return Err(Error::Expression { input: input.to_owned(), expression: default.to_owned() });
            }
            return Ok(default.to_owned());
        };
        Ok(match expression.trim() {
            "github.repository" => self.repository.clone(),
            "github.run_id" => self.run_id.clone(),
            "github.token" => self.token.clone(),
            "github.workspace" => self.workspace.to_string_lossy().into_owned(),
            "github.server_url" => "https://github.com".to_owned(),
            "github.api_url" => self.api_url.clone(),
            "runner.temp" => self.temp.to_string_lossy().into_owned(),
            _ => return Err(Error::Expression { input: input.to_owned(), expression: default.to_owned() }),
        })
    }

    /// Every variable the step gets, `GITHUB_OUTPUT` naming `output`: the runner's, then each
    /// declared input as `INPUT_<NAME>` from `inputs` or its default, then [`Job::extra`]. An
    /// input the action does not declare is refused.
    pub fn env(&self, action: &Action, inputs: &[(&str, &str)], output: &Path) -> Result<BTreeMap<String, String>, Error> {
        if let Some((name, _)) = inputs.iter().find(|(name, _)| !action.inputs.iter().any(|declared| declared.name == *name)) {
            return Err(Error::UnknownInput { action: action.dir.clone(), input: (*name).to_owned() });
        }
        let path = |path: &Path| path.to_string_lossy().into_owned();
        let owner = self.repository.split('/').next().unwrap_or_default().to_owned();
        let mut env = BTreeMap::from([
            ("CI".to_owned(), "true".to_owned()),
            ("GITHUB_ACTIONS".to_owned(), "true".to_owned()),
            ("PATH".to_owned(), std::env::var("PATH").unwrap_or_default()),
            ("HOME".to_owned(), path(&self.home)),
            ("RUNNER_OS".to_owned(), if cfg!(target_os = "macos") { "macOS" } else { "Linux" }.to_owned()),
            ("RUNNER_ARCH".to_owned(), if cfg!(target_arch = "aarch64") { "ARM64" } else { "X64" }.to_owned()),
            ("RUNNER_TEMP".to_owned(), path(&self.temp)),
            ("GITHUB_WORKSPACE".to_owned(), path(&self.workspace)),
            ("GITHUB_OUTPUT".to_owned(), path(output)),
            ("GITHUB_SERVER_URL".to_owned(), "https://github.com".to_owned()),
            ("GITHUB_API_URL".to_owned(), self.api_url.clone()),
            ("GITHUB_REPOSITORY".to_owned(), self.repository.clone()),
            ("GITHUB_REPOSITORY_OWNER".to_owned(), owner),
            ("GITHUB_RUN_ID".to_owned(), self.run_id.clone()),
            ("GITHUB_RUN_ATTEMPT".to_owned(), "1".to_owned()),
            ("ACTIONS_RESULTS_URL".to_owned(), self.results_url.clone()),
            ("ACTIONS_RUNTIME_TOKEN".to_owned(), self.runtime_token.clone()),
        ]);
        if self.debug {
            env.insert("RUNNER_DEBUG".to_owned(), "1".to_owned());
        }
        for declared in &action.inputs {
            let value = match inputs.iter().find(|(name, _)| *name == declared.name) {
                Some((_, value)) => (*value).to_owned(),
                None => match &declared.default {
                    Some(default) => self.evaluate(&declared.name, default)?,
                    None => continue,
                },
            };
            env.insert(format!("INPUT_{}", declared.name.replace(' ', "_").to_uppercase()), value);
        }
        env.extend(self.extra.iter().cloned());
        Ok(env)
    }

    /// The step as a command: `node <entry>` in the workspace with only [`Job::env`]'s variables.
    pub fn command(&self, action: &Action, inputs: &[(&str, &str)], output: &Path) -> Result<Command, Error> {
        let mut command = Command::new(&self.node);
        command.arg(&action.entry).current_dir(&self.workspace).env_clear().envs(self.env(action, inputs, output)?);
        Ok(command)
    }

    /// A fresh empty outputs file under [`Job::temp`].
    pub fn output_file(&self) -> Result<PathBuf, Error> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = self.temp.join(format!("output-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::write(&path, "").map_err(|source| Error::Prepare { path: path.clone(), source })?;
        Ok(path)
    }

    /// Runs the step and waits for it.
    pub fn run(&self, action: &Action, inputs: &[(&str, &str)]) -> Result<Ran, Error> {
        let output = self.output_file()?;
        let out = self.command(action, inputs, &output)?.output().map_err(Error::Node)?;
        Ran::read(&action.entry, &out, &output)
    }

    /// Runs `program` with its arguments in place of `node <entry>`, with the variables the
    /// step of `action` gets on `inputs`, and waits for it: a program that does what the action
    /// does, run as its step.
    pub fn run_program(&self, action: &Action, (program, args): (&Path, &[&str]), inputs: &[(&str, &str)]) -> Result<Ran, Error> {
        let output = self.output_file()?;
        let mut command = Command::new(program);
        command.args(args).current_dir(&self.workspace).env_clear().envs(self.env(action, inputs, &output)?);
        let out = command.output().map_err(|source| Error::Program { program: program.to_path_buf(), source })?;
        Ran::read(program, &out, &output)
    }
}

/// How a step ended and what it wrote.
#[derive(Clone, Debug)]
pub struct Ran {
    /// The action's entry file.
    pub entry: PathBuf,
    /// Whether it exited 0.
    pub success: bool,
    /// How it ended, for messages.
    pub status: String,
    /// Its standard output, a line each.
    pub lines: Vec<String>,
    /// Its standard error.
    pub stderr: String,
    /// The outputs it set, by name.
    pub outputs: BTreeMap<String, String>,
}

impl Ran {
    /// The step that `out` tells of, its outputs read from the file `output`.
    pub fn read(entry: &Path, out: &Output, output: &Path) -> Result<Self, Error> {
        let text = fs::read_to_string(output).map_err(|source| Error::Read { path: output.to_path_buf(), source })?;
        Ok(Self {
            entry: entry.to_path_buf(),
            success: out.status.success(),
            status: out.status.to_string(),
            lines: String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            outputs: outputs(&text).ok_or_else(|| Error::Outputs(output.to_path_buf()))?,
        })
    }

    /// The step, or [`Error::Failed`] with all it wrote when it failed.
    pub fn ok(self) -> Result<Self, Error> {
        if self.success {
            return Ok(self);
        }
        Err(Error::Failed { entry: self.entry, status: self.status, stdout: self.lines.join("\n"), stderr: self.stderr })
    }

    /// The messages of the `::<command>::` lines, unescaped, in order.
    pub fn commands(&self, command: &str) -> Vec<String> {
        self.lines.iter().filter_map(|line| message(line, command)).collect()
    }

    /// The lines that are not workflow commands: what `core.info` wrote.
    pub fn info(&self) -> Vec<&str> {
        self.lines.iter().map(String::as_str).filter(|line| !line.starts_with("::")).collect()
    }
}

/// The message of `line` when it is the workflow command `command`, with or without properties.
fn message(line: &str, command: &str) -> Option<String> {
    let rest = line.strip_prefix("::")?.strip_prefix(command)?;
    let (_, text) = rest.split_once("::")?;
    if !(rest.starts_with("::") || rest.starts_with(' ')) {
        return None;
    }
    Some(text.replace("%0D", "\r").replace("%0A", "\n").replace("%25", "%"))
}

/// The outputs in a `GITHUB_OUTPUT` file: `name<<delimiter`, the value's lines, the delimiter.
fn outputs(text: &str) -> Option<BTreeMap<String, String>> {
    let mut outputs = BTreeMap::new();
    let mut lines = text.lines();
    while let Some(head) = lines.next() {
        if let Some((name, value)) = head.split_once('=').filter(|_| !head.contains("<<")) {
            outputs.insert(name.to_owned(), value.to_owned());
            continue;
        }
        let (name, delimiter) = head.split_once("<<")?;
        let mut value = Vec::new();
        loop {
            let line = lines.next()?;
            if line == delimiter {
                break;
            }
            value.push(line);
        }
        outputs.insert(name.to_owned(), value.join("\n"));
    }
    Some(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Input;

    fn action(inputs: &[(&str, Option<&str>)]) -> Action {
        Action {
            dir: PathBuf::from("/a"),
            entry: PathBuf::from("/a/dist/index.js"),
            using: "node24".to_owned(),
            inputs: inputs
                .iter()
                .map(|(name, default)| Input { name: (*name).to_owned(), default: default.map(str::to_owned), required: false })
                .collect(),
            outputs: Vec::new(),
        }
    }

    fn job() -> Job {
        Job {
            results_url: "http://127.0.0.1:1/".to_owned(),
            runtime_token: runtime_token("run-a", "job-a"),
            api_url: "http://127.0.0.1:1/api".to_owned(),
            token: "tok".to_owned(),
            repository: "o/r".to_owned(),
            run_id: "7".to_owned(),
            workspace: PathBuf::from("/ws"),
            home: PathBuf::from("/home"),
            temp: PathBuf::from("/tmp/runner"),
            debug: false,
            node: PathBuf::from("node"),
            extra: vec![("FAST_ARTIFACT_BIN".to_owned(), "/bin/fa".to_owned())],
        }
    }

    #[test]
    fn inputs_get_their_defaults_and_the_runner_variables_are_set() {
        let action = action(&[
            ("name", Some("artifact")),
            ("path", None),
            ("run-id", Some("${{ github.run_id }}")),
            ("repository", Some("${{ github.repository }}")),
            ("github-token", Some("${{ github.token }}")),
            ("merge multiple", Some("false")),
            ("pattern", None),
        ]);
        let env = job().env(&action, &[("path", "dist/"), ("merge multiple", "true")], Path::new("/tmp/out")).unwrap();
        let get = |key: &str| env.get(key).map(String::as_str);
        assert_eq!(get("INPUT_NAME"), Some("artifact"));
        assert_eq!(get("INPUT_PATH"), Some("dist/"));
        assert_eq!(get("INPUT_RUN-ID"), Some("7"));
        assert_eq!(get("INPUT_REPOSITORY"), Some("o/r"));
        assert_eq!(get("INPUT_GITHUB-TOKEN"), Some("tok"));
        assert_eq!(get("INPUT_MERGE_MULTIPLE"), Some("true"));
        assert_eq!(get("INPUT_PATTERN"), None, "no value and no default: not set");
        assert_eq!(get("ACTIONS_RESULTS_URL"), Some("http://127.0.0.1:1/"));
        assert_eq!(get("GITHUB_OUTPUT"), Some("/tmp/out"));
        assert_eq!(get("GITHUB_WORKSPACE"), Some("/ws"));
        assert_eq!(get("GITHUB_REPOSITORY_OWNER"), Some("o"));
        assert_eq!(get("RUNNER_TEMP"), Some("/tmp/runner"));
        assert_eq!(get("FAST_ARTIFACT_BIN"), Some("/bin/fa"));
        assert_eq!(get("RUNNER_DEBUG"), None);
        let token = get("ACTIONS_RUNTIME_TOKEN").unwrap();
        let claims = URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap();
        assert_eq!(claims, br#"{"scp":"Actions.ExampleScope Actions.Results:run-a:job-a"}"#);
    }

    #[test]
    fn unknown_inputs_and_expressions_are_refused() {
        let error = job().env(&action(&[("name", None)]), &[("nmae", "x")], Path::new("/o")).unwrap_err();
        assert_eq!(error.to_string(), "/a declares no input nmae");
        let error = job().env(&action(&[("when", Some("${{ github.event.time }}"))]), &[], Path::new("/o")).unwrap_err();
        assert_eq!(error.to_string(), "the default of input when is ${{ github.event.time }}, which this runner does not evaluate");
        let error = job().env(&action(&[("mixed", Some("x-${{ github.run_id }}"))]), &[], Path::new("/o")).unwrap_err();
        assert!(matches!(error, Error::Expression { .. }));
    }

    #[test]
    fn the_command_runs_node_on_the_entry_in_the_workspace_with_only_the_step_variables() {
        let command = job().command(&action(&[]), &[], Path::new("/o")).unwrap();
        assert_eq!(command.get_program(), "node");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["/a/dist/index.js"]);
        assert_eq!(command.get_current_dir(), Some(Path::new("/ws")));
        let envs: BTreeMap<_, _> = command.get_envs().collect();
        assert!(envs.keys().all(|key| key.to_str().is_some_and(|key| key == "PATH" || key == "HOME" || key == "CI" || key.contains('_'))));
    }

    #[test]
    fn workflow_commands_and_outputs_are_read_back() {
        assert_eq!(message("::error::a%0Ab%25c%0D", "error").as_deref(), Some("a\nb%c\r"));
        assert_eq!(message("::error file=x,line=1::bad", "error").as_deref(), Some("bad"));
        assert_eq!(message("::errors::x", "error"), None);
        assert_eq!(message("plain", "error"), None);
        let text = "artifact-id<<ghadelimiter_1\n12\nghadelimiter_1\nmulti<<EOF\na\nb\nEOF\nold=style\n";
        let read = outputs(text).unwrap();
        assert_eq!(read["artifact-id"], "12");
        assert_eq!(read["multi"], "a\nb");
        assert_eq!(read["old"], "style");
        assert_eq!(outputs("name<<EOF\nnever closed\n"), None);
    }
}
