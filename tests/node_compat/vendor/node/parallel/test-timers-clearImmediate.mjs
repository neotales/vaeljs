// Adapted from nodejs/node v22.14.0 (5d2feb257bcee090e57900eb51720171a6aa92f3); MIT. Generated — do not edit.
import * as common from "../../../shims/common.mjs";
import * as fixtures from "../../../shims/fixtures.mjs";

'use strict';


const N = 3;

function next() {
  const fn = common.mustCall(() => clearImmediate(immediate));
  const immediate = setImmediate(fn);
}

for (let i = 0; i < N; i++) {
  next();
}
