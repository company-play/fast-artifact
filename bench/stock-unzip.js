// The stock download action's extraction: actions/toolkit packages/artifact/src/internal/download/download-artifact.ts
const unzip = require('unzip-stream'), fs = require('fs');
const [zip, dir] = [process.argv[2], process.argv[3]];
const t0 = Date.now();
fs.createReadStream(zip, {highWaterMark: 8 << 20})
  .pipe(unzip.Extract({path: dir}))
  .on('close', () => console.log(JSON.stringify({stock_unzip_secs: (Date.now() - t0) / 1000})))
  .on('error', (e) => { console.error(e); process.exit(1); });
