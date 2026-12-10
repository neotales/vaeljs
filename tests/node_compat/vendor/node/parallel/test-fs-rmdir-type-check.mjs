// Adapted from nodejs/node v22.14.0 (5d2feb257bcee090e57900eb51720171a6aa92f3); MIT. Generated — do not edit.
import * as common from "../../../shims/common.mjs";
import * as fixtures from "../../../shims/fixtures.mjs";
import assert from "node:assert";
import fs from "node:fs";
'use strict';





[false, 1, [], {}, null, undefined].forEach((i) => {
  assert.throws(
    () => fs.rmdir(i, common.mustNotCall()),
    {
      code: 'ERR_INVALID_ARG_TYPE',
      name: 'TypeError'
    }
  );
  assert.throws(
    () => fs.rmdirSync(i),
    {
      code: 'ERR_INVALID_ARG_TYPE',
      name: 'TypeError'
    }
  );
});
