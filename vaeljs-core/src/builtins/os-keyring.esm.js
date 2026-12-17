const m = Vael.getBuiltInModule("vael:os/keyring");

export const isAvailable = m.isAvailable;
export const isAvailableAsync = m.isAvailableAsync;
export const wipeSecret = m.wipeSecret;
export const getSecret = m.getSecret;
export const getSecretSync = m.getSecretSync;
export const getSecretString = m.getSecretString;
export const getSecretStringSync = m.getSecretStringSync;
export const saveSecret = m.saveSecret;
export const saveSecretSync = m.saveSecretSync;
export const removeSecret = m.removeSecret;
export const removeSecretSync = m.removeSecretSync;
export const listSecrets = m.listSecrets;
export const listSecretsSync = m.listSecretsSync;
export const listAccounts = m.listAccounts;
export const listAccountsSync = m.listAccountsSync;
