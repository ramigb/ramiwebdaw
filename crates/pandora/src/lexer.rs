//! Tokenizer for the Pandora DSP language.
//!
//! Tracks 1-based `line` and `col` on every token so parse and compile errors
//! give agents exact source locations.

use serde::{Deserialize, Serialize};

/// 1-based source position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Span {
    pub line: u32,
    pub col: u32,
}

/// One lexical token.
#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Keywords
    Name,
    Param,
    State,
    Const,
    Fn,
    Let,
    If,
    Else,
    While,
    For,
    Return,
    Break,
    Continue,
    True,
    False,

    // Literals & identifiers
    Ident(String),
    Number(f64),
    Str(String),

    // Punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    DotDot,

    // Operators
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Bang,

    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

/// Lexical error with 1-based line and column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    pub span: Span,
    pub message: String,
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, LexError> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;
    let mut out = Vec::new();

    let advance = |i: &mut usize, line: &mut u32, col: &mut u32| -> u8 {
        let b = bytes[*i];
        *i += 1;
        if b == b'\n' {
            *line += 1;
            *col = 1;
        } else {
            *col += 1;
        }
        b
    };

    while i < len {
        let b = bytes[i];
        // Whitespace
        if b.is_ascii_whitespace() {
            advance(&mut i, &mut line, &mut col);
            continue;
        }
        // Line comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                advance(&mut i, &mut line, &mut col);
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start_span = Span { line, col };
            advance(&mut i, &mut line, &mut col);
            advance(&mut i, &mut line, &mut col);
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    advance(&mut i, &mut line, &mut col);
                    advance(&mut i, &mut line, &mut col);
                    closed = true;
                    break;
                }
                advance(&mut i, &mut line, &mut col);
            }
            if !closed {
                return Err(LexError {
                    span: start_span,
                    message: "unterminated block comment `/* ... */`".into(),
                });
            }
            continue;
        }

        let span = Span { line, col };

        // String literal
        if b == b'"' {
            advance(&mut i, &mut line, &mut col);
            let mut s = String::new();
            let mut closed = false;
            while i < len {
                let c = advance(&mut i, &mut line, &mut col);
                if c == b'"' {
                    closed = true;
                    break;
                }
                if c == b'\n' {
                    return Err(LexError {
                        span,
                        message: "unterminated string literal (newline inside quotes)".into(),
                    });
                }
                if c == b'\\' && i < len {
                    let esc = advance(&mut i, &mut line, &mut col);
                    match esc {
                        b'"' => s.push('"'),
                        b'\\' => s.push('\\'),
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        other => s.push(other as char),
                    }
                } else {
                    s.push(c as char);
                }
            }
            if !closed {
                return Err(LexError {
                    span,
                    message: "unterminated string literal".into(),
                });
            }
            out.push(Token {
                kind: TokenKind::Str(s),
                span,
            });
            continue;
        }

        // Number literal
        if b.is_ascii_digit() || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            let mut seen_dot = false;
            while i < len {
                let c = bytes[i];
                if c.is_ascii_digit() {
                    advance(&mut i, &mut line, &mut col);
                } else if c == b'.' && !seen_dot && !(i + 1 < len && bytes[i + 1] == b'.') {
                    seen_dot = true;
                    advance(&mut i, &mut line, &mut col);
                } else if c == b'_' {
                    advance(&mut i, &mut line, &mut col);
                } else {
                    break;
                }
            }
            // Optional scientific notation: e.g. 1e-4, 2.5E+3
            if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
                advance(&mut i, &mut line, &mut col);
                if i < len && (bytes[i] == b'+' || bytes[i] == b'-') {
                    advance(&mut i, &mut line, &mut col);
                }
                let exp_start = i;
                while i < len && bytes[i].is_ascii_digit() {
                    advance(&mut i, &mut line, &mut col);
                }
                if i == exp_start {
                    return Err(LexError {
                        span,
                        message: "expected exponent digits in numeric literal".into(),
                    });
                }
            }
            let raw = src[start..i].replace('_', "");
            let val: f64 = raw.parse().map_err(|_| LexError {
                span,
                message: format!("invalid number literal `{raw}`"),
            })?;
            if !val.is_finite() {
                return Err(LexError {
                    span,
                    message: format!("numeric literal `{raw}` overflows f64"),
                });
            }
            out.push(Token {
                kind: TokenKind::Number(val),
                span,
            });
            continue;
        }

        // Identifier or keyword
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                advance(&mut i, &mut line, &mut col);
            }
            let word = &src[start..i];
            let kind = match word {
                "name" => TokenKind::Name,
                "param" => TokenKind::Param,
                "state" => TokenKind::State,
                "const" => TokenKind::Const,
                "fn" => TokenKind::Fn,
                "let" => TokenKind::Let,
                "if" => TokenKind::If,
                "else" => TokenKind::Else,
                "while" => TokenKind::While,
                "for" => TokenKind::For,
                "return" => TokenKind::Return,
                "break" => TokenKind::Break,
                "continue" => TokenKind::Continue,
                "true" => TokenKind::True,
                "false" => TokenKind::False,
                _ => TokenKind::Ident(word.to_string()),
            };
            out.push(Token { kind, span });
            continue;
        }

        // Two-char tokens
        let next = if i + 1 < len {
            Some(bytes[i + 1])
        } else {
            None
        };
        let two = match (b, next) {
            (b'.', Some(b'.')) => Some(TokenKind::DotDot),
            (b'+', Some(b'=')) => Some(TokenKind::PlusEq),
            (b'-', Some(b'=')) => Some(TokenKind::MinusEq),
            (b'*', Some(b'=')) => Some(TokenKind::StarEq),
            (b'/', Some(b'=')) => Some(TokenKind::SlashEq),
            (b'=', Some(b'=')) => Some(TokenKind::EqEq),
            (b'!', Some(b'=')) => Some(TokenKind::BangEq),
            (b'<', Some(b'=')) => Some(TokenKind::LtEq),
            (b'>', Some(b'=')) => Some(TokenKind::GtEq),
            (b'&', Some(b'&')) => Some(TokenKind::AndAnd),
            (b'|', Some(b'|')) => Some(TokenKind::OrOr),
            _ => None,
        };
        if let Some(kind) = two {
            advance(&mut i, &mut line, &mut col);
            advance(&mut i, &mut line, &mut col);
            out.push(Token { kind, span });
            continue;
        }

        // Single-char tokens
        advance(&mut i, &mut line, &mut col);
        let kind = match b {
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'{' => TokenKind::LBrace,
            b'}' => TokenKind::RBrace,
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b',' => TokenKind::Comma,
            b';' => TokenKind::Semi,
            b'+' => TokenKind::Plus,
            b'-' => TokenKind::Minus,
            b'*' => TokenKind::Star,
            b'/' => TokenKind::Slash,
            b'%' => TokenKind::Percent,
            b'=' => TokenKind::Eq,
            b'<' => TokenKind::Lt,
            b'>' => TokenKind::Gt,
            b'!' => TokenKind::Bang,
            _ => {
                return Err(LexError {
                    span,
                    message: format!("unexpected character `{}`", b as char),
                });
            }
        };
        out.push(Token { kind, span });
    }

    out.push(Token {
        kind: TokenKind::Eof,
        span: Span { line, col },
    });
    Ok(out)
}
