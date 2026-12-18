// The `config/env` built-in module as seen by `import ... from "vael:config/env"`.
const config = Vael.getBuiltInModule("vael:config/env");

export const env = config.env;
