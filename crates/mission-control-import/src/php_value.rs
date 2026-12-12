//! Reads PHP's serialised values, as WordPress stores them in meta, and gives them as JSON.
//!
//! The format is PHP's `serialize()`: `N;`, `b:1;`, `i:-4;`, `d:0.5;`, `s:5:"hello";` and
//! `a:COUNT:{key;value;...}`. Strings are counted in bytes, so their content is never parsed
//! for delimiters. Objects and references are refused: they can run code or point at other
//! values, and Mission Control has no use for either.

use serde_json::{Map, Number, Value};

/// The longest serialised value read. Larger inputs are refused before they are parsed.
pub const MAX_LEN: usize = 1 << 20;

/// How deep arrays may nest. WordPress meta is shallow; the limit keeps recursion bounded.
const MAX_DEPTH: usize = 64;

/// Why a serialised value was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhpValueError {
    /// More bytes than `MAX_LEN`.
    TooLarge { len: usize, max: usize },
    /// Not a valid serialised value: truncated, wrong length, bad token, trailing bytes.
    Malformed {
        offset: usize,
        message: &'static str,
    },
    /// A type that is refused on purpose: objects (`O`, `C`) and references (`R`, `r`, `E`).
    Unsupported { offset: usize, tag: char },
    /// A string that is not UTF-8. JSON cannot hold it.
    InvalidUtf8 { offset: usize },
    /// Arrays nested deeper than the limit.
    TooDeep { offset: usize },
}

impl std::fmt::Display for PhpValueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { len, max } => write!(f, "{len} bytes is over the {max}-byte limit"),
            Self::Malformed { offset, message } => write!(f, "at byte {offset}: {message}"),
            Self::Unsupported { offset, tag } => {
                write!(f, "at byte {offset}: the type {tag:?} is refused")
            }
            Self::InvalidUtf8 { offset } => write!(f, "at byte {offset}: not UTF-8"),
            Self::TooDeep { offset } => write!(f, "at byte {offset}: nested too deeply"),
        }
    }
}

impl std::error::Error for PhpValueError {}

/// Reads one serialised PHP value and gives it as JSON.
///
/// A list (keys 0, 1, 2, ... in order) becomes a JSON array; any other array becomes an object
/// with its keys as strings. Integers and floats keep their type. Objects are refused.
pub fn php_value_to_json(input: &[u8]) -> Result<Value, PhpValueError> {
    if input.len() > MAX_LEN {
        return Err(PhpValueError::TooLarge {
            len: input.len(),
            max: MAX_LEN,
        });
    }
    let mut parser = Parser {
        input,
        pos: 0,
        depth: 0,
    };
    let value = parser.value()?;
    if parser.pos != input.len() {
        return Err(parser.malformed("data after the value"));
    }
    Ok(value)
}

/// An array key: PHP keys are integers or strings. A string that spells a canonical integer
/// is the integer.
#[derive(Debug)]
enum Key {
    Int(i64),
    Str(String),
}

impl Key {
    fn from_string(text: String) -> Self {
        match canonical_int(&text) {
            Some(n) => Self::Int(n),
            None => Self::Str(text),
        }
    }

    fn into_string(self) -> String {
        match self {
            Self::Int(n) => n.to_string(),
            Self::Str(s) => s,
        }
    }
}

/// `"0"`, `"12"`, `"-7"`: decimal, no leading zeros, no `-0`, within `i64`.
fn canonical_int(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let first = digits.bytes().next()?;
    if !first.is_ascii_digit() || (first == b'0' && digits.len() > 1) {
        return None;
    }
    if text == "-0" || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok()
}

