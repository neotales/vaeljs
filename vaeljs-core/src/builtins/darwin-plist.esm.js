const m = Vael.getBuiltInModule("vael:darwin/plist");

export const isAvailable = m.isAvailable;
export const parse = m.parse;
export const parseXml = m.parseXml;
export const parseBinary = m.parseBinary;
export const stringifyXml = m.stringifyXml;
export const encodeBinary = m.encodeBinary;
export const readFile = m.readFile;
export const readFileSync = m.readFileSync;
export const writeXmlFile = m.writeXmlFile;
export const writeXmlFileSync = m.writeXmlFileSync;
export const writeBinaryFile = m.writeBinaryFile;
export const writeBinaryFileSync = m.writeBinaryFileSync;
