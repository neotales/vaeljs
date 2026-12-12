/// <reference path="../types/node/crypto.d.ts" />

import { generateKeyPairSync, type GeneratedKey, type KeyObject, type KeyPairOptions } from "node:crypto";

const publicEncoding = {
  namedCurve: "P-256",
  publicKeyEncoding: { format: "pem", type: "spki" },
} satisfies KeyPairOptions;
const privateEncoding = {
  namedCurve: "P-256",
  privateKeyEncoding: { format: "der", type: "pkcs8" },
} satisfies KeyPairOptions;

const publicResult = generateKeyPairSync("ec", publicEncoding);
const privateResult = generateKeyPairSync("ec", privateEncoding);
const handles = generateKeyPairSync("ec", { namedCurve: "P-256" });
type Equal<A, B> = [A] extends [B] ? [B] extends [A] ? true : false : false;
type Check<T extends true> = T;
export type Checks = [
  Check<Equal<typeof publicResult.publicKey, GeneratedKey>>,
  Check<Equal<typeof privateResult.privateKey, GeneratedKey>>,
  Check<Equal<typeof handles.publicKey, KeyObject>>,
  Check<Equal<typeof handles.privateKey, KeyObject>>,
];
