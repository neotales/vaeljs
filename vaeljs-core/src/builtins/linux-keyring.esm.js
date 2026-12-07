const m = Vael.getBuiltInModule("vael:linux/keyring");

export const isAvailable = m.isAvailable;
export const getSecret = m.getSecret;
export const getSecretSync = m.getSecretSync;
export const getSecretString = m.getSecretString;
export const getSecretStringSync = m.getSecretStringSync;
export const saveSecret = m.saveSecret;
export const saveSecretSync = m.saveSecretSync;
export const removeSecret = m.removeSecret;
export const removeSecretSync = m.removeSecretSync;
export const listKeys = m.listKeys;
export const listKeysSync = m.listKeysSync;
export const setKeyTimeout = m.setKeyTimeout;
export const setKeyTimeoutSync = m.setKeyTimeoutSync;
