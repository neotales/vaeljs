// The `keepass` built-in module as seen by `import ... from "vael:keepass"`.
//
// The implementation lives in `vael.js` (spliced from
// `vaeljs_std::keepass::JS_FACADE` when the `vael-keepass` feature is enabled)
// and calls private host ops
// registered by `vaeljs-core/src/keepass.rs`. This file only re-exports the
// public values so every named export shares identity with
// `Vael.getBuiltInModule("vael:keepass")`.
const keepass = Vael.getBuiltInModule("vael:keepass");

export const KeePassError = keepass.KeePassError;
export const create = keepass.create;
export const open = keepass.open;
export const openSync = keepass.openSync;
export const openFile = keepass.openFile;
export const openFileSync = keepass.openFileSync;
export const parseOtpUri = keepass.parseOtpUri;
export const totp = keepass.totp;
export const hotp = keepass.hotp;
export const verifyTotp = keepass.verifyTotp;
export const verifyHotp = keepass.verifyHotp;
export const Database = keepass.Database;
