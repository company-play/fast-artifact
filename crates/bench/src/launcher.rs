//! The JavaScript entry file of the two actions, kept here as text and written out where it is
//! run: a runner gives the artifact service's token only to a JavaScript or a container action, so
//! each action needs a file for Node to start. A release carries the written files; the
//! repository holds none.

use std::fs;
use std::path::Path;

use crate::{Error, io};

/// The entry file: it starts the binary with its own directory's name, `upload` or `download`.
pub const ENTRY: &str = r#"// The fast-artifact step: runs the native binary with this action's name, upload or download. The
// binary reads the inputs (INPUT_*), the runtime token and results URL, GITHUB_OUTPUT and the rest
// from this action's environment. A runner hands that token only to a JavaScript or a container
// action, so this file is the whole of the JavaScript: it is written out when a release is cut.
'use strict'

const fs = require('fs')
const path = require('path')
const {spawnSync} = require('child_process')

// Writes a workflow error and ends the step failed.
function fail(message) {
  const text = message.replace(/%/g, '%25').replace(/\r/g, '%0D').replace(/\n/g, '%0A')
  process.stdout.write(`::error::${text}\n`)
  process.exit(1)
}

// The binary this release carries for this machine, beside the action: dist/fast-artifact-<os>-<cpu>.
const bundled = path.join(__dirname, '..', 'dist', `fast-artifact-${process.platform}-${process.arch}`)

// Whether `file` is a program this step can run.
function runnable(file) {
  try {
    fs.accessSync(file, fs.constants.X_OK)
    return fs.statSync(file).isFile()
  } catch {
    return false
  }
}

// The binary: FAST_ARTIFACT_BIN if set, else the one this release carries, else fast-artifact on
// PATH; null when none is there.
function locate() {
  if (process.env.FAST_ARTIFACT_BIN) {
    return process.env.FAST_ARTIFACT_BIN
  }
  if (runnable(bundled)) {
    return bundled
  }
  for (const dir of (process.env.PATH || '').split(path.delimiter)) {
    if (dir && runnable(path.join(dir, 'fast-artifact'))) {
      return path.join(dir, 'fast-artifact')
    }
  }
  return null
}

const binary = locate()
if (!binary) {
  fail(
    `fast-artifact has no binary for ${process.platform} ${process.arch} in this release (${bundled} is not there). ` +
      'It is also looked for at the path in FAST_ARTIFACT_BIN and as fast-artifact in each directory of PATH.'
  )
}
const run = spawnSync(binary, [path.basename(__dirname)], {stdio: 'inherit', env: process.env})
if (run.error) {
  fail(`Running ${binary} failed: ${run.error.message}`)
}
if (run.status === null) {
  fail(`${binary} was ended by ${run.signal}`)
}
process.exit(run.status)
"#;

/// The two actions' directories under the repository.
pub const ACTIONS: [&str; 2] = ["upload", "download"];

/// Writes `index.js` into each action's directory under `repo`.
pub fn write(repo: &Path) -> Result<(), Error> {
    for action in ACTIONS {
        let file = repo.join(action).join("index.js");
        fs::write(&file, ENTRY).map_err(io("writing", &file))?;
    }
    Ok(())
}
