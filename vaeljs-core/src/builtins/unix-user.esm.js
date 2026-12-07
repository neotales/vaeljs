const m = Vael.getBuiltInModule("vael:unix/user");

export const isAvailable = m.isAvailable;
export const uid = m.uid;
export const euid = m.euid;
export const gid = m.gid;
export const egid = m.egid;
export const groups = m.groups;
export const groupsSync = m.groupsSync;
export const getPasswd = m.getPasswd;
export const getPasswdSync = m.getPasswdSync;
export const getGroup = m.getGroup;
export const getGroupSync = m.getGroupSync;
export const umask = m.umask;
