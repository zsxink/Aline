//! 校验 serde_json 不提供的重复键与主题专用结构预算。

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::{ThemeError, ThemeErrorKind as Kind, ThemeFile, child_pointer};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_MEMBERS: usize = 4096;
const MAX_ITEMS: usize = 4096;
const MAX_STRING_BYTES: usize = 16 * 1024;
const MAX_STRING_SCALARS: usize = 4096;

pub(super) fn parse(bytes: &[u8], file: ThemeFile) -> Result<Map<String, Value>, ThemeError> {
    if bytes.len() > MAX_BYTES {
        return Err(ThemeError::new(file, "", Kind::ResourceLimit));
    }
    let mut scanner = Scanner {
        bytes,
        offset: 0,
        file,
    };
    scanner.value(1, "")?;
    let value: Value = serde_json::from_slice(bytes).map_err(|error| {
        ThemeError::new(
            file,
            "",
            Kind::JsonSyntax {
                line: error.line(),
                column: error.column(),
            },
        )
    })?;
    match value {
        Value::Object(object) => Ok(object),
        _ => Err(ThemeError::new(file, "", Kind::InvalidType)),
    }
}

struct Scanner<'a> {
    bytes: &'a [u8],
    offset: usize,
    file: ThemeFile,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.offset).copied()
    }

    fn take(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.offset += 1;
        Some(byte)
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.offset += 1;
        }
    }

    fn consume(&mut self, byte: u8) -> bool {
        self.skip_space();
        if self.peek() == Some(byte) {
            self.offset += 1;
            return true;
        }
        false
    }

    fn syntax(&self, pointer: &str) -> ThemeError {
        let prefix = &self.bytes[..self.offset];
        let line = prefix.iter().filter(|&&byte| byte == b'\n').count() + 1;
        let column = prefix
            .rsplit(|&byte| byte == b'\n')
            .next()
            .map_or(1, |tail| tail.len() + 1);
        ThemeError::new(self.file, pointer, Kind::JsonSyntax { line, column })
    }

    fn enforce(&self, accepted: bool, pointer: &str) -> Result<(), ThemeError> {
        if accepted {
            Ok(())
        } else {
            Err(ThemeError::new(self.file, pointer, Kind::ResourceLimit))
        }
    }

    fn value(&mut self, depth: usize, pointer: &str) -> Result<(), ThemeError> {
        self.enforce(depth <= MAX_DEPTH, pointer)?;
        self.skip_space();
        match self.peek() {
            Some(b'{') => self.object(depth, pointer),
            Some(b'[') => self.array(depth, pointer),
            Some(b'"') => self.string(pointer).map(|_| ()),
            Some(b'-' | b'0'..=b'9' | b't' | b'f' | b'n') => {
                // 这里只跳过原子范围，serde_json 仍负责完整的数值、关键字与语法检查。
                while let Some(byte) = self.peek() {
                    if matches!(byte, b',' | b'}' | b']' | b' ' | b'\r' | b'\n' | b'\t') {
                        break;
                    }
                    self.offset += 1;
                }
                Ok(())
            }
            _ => Err(self.syntax(pointer)),
        }
    }

    fn object(&mut self, depth: usize, pointer: &str) -> Result<(), ThemeError> {
        self.offset += 1;
        if self.consume(b'}') {
            return Ok(());
        }
        let mut keys = BTreeSet::new();
        loop {
            self.enforce(keys.len() < MAX_MEMBERS, pointer)?;
            let key = self.string(pointer)?;
            let field = child_pointer(pointer, &key);
            if !keys.insert(key) {
                return Err(ThemeError::new(self.file, field, Kind::DuplicateKey));
            }
            if !self.consume(b':') {
                return Err(self.syntax(&field));
            }
            self.value(depth + 1, &field)?;
            if self.consume(b'}') {
                return Ok(());
            }
            if !self.consume(b',') {
                return Err(self.syntax(pointer));
            }
        }
    }

    fn array(&mut self, depth: usize, pointer: &str) -> Result<(), ThemeError> {
        self.offset += 1;
        if self.consume(b']') {
            return Ok(());
        }
        for index in 0..MAX_ITEMS {
            let item = child_pointer(pointer, &index.to_string());
            self.value(depth + 1, &item)?;
            if self.consume(b']') {
                return Ok(());
            }
            if !self.consume(b',') {
                return Err(self.syntax(pointer));
            }
        }
        Err(ThemeError::new(self.file, pointer, Kind::ResourceLimit))
    }

    fn string(&mut self, pointer: &str) -> Result<String, ThemeError> {
        self.skip_space();
        let start = self.offset;
        if self.take() != Some(b'"') {
            return Err(self.syntax(pointer));
        }
        while let Some(byte) = self.take() {
            match byte {
                b'"' => {
                    // 任一标量在 JSON 中最长为两个转义代理项，共十二字节。
                    self.enforce(self.offset - start <= MAX_STRING_SCALARS * 12 + 2, pointer)?;
                    let decoded: String = serde_json::from_slice(&self.bytes[start..self.offset])
                        .map_err(|_| self.syntax(pointer))?;
                    self.enforce(
                        decoded.len() <= MAX_STRING_BYTES
                            && decoded.chars().count() <= MAX_STRING_SCALARS,
                        pointer,
                    )?;
                    return Ok(decoded);
                }
                b'\\' if self.take().is_some() => {}
                _ => {}
            }
        }
        Err(self.syntax(pointer))
    }
}
