// The `html` built-in module as seen by `import ... from "vael:html"`.
const html = Vael.getBuiltInModule("vael:html");

export const parse = html.parse;
export const parseFragment = html.parseFragment;
export const HtmlDocument = html.HtmlDocument;
export const HtmlElement = html.HtmlElement;
export const ClassList = html.ClassList;
export const HtmlError = html.HtmlError;
