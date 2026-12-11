// Adapted from nodejs/node v22.14.0 (5d2feb257bcee090e57900eb51720171a6aa92f3); MIT. Generated — do not edit.
import * as common from "../../../shims/common.mjs";
import * as fixtures from "../../../shims/fixtures.mjs";
import { inspect, promisify } from "node:util";
import zlib from "node:zlib";
import assert from "node:assert";
'use strict';




const emptyBuffer = Buffer.alloc(0);

(async function() {
  for (const [ compress, decompress, method ] of [
    [ zlib.deflateRawSync, zlib.inflateRawSync, 'raw sync' ],
    [ zlib.deflateSync, zlib.inflateSync, 'deflate sync' ],
    [ zlib.gzipSync, zlib.gunzipSync, 'gzip sync' ],
    [ zlib.brotliCompressSync, zlib.brotliDecompressSync, 'br sync' ],
    [ promisify(zlib.deflateRaw), promisify(zlib.inflateRaw), 'raw' ],
    [ promisify(zlib.deflate), promisify(zlib.inflate), 'deflate' ],
    [ promisify(zlib.gzip), promisify(zlib.gunzip), 'gzip' ],
    [ promisify(zlib.brotliCompress), promisify(zlib.brotliDecompress), 'br' ],
  ]) {
    const compressed = await compress(emptyBuffer);
    const decompressed = await decompress(compressed);
    assert.deepStrictEqual(
      emptyBuffer, decompressed,
      `Expected ${inspect(compressed)} to match ${inspect(decompressed)} ` +
      `to match for ${method}`);
  }
})().then(common.mustCall());
