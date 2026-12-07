const m = Vael.getBuiltInModule("vael:freebsd/jails");

export const isAvailable = m.isAvailable;
export const isJailed = m.isJailed;
export const currentJid = m.currentJid;
export const list = m.list;
export const listSync = m.listSync;
export const get = m.get;
export const getSync = m.getSync;
export const parseJlsJson = m.parseJlsJson;
