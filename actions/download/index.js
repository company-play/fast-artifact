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

// The binary: FAST_ARTIFACT_BIN if set, else fast-artifact on PATH; null when neither is there.
function locate() {
  if (process.env.FAST_ARTIFACT_BIN) {
    return process.env.FAST_ARTIFACT_BIN
  }
  for (const dir of (process.env.PATH || '').split(path.delimiter)) {
    if (!dir) {
      continue
    }
    const candidate = path.join(dir, 'fast-artifact')
    try {
      fs.accessSync(candidate, fs.constants.X_OK)
      if (fs.statSync(candidate).isFile()) {
        return candidate
      }
    } catch {
      // Not here; try the next directory.
    }
  }
  return null
}

const binary = locate()
if (!binary) {
  fail(
    'The fast-artifact binary was not found. It is looked for at the path in FAST_ARTIFACT_BIN, ' +
      `then as fast-artifact in each directory of PATH (${process.env.PATH || ''}).`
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