struct Parser<'a> {
    input: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn malformed(&self, message: &'static str) -> PhpValueError {
        PhpValueError::Malformed {
            offset: self.pos,
            message,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    /// Takes the next byte, which must be `want`.
    fn expect(&mut self, want: u8, message: &'static str) -> Result<(), PhpValueError> {
        match self.peek() {
            Some(b) if b == want => {
                self.pos += 1;
                Ok(())
            }
            _ => Err(self.malformed(message)),
        }
    }

    /// The bytes up to `delim`, which is consumed too.
    fn until(&mut self, delim: u8, message: &'static str) -> Result<&'a [u8], PhpValueError> {
        let input = self.input;
        let rest = &input[self.pos..];
        let end = rest
            .iter()
            .position(|&b| b == delim)
            .ok_or_else(|| self.malformed(message))?;
        self.pos += end + 1;
        Ok(&rest[..end])
    }

    fn value(&mut self) -> Result<Value, PhpValueError> {
        let tag = self
            .peek()
            .ok_or_else(|| self.malformed("unexpected end of input"))?;
        match tag {
            b'N' => {
                self.pos += 1;
                self.expect(b';', "expected ';' after N")?;
                Ok(Value::Null)
            }
            b'b' => {
                self.pos += 1;
                self.expect(b':', "expected ':' after b")?;
                let flag = match self.until(b';', "unterminated boolean")? {
                    b"0" => false,
                    b"1" => true,
                    _ => return Err(self.malformed("a boolean is 0 or 1")),
                };
                Ok(Value::Bool(flag))
            }
            b'i' => {
                self.pos += 1;
                self.expect(b':', "expected ':' after i")?;
                Ok(Value::Number(Number::from(self.integer()?)))
            }
            b'd' => {
                self.pos += 1;
                self.expect(b':', "expected ':' after d")?;
                let token = self.until(b';', "unterminated float")?;
                let text = std::str::from_utf8(token).map_err(|_| self.malformed("bad float"))?;
                if matches!(text, "INF" | "-INF" | "NAN") {
                    return Err(self.malformed("a non-finite float has no JSON form"));
                }
                let number = text
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
                    .then(|| text.parse::<f64>().ok())
                    .flatten()
                    .and_then(Number::from_f64)
                    .ok_or_else(|| self.malformed("bad float"))?;
                Ok(Value::Number(number))
            }
            b's' => {
                self.pos += 1;
                let text = self.string_body()?;
                Ok(Value::String(text))
            }
            b'a' => {
                self.pos += 1;
                self.array()
            }
            b'O' | b'C' | b'R' | b'r' | b'E' => Err(PhpValueError::Unsupported {
                offset: self.pos,
                tag: tag as char,
            }),
            _ => Err(self.malformed("unknown type")),
        }
    }

    /// An integer token, up to `;`.
    fn integer(&mut self) -> Result<i64, PhpValueError> {
        let token = self.until(b';', "unterminated integer")?;
        let text = std::str::from_utf8(token).map_err(|_| self.malformed("bad integer"))?;
        let digits = text.strip_prefix('-').unwrap_or(text);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(self.malformed("bad integer"));
        }
        text.parse::<i64>()
            .map_err(|_| self.malformed("integer out of range"))
    }

    /// The `LEN:"BYTES";` part of a string, after `s`.
    fn string_body(&mut self) -> Result<String, PhpValueError> {
        self.expect(b':', "expected ':' after s")?;
        let len = self.count("bad string length")?;
        self.expect(b':', "expected ':' after the string length")?;
        self.expect(b'"', "expected '\"' before the string")?;
        let start = self.pos;
        let end = start
            .checked_add(len)
            .ok_or_else(|| self.malformed("bad string length"))?;
        if end > self.input.len() {
            return Err(self.malformed("the string is cut short"));
        }
        let input = self.input;
        let bytes = &input[start..end];
        self.pos = end;
        self.expect(b'"', "the string is longer than its length")?;
        self.expect(b';', "expected ';' after the string")?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| PhpValueError::InvalidUtf8 { offset: start })
    }

    /// A count of digits, as an array count or a string length.
    fn count(&mut self, message: &'static str) -> Result<usize, PhpValueError> {
        let start = self.pos;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
        let digits = &self.input[start..self.pos];
        if digits.is_empty() {
            return Err(self.malformed(message));
        }
        std::str::from_utf8(digits)
            .ok()
            .and_then(|d| d.parse::<usize>().ok())
            .ok_or_else(|| self.malformed(message))
    }

    /// The `COUNT:{...}` part of an array, after `a`.
    fn array(&mut self) -> Result<Value, PhpValueError> {
        self.expect(b':', "expected ':' after a")?;
        let count = self.count("bad array count")?;
        self.expect(b':', "expected ':' after the array count")?;
        self.expect(b'{', "expected '{' to open the array")?;
        // A pair is at least six bytes (`i:0;N;`), so a larger count cannot be right, and the
        // count is not trusted for the allocation below.
        if count > (self.input.len() - self.pos) / 6 {
            return Err(self.malformed("the array count is larger than the input"));
        }
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(PhpValueError::TooDeep { offset: self.pos });
        }
        let mut pairs = Vec::with_capacity(count);
        for _ in 0..count {
            let key = self.key()?;
            let value = self.value()?;
            pairs.push((key, value));
        }
        self.expect(b'}', "the array has more elements than its count")?;
        self.depth -= 1;
        Ok(array_value(pairs))
    }

    fn key(&mut self) -> Result<Key, PhpValueError> {
        match self.peek() {
            Some(b'i') => {
                self.pos += 1;
                self.expect(b':', "expected ':' after i")?;
                Ok(Key::Int(self.integer()?))
            }
            Some(b's') => {
                self.pos += 1;
                Ok(Key::from_string(self.string_body()?))
            }
            _ => Err(self.malformed("an array key is an integer or a string")),
        }
    }
}

/// A list becomes an array; any other array becomes an object, keeping the last value for a
/// repeated key, as PHP does.
fn array_value(pairs: Vec<(Key, Value)>) -> Value {
    let is_list = pairs
        .iter()
        .enumerate()
        .all(|(i, (key, _))| matches!(key, Key::Int(n) if *n == i as i64));
    if is_list {
        return Value::Array(pairs.into_iter().map(|(_, v)| v).collect());
    }
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.into_string(), value);
    }
    Value::Object(map)
}
