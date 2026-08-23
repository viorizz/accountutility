//! Minimal Steam VDF (KeyValues) parser and serializer.
//!
//! Format reference: `loginusers.vdf` is a tab-indented, quoted-key-values tree.
//! This is a small, dependency-free, order-preserving implementation good enough
//! for Steam's account files. It deliberately mirrors the on-disk layout so that
//! round-tripping a file changes only what we intend to change.

#[derive(Debug, Clone, Default)]
pub struct Value {
    pub key: String,
    /// Leaf string value. Empty when this node is an object (has children).
    pub val: String,
    pub children: Vec<Value>,
}

#[allow(dead_code)]
impl Value {
    pub fn new_obj(key: impl Into<String>) -> Self {
        Self { key: key.into(), val: String::new(), children: Vec::new() }
    }

    pub fn new_leaf(key: impl Into<String>, val: impl Into<String>) -> Self {
        Self { key: key.into(), val: val.into(), children: Vec::new() }
    }

    pub fn is_object(&self) -> bool {
        !self.children.is_empty()
    }

    /// Case-insensitive child lookup.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.children.iter().find(|c| c.key.eq_ignore_ascii_case(key))
    }

    /// Case-insensitive child lookup (mutable).
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.children.iter_mut().find(|c| c.key.eq_ignore_ascii_case(key))
    }

    /// String value of a child, or "" if missing.
    pub fn str(&self, key: &str) -> String {
        self.get(key).map(|v| v.val.clone()).unwrap_or_default()
    }

    /// Set a leaf child, replacing an existing same-named child in place, else append.
    pub fn set_leaf(&mut self, key: &str, val: &str) {
        if let Some(c) = self.children.iter_mut().find(|c| c.key.eq_ignore_ascii_case(key)) {
            c.val = val.to_string();
            c.children.clear();
        } else {
            self.children.push(Value::new_leaf(key, val));
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VdfError {
    #[error("unexpected end of input")]
    Eof,
    #[error("unexpected token: {0}")]
    Unexpected(String),
    #[error("invalid escape sequence")]
    BadEscape,
}

/// Parse a VDF document into a root object whose children are the top-level pairs.
/// A leading UTF-8 BOM is tolerated.
pub fn parse(text: &str) -> Result<Value, VdfError> {
    let mut text = text;
    if let Some(stripped) = text.strip_prefix('\u{feff}') {
        text = stripped;
    }
    let mut p = Parser { chars: text.chars().peekable() };
    let mut root = Value::default();
    // The document is a sequence of top-level pairs (usually a single "users" object).
    loop {
        p.skip_ws_and_comments();
        match p.chars.peek() {
            None => break,
            Some('}') => return Err(VdfError::Unexpected("}".to_string())),
            _ => {}
        }
        let entry = p.parse_pair()?;
        root.children.push(entry);
    }
    Ok(root)
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

impl<'a> Parser<'a> {
    fn skip_ws_and_comments(&mut self) {
        loop {
            match self.chars.peek() {
                Some(c) if c.is_whitespace() => {
                    self.chars.next();
                }
                Some('/') => {
                    // Peek two chars for a comment. We already consumed nothing.
                    let mut clone = self.chars.clone();
                    let first = clone.next();
                    let second = clone.next();
                    if first == Some('/') && second == Some('/') {
                        // line comment
                        for c in self.chars.by_ref() {
                            if c == '\n' {
                                break;
                            }
                        }
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    fn parse_pair(&mut self) -> Result<Value, VdfError> {
        self.skip_ws_and_comments();
        let key = self.parse_string()?;
        self.skip_ws_and_comments();
        match self.chars.peek() {
            Some('{') => {
                self.chars.next();
                let mut obj = Value::new_obj(key);
                loop {
                    self.skip_ws_and_comments();
                    match self.chars.peek() {
                        None => return Err(VdfError::Eof),
                        Some('}') => {
                            self.chars.next();
                            break;
                        }
                        _ => obj.children.push(self.parse_pair()?),
                    }
                }
                Ok(obj)
            }
            Some('"') => {
                let val = self.parse_string()?;
                Ok(Value::new_leaf(key, val))
            }
            Some(c) => Err(VdfError::Unexpected(format!("{c}"))),
            None => Err(VdfError::Eof),
        }
    }

    fn parse_string(&mut self) -> Result<String, VdfError> {
        self.skip_ws_and_comments();
        match self.chars.peek() {
            Some('"') => {
                self.chars.next();
                let mut out = String::new();
                while let Some(c) = self.chars.next() {
                    match c {
                        '"' => return Ok(out),
                        '\\' => match self.chars.next() {
                            Some('n') => out.push('\n'),
                            Some('t') => out.push('\t'),
                            Some('r') => out.push('\r'),
                            Some('\\') => out.push('\\'),
                            Some('"') => out.push('"'),
                            _ => return Err(VdfError::BadEscape),
                        },
                        _ => out.push(c),
                    }
                }
                Err(VdfError::Eof)
            }
            Some(c) => Err(VdfError::Unexpected(format!("{c}"))),
            None => Err(VdfError::Eof),
        }
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out
}

/// Serialize a tree back to tab-indented VDF text.
///
/// The input is treated as a synthetic root: each child of `root` is emitted as a
/// top-level pair (matching Steam's single top-level `"users"` object convention).
/// Leaf nodes with an empty value are omitted (same as Steam's own writer).
pub fn serialize(root: &Value) -> String {
    let mut out = String::new();
    for child in &root.children {
        write_pair(&mut out, child, 0);
    }
    out
}

fn write_pair(out: &mut String, node: &Value, depth: usize) {
    let ind = "\t".repeat(depth);
    if node.children.is_empty() {
        if !node.val.is_empty() {
            out.push_str(&format!("{}\"{}\"\t\t\"{}\"\n", ind, escape(&node.key), escape(&node.val)));
        }
        return;
    }
    out.push_str(&format!("{}\"{}\"\n", ind, escape(&node.key)));
    out.push_str(&format!("{}{{\n", ind));
    for child in &node.children {
        write_pair(out, child, depth + 1);
    }
    out.push_str(&format!("{}}}\n", ind));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_loginusers() {
        let src = "\"users\"\n\
        {\n\
        \t\"76561198000000100\"\n\
        \t{\n\
        \t\t\"AccountName\"\t\t\"acct1\"\n\
        \t\t\"PersonaName\"\t\t\"One\"\n\
        \t\t\"MostRecent\"\t\t\"1\"\n\
        \t\t\"AutoLogin\"\"1\"\n\
        \t}\n\
        }\n";
        let root = parse(src).unwrap();
        let users = root.get("users").unwrap();
        let u = users.children[0].clone();
        assert_eq!(u.key, "76561198000000100");
        assert_eq!(u.str("AccountName"), "acct1");
        // Re-serialize and re-parse to confirm stability of the data we care about.
        let again = parse(&serialize(&root)).unwrap();
        assert_eq!(again.get("users").unwrap().children[0].str("PersonaName"), "One");
    }

    #[test]
    fn handles_bom_and_comments() {
        let src = "\u{feff}// hi\n\"users\" { \"x\" { \"k\" \"v\" } }";
        let root = parse(src).unwrap();
        assert_eq!(root.get("users").unwrap().get("x").unwrap().str("k"), "v");
    }
}
