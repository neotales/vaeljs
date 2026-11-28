// Adapted from nodejs/node v22.14.0 test/parallel/test-stream-transform-callback-twice.js (MIT)

import * as common from "../../../shims/common.mjs";
import { Transform } from "node:stream";

const stream = new Transform({
  transform(chunk, enc, cb) { cb(); cb(); }
});

stream.on('error', common.expectsError({
  name: 'Error',
  message: 'Callback called multiple times',
  code: 'ERR_MULTIPLE_CALLBACK'
}));

stream.write('foo');

common.verifyMustCalls();
