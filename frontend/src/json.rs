//! Lector de JSON mínimo, implementado con la biblioteca estándar
//! (no podemos usar `serde`). Alcanza para leer las respuestas del backend.

#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            JsonValue::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            JsonValue::Number(number) => Some(*number as i64),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            JsonValue::Number(number) => Some(*number),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, JsonValue::Null)
    }
}

pub fn parse(text: &str) -> Result<JsonValue, String> {
    let mut parser = Parser {
        chars: text.chars().collect(),
        position: 0,
    };
    let value = parser.parse_value()?;
    parser.skip_whitespace();
    if parser.position != parser.chars.len() {
        return Err("sobran caracteres al final del JSON".to_string());
    }
    Ok(value)
}

struct Parser {
    chars: Vec<char>,
    position: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.position).copied()
    }

    fn next(&mut self) -> Option<char> {
        let current = self.peek();
        self.position += 1;
        current
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(' ' | '\n' | '\r' | '\t')) {
            self.position += 1;
        }
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        match self.next() {
            Some(found) if found == expected => Ok(()),
            _ => Err(format!("se esperaba '{}'", expected)),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_whitespace();
        match self.peek() {
            Some('{') => self.parse_object(),
            Some('[') => self.parse_array(),
            Some('"') => Ok(JsonValue::String(self.parse_string()?)),
            Some('t') => self.parse_literal("true", JsonValue::Bool(true)),
            Some('f') => self.parse_literal("false", JsonValue::Bool(false)),
            Some('n') => self.parse_literal("null", JsonValue::Null),
            Some(c) if c == '-' || c.is_ascii_digit() => self.parse_number(),
            _ => Err("valor JSON inválido".to_string()),
        }
    }

    fn parse_literal(&mut self, word: &str, value: JsonValue) -> Result<JsonValue, String> {
        for expected in word.chars() {
            self.expect(expected)?;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.position;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
        {
            self.position += 1;
        }
        let text: String = self.chars[start..self.position].iter().collect();
        text.parse::<f64>()
            .map(JsonValue::Number)
            .map_err(|_| format!("número inválido: {}", text))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut text = String::new();
        loop {
            match self.next() {
                None => return Err("texto sin cerrar".to_string()),
                Some('"') => return Ok(text),
                Some('\\') => match self.next() {
                    Some('"') => text.push('"'),
                    Some('\\') => text.push('\\'),
                    Some('/') => text.push('/'),
                    Some('n') => text.push('\n'),
                    Some('r') => text.push('\r'),
                    Some('t') => text.push('\t'),
                    Some('b') => text.push('\u{8}'),
                    Some('f') => text.push('\u{c}'),
                    Some('u') => {
                        let hex: String = (0..4).filter_map(|_| self.next()).collect();
                        let code = u32::from_str_radix(&hex, 16)
                            .map_err(|_| "secuencia \\u inválida".to_string())?;
                        text.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    _ => return Err("secuencia de escape inválida".to_string()),
                },
                Some(c) => text.push(c),
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.expect('[')?;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(']') {
            self.position += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_whitespace();
            match self.next() {
                Some(',') => continue,
                Some(']') => return Ok(JsonValue::Array(items)),
                _ => return Err("se esperaba ',' o ']'".to_string()),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.expect('{')?;
        let mut pairs = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some('}') {
            self.position += 1;
            return Ok(JsonValue::Object(pairs));
        }
        loop {
            self.skip_whitespace();
            let key = self.parse_string()?;
            self.skip_whitespace();
            self.expect(':')?;
            let value = self.parse_value()?;
            pairs.push((key, value));
            self.skip_whitespace();
            match self.next() {
                Some(',') => continue,
                Some('}') => return Ok(JsonValue::Object(pairs)),
                _ => return Err("se esperaba ',' o '}'".to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_as_bool() {
        assert_eq!(parse("true").unwrap().as_bool(), Some(true));
        assert_eq!(parse("false").unwrap().as_bool(), Some(false));
        assert_eq!(parse("1").unwrap().as_bool(), None);
    }

    #[test]
    fn test_parse_backend_list() {
        let text = r#"[{"id":1,"name":"Ana \"la\" ingeniera","email":"ana@fi.uba.ar","description":"línea 1\nlínea 2","created_at":"2026-10-11 12:00:00"}]"#;
        let value = parse(text).unwrap();
        let JsonValue::Array(items) = value else {
            panic!("se esperaba una lista");
        };
        let first = &items[0];
        assert_eq!(first.get("id").unwrap().as_i64(), Some(1));
        assert_eq!(
            first.get("name").unwrap().as_str(),
            Some("Ana \"la\" ingeniera")
        );
        assert_eq!(
            first.get("description").unwrap().as_str(),
            Some("línea 1\nlínea 2")
        );
    }

    #[test]
    fn test_parse_empty_array_and_error_object() {
        assert_eq!(parse(" [ ] ").unwrap(), JsonValue::Array(vec![]));
        let error = parse(r#"{"error":"el email no es válido"}"#).unwrap();
        assert_eq!(
            error.get("error").unwrap().as_str(),
            Some("el email no es válido")
        );
    }

    #[test]
    fn test_parse_literals_and_unicode_escape() {
        assert_eq!(parse("true").unwrap(), JsonValue::Bool(true));
        assert_eq!(parse("null").unwrap(), JsonValue::Null);
        assert_eq!(
            parse(r#""aA""#).unwrap(),
            JsonValue::String("aA".to_string())
        );
    }

    #[test]
    fn test_as_array_and_is_null() {
        let value = parse(r#"[1, null, "a"]"#).unwrap();
        let items = value.as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert!(!items[0].is_null());
        assert!(items[1].is_null());
        assert!(!items[2].is_null());
        assert_eq!(items[2].as_array(), None);
    }

    #[test]
    fn test_parse_invalid_json() {
        assert!(parse("{\"a\":}").is_err());
        assert!(parse("[1, 2").is_err());
        assert!(parse("\"sin cerrar").is_err());
        assert!(parse("1 2").is_err());
    }
}
