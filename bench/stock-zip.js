// The stock action's zip: actions/toolkit packages/artifact/src/internal/upload/zip.ts
const archiver = require('archiver'), fs = require('fs'), path = require('path');
const [root, out, level] = [process.argv[2], process.argv[3], +(process.argv[4] ?? 6)];
const files = [];
(function walk(dir, prefix) {
  const names = fs.readdirSync(dir).sort();
  if (!names.length && prefix) files.push([null, prefix]);
  for (const n of names) { const p = path.join(dir, n); const s = fs.statSync(p); if (s.isDirectory()) walk(p, prefix + n + '/'); else if (s.isFile()) files.push([p, prefix + n]); }
})(root, '');
const t0 = Date.now();
const zip = archiver.create('zip', {highWaterMark: 8 * 1024 * 1024, zlib: {level}});
let bytes = 0;
const sink = out === '-' ? new (require('stream').Writable)({highWaterMark: 8 << 20, write(c, e, cb) { bytes += c.length; cb(); }}) : fs.createWriteStream(out);
zip.on('error', (e) => { throw e; });
sink.on('finish', () => console.log(JSON.stringify({stock_level: level, secs: (Date.now() - t0) / 1000, zip: out === '-' ? bytes : fs.statSync(out).size, entries: files.length})));
zip.pipe(sink);
// As zip.ts does: a symbolic link is added as the file it points to.
for (const [src, name] of files) src ? zip.file(fs.lstatSync(src).isSymbolicLink() ? fs.realpathSync(src) : src, {name}) : zip.append('', {name});
zip.finalize();
