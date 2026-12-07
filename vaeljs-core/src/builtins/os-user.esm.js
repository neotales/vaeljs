// The `vael:os/user` built-in module as seen by `import ... from "vael:os/user"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm, and calls private host ops registered by `vaeljs-core/src/os.rs`.

const osUser = Vael.getBuiltInModule("vael:os/user");

export const current = osUser.current;
export const lookup = osUser.lookup;
export const lookupGroup = osUser.lookupGroup;
export const groups = osUser.groups;
export const isElevated = osUser.isElevated;
