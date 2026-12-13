#!/bin/bash
# Speed and size of fast-artifact's zip against the stock action's, on one Linux machine.
# usage: bench.sh <repo dir> <work dir> [corpus ...]; prints one CELL line per measurement.
# Symbolic links are followed, as the stock action follows them, so a tree with links packs
# more bytes than its files hold: each row carries the bytes really read.
set -euo pipefail
REPO=$(realpath "$1"); WORK=$(realpath "$2"); FA=$REPO/target/release/fast-artifact
CPUS=$(nproc)
cd "$WORK"
[ -d node_modules/archiver ] || npm install --silent archiver@7 unzip-stream@0.3 >/dev/null
export NODE_PATH=$WORK/node_modules

corpora() {
  mkdir -p c && cd c
  if [ ! -d usr-tree ]; then
    mkdir usr-tree
    tar -cf - /usr/lib /usr/share 2>/dev/null | head -c 1073741824 | tar -xf - -C usr-tree 2>/dev/null || true
    # The cut tar leaves links whose targets were never extracted; no zip writer can read those.
    find usr-tree -xtype l -delete
  fi
  [ -d one-tar ] || { mkdir one-tar; tar -cf one-tar/usr.tar -C usr-tree .; }
  [ -d random ] || { mkdir random; head -c 536870912 /dev/urandom > random/random.bin; }
  if [ ! -d logs ]; then
    mkdir logs
    python3 -I -c "
import random
random.seed(7)
levels = ['INFO', 'DEBUG', 'WARN', 'ERROR']
with open('logs/build.log', 'w') as f:
    n = 0
    while f.tell() < 536870912:
        n += 1
        f.write('2026-12-13T09:%02d:%02d.%03dZ %s step %d: compiled module_%d in %d ms (%d of %d)\n' % (n // 60 % 60, n % 60, random.randrange(1000), random.choice(levels), n % 97, random.randrange(5000), random.randrange(9000), n, 4000000))
"
  fi
  if [ ! -d node-modules ]; then
    mkdir node-modules && (cd node-modules && npm init -y >/dev/null && npm install --silent typescript webpack react react-dom next eslint prettier @babel/core jest >/dev/null 2>&1)
  fi
  [ -d rust-target ] || cp -r "$REPO/target/release" rust-target
  for mb in 1 8 64 512; do
    [ -d "tar-${mb}mb" ] || { mkdir "tar-${mb}mb"; head -c $((mb << 20)) one-tar/usr.tar > "tar-${mb}mb/part.tar"; }
  done
  [ -d tiny ] || { mkdir tiny; head -c 4096 one-tar/usr.tar > tiny/tiny.bin; }
  cd ..
}

cell() { echo "CELL {\"corpus\": \"$1\", \"files\": $2, \"raw\": $3, \"what\": \"$4\", \"out\": $5}"; }

corpora
shift 2
[ $# -gt 0 ] || set -- tar-512mb node-modules usr-tree one-tar rust-target logs random tar-64mb tar-8mb tar-1mb tiny
for c in "$@"; do
  dir=c/$c
  files=$(find "$dir" -type f | wc -l); raw=$(find "$dir" -type f -printf '%s\n' | awk '{s+=$1} END {print s+0}')
  cat $(find "$dir" -type f | head -2000) > /dev/null 2>&1 || true
  cell "$c" "$files" "$raw" stock "$(node "$REPO/bench/stock-zip.js" "$dir" - 6)"
  for level in 6 7 8 9; do
    cell "$c" "$files" "$raw" ours "$("$FA" pack "$dir" - $level "$CPUS")"
  done
  for threads in 1 2; do
    [ "$threads" -lt "$CPUS" ] && cell "$c" "$files" "$raw" ours "$("$FA" pack "$dir" - 7 $threads)"
  done
  case $c in tar-512mb|one-tar)
    for kib in 1024 16384; do cell "$c" "$files" "$raw" ours "$("$FA" pack "$dir" - 7 "$CPUS" $kib)"; done
    for level in 10 12; do cell "$c" "$files" "$raw" ours "$("$FA" pack "$dir" - $level "$CPUS")"; done ;;
  esac
  # Compatibility: our zip through Info-ZIP's test and through the stock download action's reader.
  "$FA" pack "$dir" ours.zip 7 "$CPUS" > /dev/null
  unzip -tq ours.zip > /dev/null
  rm -rf x && mkdir x
  took=$(node "$REPO/bench/stock-unzip.js" ours.zip x)
  if diff -r "$dir" x > diff.txt 2>&1; then same=true; else same=false; head -5 diff.txt >&2; fi
  cell "$c" "$files" "$raw" stock-reads-ours "{\"same\": $same, \"unzip\": $took}"
  rm -rf x ours.zip
done
echo BENCH-END
