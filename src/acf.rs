use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    String(String),
    Object(BTreeMap<String, Value>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(value) => Some(value),
            Value::Object(_) => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::String(_) => None,
            Value::Object(object) => Some(object),
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object()?.get(key)
    }
}

pub fn parse(input: &str) -> Result<Value> {
    let mut parser = Parser::new(input);
    let object = parser.parse_object(false)?;
    parser.skip_ws_and_comments();
    if !parser.is_eof() {
        bail!("unexpected trailing input at byte {}", parser.pos);
    }
    Ok(Value::Object(object))
}

struct Parser<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input: input.as_bytes(),
            pos: 0,
        }
    }

    fn parse_object(&mut self, until_brace: bool) -> Result<BTreeMap<String, Value>> {
        let mut object = BTreeMap::new();

        loop {
            self.skip_ws_and_comments();
            if self.is_eof() {
                if until_brace {
                    bail!("unterminated object");
                }
                break;
            }

            if until_brace && self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }

            let key = self.parse_token().context("expected key")?;
            self.skip_ws_and_comments();

            let value = if self.peek() == Some(b'{') {
                self.pos += 1;
                Value::Object(self.parse_object(true)?)
            } else {
                Value::String(self.parse_token().with_context(|| {
                    format!("expected value for key {key:?} at byte {}", self.pos)
                })?)
            };

            object.insert(key, value);
        }

        Ok(object)
    }

    fn parse_token(&mut self) -> Result<String> {
        self.skip_ws_and_comments();
        match self.peek() {
            Some(b'"') => self.parse_quoted(),
            Some(b'{') | Some(b'}') | None => bail!("expected token at byte {}", self.pos),
            Some(_) => self.parse_bare(),
        }
    }

    fn parse_quoted(&mut self) -> Result<String> {
        self.pos += 1;
        let mut out = Vec::new();

        while let Some(byte) = self.next() {
            match byte {
                b'"' => return String::from_utf8(out).context("quoted string is not valid UTF-8"),
                b'\\' => {
                    let escaped = self
                        .next()
                        .with_context(|| format!("unterminated escape at byte {}", self.pos))?;
                    match escaped {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }

        bail!("unterminated quoted string");
    }

    fn parse_bare(&mut self) -> Result<String> {
        let start = self.pos;
        while let Some(byte) = self.peek() {
            if byte.is_ascii_whitespace() || matches!(byte, b'{' | b'}') {
                break;
            }
            self.pos += 1;
        }

        if self.pos == start {
            bail!("expected bare token at byte {}", self.pos);
        }

        Ok(String::from_utf8_lossy(&self.input[start..self.pos]).into_owned())
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
                self.pos += 1;
            }

            if self.input.get(self.pos..self.pos + 2) == Some(b"//") {
                self.pos += 2;
                while let Some(byte) = self.peek() {
                    self.pos += 1;
                    if byte == b'\n' {
                        break;
                    }
                }
                continue;
            }

            if self.input.get(self.pos..self.pos + 2) == Some(b"/*") {
                self.pos += 2;
                while self.input.get(self.pos..self.pos + 2) != Some(b"*/") {
                    if self.is_eof() {
                        return;
                    }
                    self.pos += 1;
                }
                self.pos += 2;
                continue;
            }

            break;
        }
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos += 1;
        Some(byte)
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.input.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{parse, Value};

    #[test]
    fn parses_nested_key_values() {
        let value = parse(
            r#"
            "AppState"
            {
                "appid" "440"
                "name" "Team Fortress 2"
                "InstalledDepots"
                {
                    "440" { "manifest" "1118032470228587934" }
                }
            }
            "#,
        )
        .unwrap();

        let app_state = value.get("AppState").unwrap();
        assert_eq!(app_state.get("appid").and_then(Value::as_str), Some("440"));
        assert_eq!(
            app_state.get("name").and_then(Value::as_str),
            Some("Team Fortress 2")
        );
    }
}
