//! Recursive-descent parser for the Pandora DSP language.

use crate::ast::*;
use crate::lexer::{Span, Token, TokenKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub span: Span,
    pub message: String,
}

pub fn parse(tokens: &[Token]) -> Result<ProgramAst, ParseError> {
    let mut p = Parser { tokens, pos: 0 };
    p.parse_program()
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek_at(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> &Token {
        let tok = &self.tokens[self.pos.min(self.tokens.len() - 1)];
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn at(&self, kind: &TokenKind) -> bool {
        &self.peek().kind == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, what: &str) -> Result<Span, ParseError> {
        let tok = self.peek().clone();
        if &tok.kind == kind {
            self.advance();
            Ok(tok.span)
        } else {
            Err(ParseError {
                span: tok.span,
                message: format!("expected {what}, found {:?}", tok.kind),
            })
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, Span), ParseError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(s) => {
                self.advance();
                Ok((s, tok.span))
            }
            _ => Err(ParseError {
                span: tok.span,
                message: format!("expected {what} identifier, found {:?}", tok.kind),
            }),
        }
    }

    fn expect_signed_number(&mut self, what: &str) -> Result<f64, ParseError> {
        let neg = self.eat(&TokenKind::Minus);
        if !neg {
            self.eat(&TokenKind::Plus);
        }
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Number(n) => {
                self.advance();
                Ok(if neg { -n } else { n })
            }
            _ => Err(ParseError {
                span: tok.span,
                message: format!("expected {what} number, found {:?}", tok.kind),
            }),
        }
    }

    fn parse_program(&mut self) -> Result<ProgramAst, ParseError> {
        let mut ast = ProgramAst {
            name: None,
            params: Vec::new(),
            consts: Vec::new(),
            scalars: Vec::new(),
            arrays: Vec::new(),
            functions: Vec::new(),
        };

        while !self.at(&TokenKind::Eof) {
            match self.peek().kind.clone() {
                TokenKind::Name => {
                    self.advance();
                    let tok = self.peek().clone();
                    match tok.kind {
                        TokenKind::Str(s) => {
                            self.advance();
                            ast.name = Some(s);
                            self.expect(&TokenKind::Semi, "`;` after name declaration")?;
                        }
                        _ => {
                            return Err(ParseError {
                                span: tok.span,
                                message: "expected string literal after `name`, e.g. `name \"Tape Drive\";`".into(),
                            });
                        }
                    }
                }
                TokenKind::Param => {
                    ast.params.push(self.parse_param_decl()?);
                }
                TokenKind::Const => {
                    ast.consts.push(self.parse_const_decl()?);
                }
                TokenKind::State => {
                    self.parse_state_decl(&mut ast)?;
                }
                TokenKind::Fn => {
                    ast.functions.push(self.parse_fn_decl()?);
                }
                TokenKind::Semi => {
                    self.advance();
                }
                _ => {
                    let tok = self.peek().clone();
                    return Err(ParseError {
                        span: tok.span,
                        message: format!(
                            "unexpected token {:?} at top level (expected `name`, `param`, `const`, `state`, or `fn`)",
                            tok.kind
                        ),
                    });
                }
            }
        }

        Ok(ast)
    }

    /// `param <id> ["Label"] = <default> [<min>..<max>] ["unit"];`
    fn parse_param_decl(&mut self) -> Result<ParamDecl, ParseError> {
        let span = self.expect(&TokenKind::Param, "`param`")?;
        let (id, _) = self.expect_ident("parameter name")?;
        let name = if let TokenKind::Str(s) = self.peek().kind.clone() {
            self.advance();
            s
        } else {
            id.clone()
        };
        self.expect(&TokenKind::Eq, "`=` in param declaration")?;
        let default = self.expect_signed_number("default value")?;
        self.expect(&TokenKind::LBracket, "`[` for param range `[min..max]`")?;
        let min = self.expect_signed_number("range min")?;
        self.expect(&TokenKind::DotDot, "`..` in param range `[min..max]`")?;
        let max = self.expect_signed_number("range max")?;
        self.expect(&TokenKind::RBracket, "`]` after param range")?;
        let unit = if let TokenKind::Str(s) = self.peek().kind.clone() {
            self.advance();
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        } else {
            None
        };
        self.expect(&TokenKind::Semi, "`;` after param declaration")?;
        Ok(ParamDecl {
            id,
            name,
            default,
            min,
            max,
            unit,
            span,
        })
    }

    fn parse_const_decl(&mut self) -> Result<ConstDecl, ParseError> {
        let span = self.expect(&TokenKind::Const, "`const`")?;
        let (name, _) = self.expect_ident("constant name")?;
        self.expect(&TokenKind::Eq, "`=` in const declaration")?;
        let value = self.expect_signed_number("constant value")?;
        self.expect(&TokenKind::Semi, "`;` after const declaration")?;
        Ok(ConstDecl { name, value, span })
    }

    fn parse_state_decl(&mut self, ast: &mut ProgramAst) -> Result<(), ParseError> {
        let span = self.expect(&TokenKind::State, "`state`")?;
        let (name, _) = self.expect_ident("state variable name")?;
        if self.eat(&TokenKind::LBracket) {
            let tok = self.peek().clone();
            let size = match tok.kind {
                TokenKind::Number(n) if n >= 1.0 && n.fract() == 0.0 && n <= 1_048_576.0 => {
                    self.advance();
                    n as usize
                }
                _ => {
                    return Err(ParseError {
                        span: tok.span,
                        message: "expected positive integer array size in `state buf[N];`".into(),
                    });
                }
            };
            self.expect(&TokenKind::RBracket, "`]` after array size")?;
            self.expect(&TokenKind::Semi, "`;` after state array declaration")?;
            ast.arrays.push(StateArrayDecl { name, size, span });
        } else {
            let init = if self.eat(&TokenKind::Eq) {
                self.expect_signed_number("initial state value")?
            } else {
                0.0
            };
            self.expect(&TokenKind::Semi, "`;` after state declaration")?;
            ast.scalars.push(StateScalarDecl { name, init, span });
        }
        Ok(())
    }

    fn parse_fn_decl(&mut self) -> Result<FnDecl, ParseError> {
        let span = self.expect(&TokenKind::Fn, "`fn`")?;
        let (name, _) = self.expect_ident("function name")?;
        self.expect(&TokenKind::LParen, "`(` after function name")?;
        let mut params = Vec::new();
        if !self.at(&TokenKind::RParen) {
            loop {
                let (p, _) = self.expect_ident("function parameter")?;
                params.push(p);
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                if self.at(&TokenKind::RParen) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen, "`)` after function parameters")?;
        let body = self.parse_block()?;
        Ok(FnDecl {
            name,
            params,
            body,
            span,
        })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, ParseError> {
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if self.eat(&TokenKind::Semi) {
                continue;
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&TokenKind::RBrace, "`}`")?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Let => self.parse_let_stmt(true),
            TokenKind::If => self.parse_if_stmt(),
            TokenKind::While => self.parse_while_stmt(),
            TokenKind::For => self.parse_for_stmt(),
            TokenKind::Return => {
                let span = self.advance().span;
                let value = if self.at(&TokenKind::Semi) {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.expect(&TokenKind::Semi, "`;` after return")?;
                Ok(Stmt::Return { value, span })
            }
            TokenKind::Break => {
                let span = self.advance().span;
                self.expect(&TokenKind::Semi, "`;` after break")?;
                Ok(Stmt::Break { span })
            }
            TokenKind::Continue => {
                let span = self.advance().span;
                self.expect(&TokenKind::Semi, "`;` after continue")?;
                Ok(Stmt::Continue { span })
            }
            _ => self.parse_assign_or_expr_stmt(true),
        }
    }

    fn parse_let_stmt(&mut self, expect_semi: bool) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::Let, "`let`")?;
        let (name, _) = self.expect_ident("variable name")?;
        self.expect(&TokenKind::Eq, "`=` in let binding")?;
        let init = self.parse_expr()?;
        if expect_semi {
            self.expect(&TokenKind::Semi, "`;` after let binding")?;
        }
        Ok(Stmt::Let { name, init, span })
    }

    fn parse_assign_op(&mut self) -> Option<AssignOp> {
        let op = match self.peek().kind {
            TokenKind::Eq => AssignOp::Set,
            TokenKind::PlusEq => AssignOp::Add,
            TokenKind::MinusEq => AssignOp::Sub,
            TokenKind::StarEq => AssignOp::Mul,
            TokenKind::SlashEq => AssignOp::Div,
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    fn parse_assign_or_expr_stmt(&mut self, expect_semi: bool) -> Result<Stmt, ParseError> {
        let span = self.peek().span;
        // Check `ident = expr` or `ident[idx] = expr`
        if let TokenKind::Ident(name) = self.peek().kind.clone() {
            if matches!(
                self.peek_at(1).kind,
                TokenKind::Eq
                    | TokenKind::PlusEq
                    | TokenKind::MinusEq
                    | TokenKind::StarEq
                    | TokenKind::SlashEq
            ) {
                self.advance();
                let op = self.parse_assign_op().unwrap();
                let value = self.parse_expr()?;
                if expect_semi {
                    self.expect(&TokenKind::Semi, "`;` after assignment")?;
                }
                return Ok(Stmt::Assign {
                    name,
                    op,
                    value,
                    span,
                });
            }
            if self.peek_at(1).kind == TokenKind::LBracket {
                // Save position in case it's an expression like `arr[i] + 1;`
                let saved = self.pos;
                self.advance(); // ident
                self.advance(); // `[`
                if let Ok(index) = self.parse_expr() {
                    if self.eat(&TokenKind::RBracket) {
                        if let Some(op) = self.parse_assign_op() {
                            let value = self.parse_expr()?;
                            if expect_semi {
                                self.expect(&TokenKind::Semi, "`;` after array assignment")?;
                            }
                            return Ok(Stmt::IndexAssign {
                                array: name,
                                index,
                                op,
                                value,
                                span,
                            });
                        }
                    }
                }
                self.pos = saved;
            }
        }
        let expr = self.parse_expr()?;
        if expect_semi {
            self.expect(&TokenKind::Semi, "`;` after expression")?;
        }
        Ok(Stmt::Expr { expr, span })
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::If, "`if`")?;
        let cond = self.parse_expr()?;
        let then_body = self.parse_block()?;
        let else_body = if self.eat(&TokenKind::Else) {
            if self.at(&TokenKind::If) {
                vec![self.parse_if_stmt()?]
            } else {
                self.parse_block()?
            }
        } else {
            Vec::new()
        };
        Ok(Stmt::If {
            cond,
            then_body,
            else_body,
            span,
        })
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::While, "`while`")?;
        let cond = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(Stmt::While { cond, body, span })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, ParseError> {
        let span = self.expect(&TokenKind::For, "`for`")?;
        let has_parens = self.eat(&TokenKind::LParen);

        let init = if self.at(&TokenKind::Semi) {
            None
        } else if self.at(&TokenKind::Let) {
            Some(Box::new(self.parse_let_stmt(false)?))
        } else {
            Some(Box::new(self.parse_assign_or_expr_stmt(false)?))
        };
        self.expect(&TokenKind::Semi, "`;` after for-loop initializer")?;

        let cond = if self.at(&TokenKind::Semi) {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect(&TokenKind::Semi, "`;` after for-loop condition")?;

        let step = if (has_parens && self.at(&TokenKind::RParen))
            || (!has_parens && self.at(&TokenKind::LBrace))
        {
            None
        } else {
            Some(Box::new(self.parse_assign_or_expr_stmt(false)?))
        };
        if has_parens {
            self.expect(&TokenKind::RParen, "`)` after for-loop header")?;
        }
        let body = self.parse_block()?;
        Ok(Stmt::For {
            init,
            cond,
            step,
            body,
            span,
        })
    }

    fn parse_expr(&mut self) -> Result<Expr, ParseError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_and()?;
        while self.at(&TokenKind::OrOr) {
            let span = self.advance().span;
            let right = self.parse_and()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Or,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_equality()?;
        while self.at(&TokenKind::AndAnd) {
            let span = self.advance().span;
            let right = self.parse_equality()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::And,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::BangEq => BinOp::Ne,
                _ => break,
            };
            let span = self.advance().span;
            let right = self.parse_comparison()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_additive()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Lt => BinOp::Lt,
                TokenKind::LtEq => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::GtEq => BinOp::Ge,
                _ => break,
            };
            let span = self.advance().span;
            let right = self.parse_additive()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            let span = self.advance().span;
            let right = self.parse_multiplicative()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Rem,
                _ => break,
            };
            let span = self.advance().span;
            let right = self.parse_unary()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        match self.peek().kind {
            TokenKind::Minus => {
                let span = self.advance().span;
                let operand = self.parse_unary()?;
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                let span = self.advance().span;
                let operand = self.parse_unary()?;
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            TokenKind::Plus => {
                self.advance();
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Number(n) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Number(n),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Number(1.0),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Number(0.0),
                    span: tok.span,
                })
            }
            TokenKind::Ident(name) => {
                self.advance();
                if self.eat(&TokenKind::LParen) {
                    let mut args = Vec::new();
                    if !self.at(&TokenKind::RParen) {
                        loop {
                            args.push(self.parse_expr()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            if self.at(&TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    self.expect(&TokenKind::RParen, "`)` after call arguments")?;
                    Ok(Expr {
                        kind: ExprKind::Call { callee: name, args },
                        span: tok.span,
                    })
                } else if self.eat(&TokenKind::LBracket) {
                    let index = self.parse_expr()?;
                    self.expect(&TokenKind::RBracket, "`]` after array index")?;
                    Ok(Expr {
                        kind: ExprKind::Index {
                            array: name,
                            index: Box::new(index),
                        },
                        span: tok.span,
                    })
                } else {
                    Ok(Expr {
                        kind: ExprKind::Ident(name),
                        span: tok.span,
                    })
                }
            }
            TokenKind::LParen => {
                self.advance();
                let inner = self.parse_expr()?;
                self.expect(&TokenKind::RParen, "`)`")?;
                Ok(inner)
            }
            _ => Err(ParseError {
                span: tok.span,
                message: format!("expected expression, found {:?}", tok.kind),
            }),
        }
    }
}
