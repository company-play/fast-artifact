// The fast-artifact download step: runs the native binary, which reads the inputs (INPUT_*), the
// runtime token and results URL, GITHUB_OUTPUT and the rest from this action's environment.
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
const run = spawnSync(binary, ['download'], {stdio: 'inherit', env: process.env})
if (run.error) {
  fail(`Running ${binary} failed: ${run.error.message}`)
}
if (run.status === null) {
  fail(`${binary} was ended by ${run.signal}`)
}
process.exit(run.status)
