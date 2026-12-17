// The `vael:os/user` built-in module as seen by `import ... from "vael:os/user"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm, and calls private host ops registered by `vaeljs-core/src/os.rs`.

const osUser = Vael.getBuiltInModule("vael:os/user");

export const current = osUser.current;
export const currentAsync = osUser.currentAsync;
export const lookup = osUser.lookup;
export const lookupAsync = osUser.lookupAsync;
export const lookupGroup = osUser.lookupGroup;
export const lookupGroupAsync = osUser.lookupGroupAsync;
export const groups = osUser.groups;
export const groupsAsync = osUser.groupsAsync;
export const isElevated = osUser.isElevated;
