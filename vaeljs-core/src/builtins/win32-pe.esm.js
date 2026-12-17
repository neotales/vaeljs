const m = Vael.getBuiltInModule("vael:win32/pe");

export const isAvailable = m.isAvailable;
export const canVerifySignature = m.canVerifySignature;
export const parseVersionInfo = m.parseVersionInfo;
export const readVersionInfo = m.readVersionInfo;
export const readVersionInfoSync = m.readVersionInfoSync;
export const verifySignature = m.verifySignature;
export const verifySignatureSync = m.verifySignatureSync;
