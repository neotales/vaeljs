const m = Vael.getBuiltInModule("vael:linux/mounts");

export const isAvailable = m.isAvailable;
export const list = m.list;
export const listSync = m.listSync;
export const findMount = m.findMount;
export const findMountSync = m.findMountSync;
export const parseMountinfo = m.parseMountinfo;
