// The `archive` built-in module as seen by `import ... from "vael:archive"`.
//
// The implementation lives in `vael.js` (spliced from `builtins/archive.js` when
// the `vael-archive` feature is enabled), and calls private host ops registered
// by `vaeljs-core/src/archive.rs`. This file only re-exports the public values so
// every named export shares identity with `Vael.getBuiltInModule("vael:archive")`.
const archive = Vael.getBuiltInModule("vael:archive");

export const ArchiveError = archive.ArchiveError;
export const create = archive.create;
export const createSync = archive.createSync;
export const detectFormat = archive.detectFormat;
export const extract = archive.extract;
export const extractSync = archive.extractSync;
export const list = archive.list;
export const listSync = archive.listSync;
export const packBytesSync = archive.packBytesSync;
export const readEntry = archive.readEntry;
export const readEntrySync = archive.readEntrySync;
export const unpackBytesSync = archive.unpackBytesSync;
