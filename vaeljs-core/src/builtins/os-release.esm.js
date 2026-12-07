// The `vael:os/release` built-in module as seen by `import ... from "vael:os/release"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm, and calls private host ops registered by `vaeljs-core/src/os.rs`.

const osRelease = Vael.getBuiltInModule("vael:os/release");

export const release = osRelease.release;
export const parseOsRelease = osRelease.parseOsRelease;
export const parseSystemVersionPlist = osRelease.parseSystemVersionPlist;
