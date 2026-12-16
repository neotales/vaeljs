//! Bounded S3 XML parsing and escaping.
//!
//! Response documents are capped in bytes, element depth, total events, and
//! child count before a tree is built. `DOCTYPE` declarations (the XXE
//! vector) are rejected outright. Bodies are rendered with strict escaping.

use quick_xml::events::Event;
use quick_xml::{Reader, escape::escape};

use crate::s3::error::{S3Error, S3ErrorCode};

/// Maximum accepted XML response size (`4 MiB`).
pub const MAX_XML_BYTES: usize = 4 * 1024 * 1024;
/// Maximum element nesting depth.
pub const MAX_XML_DEPTH: usize = 32;
/// Maximum total XML events per document.
pub const MAX_XML_EVENTS: usize = 100_000;
/// Maximum children per element.
pub const MAX_XML_CHILDREN: usize = 100_000;

/// A parsed XML element.
#[derive(Clone, Debug, Default)]
pub struct XmlNode {
    /// Element tag name (local name as written by the service).
    pub name: String,
    /// Concatenated text content of direct text children.
    pub text: String,
    /// Child elements in document order.
    pub children: Vec<XmlNode>,
}

impl XmlNode {
    /// First direct child with `name`.
    #[must_use]
    pub fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Exact text (untrimmed) of the first direct child with `name`.
    /// Identifier text is preserved verbatim; numeric/boolean callers
    /// trim at their own parse site.
    #[must_use]
    pub fn child_text(&self, name: &str) -> Option<String> {
        self.child(name).map(|c| c.text.clone())
    }

    /// All direct children with `name`.
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }
}

fn malformed(message: &str) -> S3Error {
    S3Error::new(S3ErrorCode::MalformedResponse, message.to_owned())
}

/// Parses `bytes` into a bounded element tree.
///
/// # Errors
///
/// Returns `VAEL_S3_MALFORMED_RESPONSE` when the size/depth/event bounds are
/// exceeded, a `DOCTYPE` is present, or the document is not well-formed.
pub fn parse_bounded(bytes: &[u8]) -> Result<XmlNode, S3Error> {
    if bytes.len() > MAX_XML_BYTES {
        return Err(S3Error::new(
            S3ErrorCode::Limit,
            format!("XML response exceeds {MAX_XML_BYTES} byte limit"),
        ));
    }
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let mut events: usize = 0;
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    loop {
        buf.clear();
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|_| malformed("response body is not well-formed XML"))?;
        events += 1;
        if events > MAX_XML_EVENTS {
            return Err(S3Error::new(
                S3ErrorCode::Limit,
                "XML response exceeds event limit",
            ));
        }
        match event {
            Event::Start(e) => {
                if stack.is_empty() && root.is_some() {
                    return Err(malformed("XML response contains multiple root elements"));
                }
                if stack.len() >= MAX_XML_DEPTH {
                    return Err(S3Error::new(
                        S3ErrorCode::Limit,
                        "XML response exceeds depth limit",
                    ));
                }
                if stack
                    .last()
                    .is_some_and(|p| p.children.len() >= MAX_XML_CHILDREN)
                {
                    return Err(S3Error::new(
                        S3ErrorCode::Limit,
                        "XML response exceeds child limit",
                    ));
                }
                let name = e.name().as_ref().to_owned();
                stack.push(XmlNode {
                    name,
                    text: String::new(),
                    children: Vec::new(),
                });
            }
            Event::Empty(e) => {
                if stack.len() >= MAX_XML_DEPTH {
                    return Err(S3Error::new(
                        S3ErrorCode::Limit,
                        "XML response exceeds depth limit",
                    ));
                }
                if stack
                    .last()
                    .is_some_and(|p| p.children.len() >= MAX_XML_CHILDREN)
                {
                    return Err(S3Error::new(
                        S3ErrorCode::Limit,
                        "XML response exceeds child limit",
                    ));
                }
                if stack.is_empty() && root.is_some() {
                    return Err(malformed("XML response contains multiple root elements"));
                }
                let name = e.name().as_ref().to_owned();
                let node = XmlNode {
                    name,
                    text: String::new(),
                    children: Vec::new(),
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    root = Some(node);
                }
            }
            Event::Text(e) => {
                let text = quick_xml::escape::unescape(&e)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| (*e).to_owned());
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&text);
                } else if !text.trim().is_empty() {
                    return Err(malformed(
                        "XML response has content outside the root element",
                    ));
                }
            }
            Event::CData(e) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&e);
                } else if !e.trim().is_empty() {
                    return Err(malformed(
                        "XML response has content outside the root element",
                    ));
                }
            }
            Event::End(_) => {
                let Some(node) = stack.pop() else {
                    return Err(malformed("unexpected XML closing tag"));
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else if root.is_none() {
                    root = Some(node);
                } else {
                    return Err(malformed("XML response contains multiple root elements"));
                }
            }
            Event::DocType(_) => {
                return Err(malformed("XML DOCTYPE declarations are not accepted"));
            }
            Event::Decl(_) | Event::PI(_) | Event::Comment(_) => {}
            Event::GeneralRef(e) => {
                // Only the five predefined XML entities are resolved; any
                // other reference would require a DTD (rejected above).
                let resolved = match &*e {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    _ => {
                        return Err(malformed("XML general entity references are not accepted"));
                    }
                };
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(resolved);
                } else if !resolved.trim().is_empty() {
                    return Err(malformed(
                        "XML response has content outside the root element",
                    ));
                }
            }
            Event::Eof => break,
        }
    }
    if !stack.is_empty() {
        return Err(malformed("unclosed XML element"));
    }
    root.ok_or_else(|| malformed("response body contains no XML element"))
}

/// Escapes text content for inclusion in a generated XML document.
#[must_use]
pub fn escape_text(text: &str) -> String {
    escape(text).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_and_entities() {
        let doc = parse_bounded(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Contents><Key>a &amp; b.txt</Key><Size>12</Size></Contents></ListBucketResult>",
        )
        .unwrap();
        assert_eq!(doc.name, "ListBucketResult");
        let contents = doc.child("Contents").unwrap();
        assert_eq!(contents.child_text("Key").unwrap(), "a & b.txt");
        assert_eq!(contents.child_text("Size").unwrap(), "12");
    }

    #[test]
    fn rejects_doctype() {
        assert!(parse_bounded(b"<!DOCTYPE x [<!ENTITY e \"boom\">]><x/>").is_err());
    }

    #[test]
    fn rejects_oversized_and_unclosed() {
        assert!(parse_bounded(b"<root><unclosed>").is_err());
        let big = vec![b'x'; MAX_XML_BYTES + 1];
        assert!(matches!(
            parse_bounded(&big).unwrap_err().code,
            S3ErrorCode::Limit
        ));
    }

    #[test]
    fn rejects_multiple_roots_and_outside_text() {
        assert!(parse_bounded(b"<a/><b/>").is_err());
        assert!(parse_bounded(b"<a></a><b></b>").is_err());
        assert!(parse_bounded(b"junk<a/>").is_err());
        assert!(parse_bounded(b"<a/>junk").is_err());
        assert!(parse_bounded(b"  <a/>  ").is_ok());
    }

    #[test]
    fn preserves_exact_text() {
        let doc = parse_bounded(b"<r><Key> spaced key </Key></r>").unwrap();
        assert_eq!(doc.child_text("Key").unwrap(), " spaced key ");
    }

    #[test]
    fn escaping_is_strict() {
        assert_eq!(escape_text("<a>&\"'"), "&lt;a&gt;&amp;&quot;&apos;");
    }
}
