// The stock download action's extraction: actions/toolkit packages/artifact/src/internal/download/download-artifact.ts
// The file is read in Node's default 64 KiB pieces: unzip-stream holds its whole backlog in memory, and
// 8 MiB pieces from a local file made it pass 15 GB on a 20,000-entry zip, stock-written or ours.
const unzip = require('unzip-stream'), fs = require('fs');
const [zip, dir] = [process.argv[2], process.argv[3]];
const t0 = Date.now();
fs.createReadStream(zip)
  .pipe(unzip.Extract({path: dir}))
  .on('close', () => console.log(JSON.stringify({stock_unzip_secs: (Date.now() - t0) / 1000})))
  .on('error', (e) => { console.error(e); process.exit(1); });
