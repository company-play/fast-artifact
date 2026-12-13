// What the stock upload action's search and zip naming, and the stock download action's
// `pattern` matching, give for a list of cases: `node stock.mjs <cases.json> <out.json>`, run
// from the directory relative patterns start at, with HOME set.
//
// findFilesToUpload, getMultiPathLCA, getUploadZipSpecification and validateFilePath are
// copied from actions/upload-artifact (src/shared/search.ts) and actions/toolkit
// (packages/artifact), both MIT, with their logging kept as returned lines. The glob, the zip
// writer's name cleaning and minimatch are the stock packages themselves.

import * as glob from '@actions/glob'
import * as fs from 'fs'
import * as path from 'path'
import {createRequire} from 'module'

const require = createRequire(import.meta.url)
const {sanitizePath} = require('archiver-utils')
const {Minimatch} = require('minimatch-download')

function getMultiPathLCA(searchPaths) {
  const commonPaths = []
  const splitPaths = []
  let smallestPathLength = Number.MAX_SAFE_INTEGER
  for (const searchPath of searchPaths) {
    const splitSearchPath = path.normalize(searchPath).split(path.sep)
    smallestPathLength = Math.min(smallestPathLength, splitSearchPath.length)
    splitPaths.push(splitSearchPath)
  }
  if (searchPaths[0].startsWith(path.sep)) {
    commonPaths.push(path.sep)
  }
  let splitIndex = 0
  function isPathTheSame() {
    const compare = splitPaths[0][splitIndex]
    for (let i = 1; i < splitPaths.length; i++) {
      if (compare !== splitPaths[i][splitIndex]) {
        return false
      }
    }
    return true
  }
  while (splitIndex < smallestPathLength) {
    if (!isPathTheSame()) {
      break
    }
    commonPaths.push(splitPaths[0][splitIndex])
    splitIndex++
  }
  return path.join(...commonPaths)
}

async function findFilesToUpload(searchPath, includeHiddenFiles) {
  const info = []
  const searchResults = []
  const globber = await glob.create(searchPath, {
    followSymbolicLinks: true,
    implicitDescendants: true,
    omitBrokenSymbolicLinks: true,
    excludeHiddenFiles: !includeHiddenFiles
  })
  const rawSearchResults = await globber.glob()
  const set = new Set()
  for (const searchResult of rawSearchResults) {
    const fileStats = await fs.promises.stat(searchResult)
    if (!fileStats.isDirectory()) {
      searchResults.push(searchResult)
      if (set.has(searchResult.toLowerCase())) {
        info.push(
          `Uploads are case insensitive: ${searchResult} was detected that it will be overwritten by another file with the same path`
        )
      } else {
        set.add(searchResult.toLowerCase())
      }
    }
  }
  const searchPaths = globber.getSearchPaths()
  if (searchPaths.length > 1) {
    info.push(`Multiple search paths detected. Calculating the least common ancestor of all paths`)
    const lcaSearchPath = getMultiPathLCA(searchPaths)
    info.push(`The least common ancestor is ${lcaSearchPath}. This will be the root directory of the artifact`)
    return {files: searchResults, root: lcaSearchPath, info}
  }
  if (searchResults.length === 1 && searchPaths[0] === searchResults[0]) {
    return {files: searchResults, root: path.dirname(searchResults[0]), info}
  }
  return {files: searchResults, root: searchPaths[0] ?? null, info}
}

const invalidArtifactFilePathCharacters = new Map([
  ['"', ' Double quote "'],
  [':', ' Colon :'],
  ['<', ' Less than <'],
  ['>', ' Greater than >'],
  ['|', ' Vertical bar |'],
  ['*', ' Asterisk *'],
  ['?', ' Question mark ?'],
  ['\r', ' Carriage return \\r'],
  ['\n', ' Line feed \\n']
])

function validateFilePath(path) {
  if (!path) {
    throw new Error(`Provided file path input during validation is empty`)
  }
  for (const [invalidCharacterKey, errorMessageForCharacter] of invalidArtifactFilePathCharacters) {
    if (path.includes(invalidCharacterKey)) {
      throw new Error(
        `The path for one of the files in artifact is not valid: ${path}. Contains the following character: ${errorMessageForCharacter}` +
          '\n          \n' +
          `Invalid characters include: ${Array.from(invalidArtifactFilePathCharacters.values()).toString()}` +
          '\n          \n' +
          'The following characters are not allowed in files that are uploaded due to limitations with certain file systems such as NTFS. To maintain file system agnostic behavior, these characters are intentionally not allowed to prevent potential problems with downloads on different file systems.' +
          '\n          '
      )
    }
  }
}

function validateRootDirectory(rootDirectory) {
  if (!fs.existsSync(rootDirectory)) {
    throw new Error(`The provided rootDirectory ${rootDirectory} does not exist`)
  }
  if (!fs.statSync(rootDirectory).isDirectory()) {
    throw new Error(`The provided rootDirectory ${rootDirectory} is not a valid directory`)
  }
}

// getUploadZipSpecification, with each entry's name as the zip writer cleans it and its
// source as the zip writer reads it (a link resolved).
function zipEntries(filesToZip, rootDirectory) {
  validateRootDirectory(rootDirectory)
  const entries = []
  rootDirectory = path.resolve(path.normalize(rootDirectory))
  for (let file of filesToZip) {
    const stats = fs.lstatSync(file, {throwIfNoEntry: false})
    if (!stats) {
      throw new Error(`File ${file} does not exist`)
    }
    if (!stats.isDirectory()) {
      file = path.resolve(path.normalize(file))
      if (!file.startsWith(rootDirectory)) {
        throw new Error(`The rootDirectory: ${rootDirectory} is not a parent directory of the file: ${file}`)
      }
      const uploadPath = file.replace(rootDirectory, '')
      validateFilePath(uploadPath)
      const source = stats.isSymbolicLink() ? fs.realpathSync(file) : file
      entries.push([sanitizePath(uploadPath), source])
    } else {
      const directoryPath = file.replace(rootDirectory, '')
      validateFilePath(directoryPath)
      entries.push([sanitizePath(directoryPath), null])
    }
  }
  return entries
}

const cases = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'))
const searches = []
for (const {path: input, hidden} of cases.searches) {
  try {
    const found = await findFilesToUpload(input, hidden)
    let zip = null
    if (found.files.length > 0) {
      try {
        zip = {entries: zipEntries(found.files, found.root)}
      } catch (error) {
        zip = {error: error.message}
      }
    }
    searches.push({...found, zip})
  } catch (error) {
    searches.push({error: error.message})
  }
}
const patterns = cases.patterns.map(pattern => cases.names.map(name => new Minimatch(pattern).match(name)))
fs.writeFileSync(process.argv[3], JSON.stringify({searches, patterns}))
