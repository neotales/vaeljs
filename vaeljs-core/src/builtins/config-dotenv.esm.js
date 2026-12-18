// The `config/dotenv` built-in module as seen by `import ... from "vael:config/dotenv"`.
const config = Vael.getBuiltInModule("vael:config/dotenv");

export const dotenvFile = config.dotenvFile;
