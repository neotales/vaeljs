// The `vael:fs/acl` built-in module as seen by `import ... from "vael:fs/acl"`.
//
// The implementation lives in `vael.js` (spliced from `builtins/fs-acl.js`),
// and calls private host ops registered by `vaeljs-core/src/fs_acl.rs`. This
// file only re-exports the public values so every named export shares identity
// with `Vael.getBuiltInModule("vael:fs/acl")`.
const fsAcl = Vael.getBuiltInModule("vael:fs/acl");

export const AclError = fsAcl.AclError;
export const capabilities = fsAcl.capabilities;
export const getAclSync = fsAcl.getAclSync;
export const getModeSync = fsAcl.getModeSync;
export const getXattrSync = fsAcl.getXattrSync;
export const listXattrsSync = fsAcl.listXattrsSync;
export const removeXattrSync = fsAcl.removeXattrSync;
export const setAclSync = fsAcl.setAclSync;
export const setModeSync = fsAcl.setModeSync;
export const setXattrSync = fsAcl.setXattrSync;
