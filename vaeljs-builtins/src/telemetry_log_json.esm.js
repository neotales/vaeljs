// The `log/json` built-in module as seen by `import ... from "vael:log/json"`.
const logJson = Vael.getBuiltInModule("vael:log/json");

export const JsonProvider = logJson.JsonProvider;
export const createJsonLogger = logJson.createJsonLogger;
export const formatJson = logJson.formatJson;
export const formatNdjson = logJson.formatNdjson;
