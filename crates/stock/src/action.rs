//! A JavaScript action as its `action.yml` declares it: the file Node runs, the inputs with their
//! defaults and whether each is required, and the outputs.

use std::fs;
use std::path::{Path, PathBuf};

use yaml_rust2::{Yaml, YamlLoader};

use crate::Error;

/// One declared input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    /// Its name, as `with:` gives it.
    pub name: String,
    /// Its default, as written: a value or an expression like `${{ github.run_id }}`.
    pub default: Option<String>,
    /// Whether `required: true` is set.
    pub required: bool,
}

/// A JavaScript action unpacked in a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// The action's directory, where its `action.yml` is.
    pub dir: PathBuf,
    /// The file Node runs: `runs.main` under `dir`.
    pub entry: PathBuf,
    /// The Node major the action asks for, as `runs.using` names it (`node24`).
    pub using: String,
    /// Every declared input, in the file's order.
    pub inputs: Vec<Input>,
    /// Every declared output's name, in the file's order.
    pub outputs: Vec<String>,
}

impl Action {
    /// Reads `dir/action.yml`. Fails unless it is a Node action whose entry file exists.
    pub fn load(dir: &Path) -> Result<Self, Error> {
        let path = dir.join("action.yml");
        let text = fs::read_to_string(&path).map_err(|source| Error::Read { path: path.clone(), source })?;
        let invalid = |what: String| Error::ActionFile { path: path.clone(), what };
        let docs = YamlLoader::load_from_str(&text).map_err(|error| invalid(error.to_string()))?;
        let doc = docs.first().ok_or_else(|| invalid("no document".to_owned()))?;
        let using = doc["runs"]["using"].as_str().unwrap_or_default();
        if !using.starts_with("node") {
            return Err(invalid(format!("runs.using is `{using}`, not a Node version")));
        }
        let main = doc["runs"]["main"].as_str().ok_or_else(|| invalid("no runs.main".to_owned()))?;
        let entry = dir.join(main);
        if !entry.is_file() {
            return Err(invalid(format!("runs.main {} is not a file", entry.display())));
        }
        let mut inputs = Vec::new();
        if let Some(declared) = doc["inputs"].as_hash() {
            for (name, spec) in declared {
                let name = name.as_str().ok_or_else(|| invalid("an input name is not text".to_owned()))?;
                let required = spec["required"].as_bool().unwrap_or(false);
                inputs.push(Input { name: name.to_owned(), default: scalar(&spec["default"]), required });
            }
        }
        let mut outputs = Vec::new();
        if let Some(declared) = doc["outputs"].as_hash() {
            for name in declared.keys() {
                outputs.push(name.as_str().ok_or_else(|| invalid("an output name is not text".to_owned()))?.to_owned());
            }
        }
        Ok(Self { dir: dir.to_path_buf(), entry, using: using.to_owned(), inputs, outputs })
    }
}

/// A scalar as the runner reads it into an input, or `None` when there is none.
fn scalar(value: &Yaml) -> Option<String> {
    match value {
        Yaml::String(text) | Yaml::Real(text) => Some(text.clone()),
        Yaml::Integer(number) => Some(number.to_string()),
        Yaml::Boolean(flag) => Some(flag.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("stock-action-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("dist")).unwrap();
        dir
    }

    #[test]
    fn the_entry_and_the_inputs_come_from_action_yml() {
        let dir = dir("load");
        fs::write(dir.join("dist/index.js"), "").unwrap();
        fs::write(
            dir.join("action.yml"),
            "name: x\ninputs:\n  name:\n    default: 'artifact'\n  path:\n    required: true\n  level:\n    default: 6\n  \
             flag:\n    default: false\n  run-id:\n    default: ${{ github.run_id }}\n  long:\n    description: >\n      folded\n    \
             default: 'x'\noutputs:\n  first:\n    description: a\n  second:\n    description: b\nruns:\n  using: 'node24'\n  \
             main: 'dist/index.js'\n",
        )
        .unwrap();
        let action = Action::load(&dir).unwrap();
        assert_eq!(action.entry, dir.join("dist/index.js"));
        assert_eq!(action.using, "node24");
        let required: Vec<&str> = action.inputs.iter().filter(|i| i.required).map(|i| i.name.as_str()).collect();
        assert_eq!(required, ["path"]);
        assert_eq!(action.outputs, ["first", "second"]);
        let inputs: Vec<(&str, Option<&str>)> = action.inputs.iter().map(|i| (i.name.as_str(), i.default.as_deref())).collect();
        assert_eq!(
            inputs,
            [
                ("name", Some("artifact")),
                ("path", None),
                ("level", Some("6")),
                ("flag", Some("false")),
                ("run-id", Some("${{ github.run_id }}")),
                ("long", Some("x"))
            ]
        );
    }

    #[test]
    fn an_action_that_is_not_node_or_has_no_entry_file_is_refused() {
        let dir = dir("refused");
        fs::write(dir.join("action.yml"), "runs:\n  using: composite\n  steps: []\n").unwrap();
        assert!(Action::load(&dir).unwrap_err().to_string().ends_with("runs.using is `composite`, not a Node version"));
        fs::write(dir.join("action.yml"), "runs:\n  using: node24\n  main: dist/missing.js\n").unwrap();
        assert!(Action::load(&dir).unwrap_err().to_string().contains("dist/missing.js is not a file"));
        assert!(matches!(Action::load(&dir.join("nowhere")), Err(Error::Read { .. })));
    }
}
