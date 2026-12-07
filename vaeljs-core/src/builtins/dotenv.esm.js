// The `dotenv` built-in module as seen by `import ... from "vael:dotenv"`.
const dotenv = Vael.getBuiltInModule("vael:dotenv");

export const parse = dotenv.parse;
export const parseDocument = dotenv.parseDocument;
export const stringify = dotenv.stringify;
export const stringifyDocument = dotenv.stringifyDocument;
export const expand = dotenv.expand;
export const load = dotenv.load;
export const DotenvDocument = dotenv.DotenvDocument;
