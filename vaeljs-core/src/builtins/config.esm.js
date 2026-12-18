// The `config` built-in module as seen by `import ... from "vael:config"`.
const config = Vael.getBuiltInModule("vael:config");

export const ConfigError = config.ConfigError;
export const SecretValue = config.SecretValue;
export const ConfigSnapshot = config.ConfigSnapshot;
export const ConfigBuilder = config.ConfigBuilder;
export const createBuilder = config.createBuilder;
export const buildConfig = config.buildConfig;
export const buildConfigSync = config.buildConfigSync;
export const map = config.map;
export const env = config.env;
export const dotenvFile = config.dotenvFile;
export const jsonFile = config.jsonFile;
export const jsoncFile = config.jsoncFile;
export const tomlFile = config.tomlFile;
export const yamlFile = config.yamlFile;
export const defineProvider = config.defineProvider;
