// The `config` built-in module as seen by `import ... from "vael:config"`.
const config = Vael.getBuiltInModule("vael:config");

export const ConfigError = config.ConfigError;
export const SecretValue = config.SecretValue;
export const ConfigSnapshot = config.ConfigSnapshot;
export const ConfigBuilder = config.ConfigBuilder;
export const createBuilder = config.createBuilder;
export const loadConfig = config.loadConfig;
export const loadConfigSync = config.loadConfigSync;
export const mapSource = config.mapSource;
export const envSource = config.envSource;
export const dotenvSource = config.dotenvSource;
export const jsonSource = config.jsonSource;
export const jsoncSource = config.jsoncSource;
export const tomlSource = config.tomlSource;
export const yamlSource = config.yamlSource;
export const defineProvider = config.defineProvider;
