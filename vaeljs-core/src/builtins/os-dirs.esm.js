// The `vael:os/dirs` built-in module as seen by `import ... from "vael:os/dirs"`.
//
// The module object lives in `vael.js`, which the runtime evaluates once per
// realm, and calls private host ops registered by `vaeljs-core/src/os.rs`.

const osDirs = Vael.getBuiltInModule("vael:os/dirs");

export const cacheDir = osDirs.cacheDir;
export const configDir = osDirs.configDir;
export const dataDir = osDirs.dataDir;
export const desktopDir = osDirs.desktopDir;
export const documentsDir = osDirs.documentsDir;
export const downloadsDir = osDirs.downloadsDir;
export const homeDir = osDirs.homeDir;
export const localDataDir = osDirs.localDataDir;
export const picturesDir = osDirs.picturesDir;
export const runtimeDir = osDirs.runtimeDir;
export const specialFolder = osDirs.specialFolder;
export const stateDir = osDirs.stateDir;
export const tempDir = osDirs.tempDir;
export const xdgDirs = osDirs.xdgDirs;
