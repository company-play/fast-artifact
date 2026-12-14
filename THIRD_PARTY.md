# Third-party code

## libdeflate

`third_party/libdeflate` is a copy of [libdeflate](https://github.com/ebiggers/libdeflate) 1.27
by Eric Biggers, under the MIT license in `third_party/libdeflate/COPYING`. Its `programs/` and
`scripts/` directories are left out.

One change is applied to it, kept as `third_party/libdeflate-chunk.patch`: the function
`libdeflate_deflate_compress_chunk`. It compresses one chunk of a DEFLATE stream so that the
chunk's output marks no block final and ends on a byte boundary. The outputs of a stream's
chunks, joined in order, are then one ordinary DEFLATE stream. This is what lets a file be
compressed on many cores into a zip entry any unzip reads.

To move to a newer libdeflate: replace the copy with the new release and apply the patch.
