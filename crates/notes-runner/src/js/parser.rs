use std::rc::Rc;

use super::{Result, Value, error};

const MAX_SOURCE: usize = 64 * 1024;
pub(super) const MAX_DEPTH: usize = 64;

#[derive(Clone, PartialEq)]
enum Token<'a> {
    Word(&'a str),
    Symbol(&'a str),
    Literal(Value),
    End,
}

fn lex(mut input: &str) -> Result<Vec<(Token<'_>, bool)>> {
    if input.len() > MAX_SOURCE {
        return Err(error("source exceeds 64 KiB"));
    }
    let mut tokens = Vec::new();
    while !input.is_empty() {
        let mut newline = false;
        loop {
            let trimmed = input.trim_start();
            newline |= input[..input.len() - trimmed.len()].contains(['\r', '\n']);
            input = trimmed;
            if let Some(comment) = input.strip_prefix("//") {
                input = comment.trim_start_matches(|c| c != '\r' && c != '\n');
            } else if let Some(comment) = input.strip_prefix("/*") {
                let end = comment
                    .find("*/")
                    .ok_or_else(|| error("unclosed comment"))?;
                newline |= comment[..end].contains(['\r', '\n']);
                input = &comment[end + 2..];
            } else {
                break;
            }
        }
        let Some(first) = input.chars().next() else {
            break;
        };
        let (token, len) = match first {
            '0'..='9' => {
                let mut len = input.bytes().take_while(u8::is_ascii_digit).count();
                if let Some(fraction) = input[len..].strip_prefix('.') {
                    len += 1 + fraction.bytes().take_while(u8::is_ascii_digit).count();
                }
                if matches!(input.as_bytes().get(len), Some(b'e' | b'E')) {
                    len += 1;
                    if matches!(input.as_bytes().get(len), Some(b'+' | b'-')) {
                        len += 1;
                    }
                    len += input[len..].bytes().take_while(u8::is_ascii_digit).count();
                }
                let number = input[..len].parse().map_err(|_| error("invalid number"))?;
                (Token::Literal(Value::Number(number)), len)
            }
            'a'..='z' | 'A'..='Z' | '_' | '$' => {
                let len = input
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
                    .count();
                let token = match &input[..len] {
                    "true" => Token::Literal(Value::Bool(true)),
                    "false" => Token::Literal(Value::Bool(false)),
                    name => Token::Word(name),
                };
                (token, len)
            }
            '\'' | '"' => {
                let (value, len) = string(input, first)?;
                (Token::Literal(Value::Text(value)), len)
            }
            _ => {
                const MULTI: &[&str] = &[
                    "===", "!==", "==", "!=", "<=", ">=", "&&", "||", "++", "--", "+=", "-=", "*=",
                    "/=", "%=",
                ];
                let symbol = if let Some(op) = MULTI.iter().find(|&&op| input.starts_with(op)) {
                    op
                } else if "{}()[],;.+-*/%<>=!".contains(first) {
                    &input[..1]
                } else {
                    return Err(error("unsupported token"));
                };
                (Token::Symbol(symbol), symbol.len())
            }
        };
        tokens.push((token, newline));
        input = &input[len..];
    }
    tokens.push((Token::End, true));
    Ok(tokens)
}

fn string(input: &str, quote: char) -> Result<(Rc<str>, usize)> {
    let mut chars = input[1..].char_indices();
    let mut value = String::new();
    while let Some((pos, ch)) = chars.next() {
        match ch {
            c if c == quote => return Ok((value.into(), pos + 2)),
            '\\' => value.push(match chars.next().map(|(_, c)| c) {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some(c @ ('\\' | '\'' | '"')) => c,
                _ => return Err(error("unsupported string escape")),
            }),
            '\r' | '\n' => break,
            c => value.push(c),
        }
    }
    Err(error("unclosed string"))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Decl {
    Let,
    Const,
    Var,
}

pub(super) type Id = usize;

pub(super) enum Expr<'a> {
    Literal(Value),
    Name(&'a str),
    Array(Vec<Id>),
    Index(Id, Id),
    Length(Id),
    Unary(&'a str, Id),
    Binary(&'a str, Id, Id),
    Assign(&'a str, &'a str, Id),
    Increment(&'a str, f64, bool),
    Call(&'a str, Vec<Id>),
}

pub(super) enum Stmt<'a> {
    Empty,
    Block(Vec<Stmt<'a>>),
    Declare(Decl, Vec<(&'a str, Option<Id>)>),
    Expression(Id),
    If(Id, Box<Stmt<'a>>, Option<Box<Stmt<'a>>>),
    While(Id, Box<Stmt<'a>>),
    For(Box<Stmt<'a>>, Option<Id>, Option<Id>, Box<Stmt<'a>>),
    Function(&'a str, Vec<&'a str>, Vec<Stmt<'a>>),
    Return(Option<Id>),
}

pub(super) struct Program<'a> {
    pub stmts: Vec<Stmt<'a>>,
    pub exprs: Vec<Expr<'a>>,
}

pub(super) fn parse(input: &str) -> Result<Program<'_>> {
    let mut parser = Parser {
        tokens: lex(input)?,
        at: 0,
        exprs: Vec::new(),
    };
    let mut stmts = Vec::new();
    while *parser.peek() != Token::End {
        stmts.push(parser.stmt(0, false)?);
    }
    Ok(Program {
        stmts,
        exprs: parser.exprs,
    })
}

struct Parser<'a> {
    tokens: Vec<(Token<'a>, bool)>,
    at: usize,
    exprs: Vec<Expr<'a>>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Token<'a> {
        &self.tokens[self.at].0
    }
    fn take(&mut self) -> Token<'a> {
        let token = self.peek().clone();
        if token != Token::End {
            self.at += 1;
        }
        token
    }
    fn eat(&mut self, token: Token<'a>) -> bool {
        if *self.peek() == token {
            self.take();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, symbol: &'static str) -> Result<()> {
        if self.eat(Token::Symbol(symbol)) {
            Ok(())
        } else {
            Err(error(format!("expected {symbol}")))
        }
    }
    fn name(&mut self) -> Result<&'a str> {
        match self.take() {
            Token::Word(name)
                if !matches!(
                    name,
                    "let"
                        | "const"
                        | "var"
                        | "if"
                        | "else"
                        | "for"
                        | "while"
                        | "function"
                        | "return"
                        | "undefined"
                ) =>
            {
                Ok(name)
            }
            _ => Err(error("expected identifier")),
        }
    }
    fn end_stmt(&mut self) -> Result<()> {
        if self.eat(Token::Symbol(";"))
            || matches!(self.peek(), Token::End | Token::Symbol("}"))
            || self.tokens[self.at].1
        {
            Ok(())
        } else {
            Err(error("expected end of statement"))
        }
    }
    fn block(&mut self, depth: usize, function: bool) -> Result<Vec<Stmt<'a>>> {
        self.expect("{")?;
        let mut stmts = Vec::new();
        while !self.eat(Token::Symbol("}")) {
            if *self.peek() == Token::End {
                return Err(error("unclosed block"));
            }
            stmts.push(self.stmt(depth + 1, function)?);
        }
        Ok(stmts)
    }
    fn decl(&mut self) -> Result<Option<Stmt<'a>>> {
        let kind = match self.peek() {
            Token::Word("let") => Decl::Let,
            Token::Word("const") => Decl::Const,
            Token::Word("var") => Decl::Var,
            _ => return Ok(None),
        };
        self.take();
        let mut bindings = Vec::new();
        loop {
            let name = self.name()?;
            let value = if self.eat(Token::Symbol("=")) {
                Some(self.expr(0, 0)?)
            } else if kind == Decl::Const {
                return Err(error("const requires a value"));
            } else {
                None
            };
            bindings.push((name, value));
            if !self.eat(Token::Symbol(",")) {
                break;
            }
        }
        Ok(Some(Stmt::Declare(kind, bindings)))
    }
    fn condition(&mut self) -> Result<Id> {
        self.expect("(")?;
        let condition = self.expr(0, 0)?;
        self.expect(")")?;
        Ok(condition)
    }
    fn stmt(&mut self, depth: usize, function: bool) -> Result<Stmt<'a>> {
        if depth >= MAX_DEPTH {
            return Err(error("statement nesting limit exceeded"));
        }
        Ok(match self.peek() {
            Token::Symbol(";") => {
                self.take();
                Stmt::Empty
            }
            Token::Symbol("{") => Stmt::Block(self.block(depth, function)?),
            Token::Word("if") => {
                self.take();
                let condition = self.condition()?;
                let yes = Box::new(self.stmt(depth + 1, function)?);
                let no = if self.eat(Token::Word("else")) {
                    Some(Box::new(self.stmt(depth + 1, function)?))
                } else {
                    None
                };
                Stmt::If(condition, yes, no)
            }
            Token::Word("while") => {
                self.take();
                Stmt::While(self.condition()?, Box::new(self.stmt(depth + 1, function)?))
            }
            Token::Word("for") => {
                self.take();
                self.expect("(")?;
                let init = if *self.peek() == Token::Symbol(";") {
                    Stmt::Empty
                } else if let Some(decl) = self.decl()? {
                    decl
                } else {
                    Stmt::Expression(self.expr(0, 0)?)
                };
                self.expect(";")?;
                let condition = self.optional_expr(";")?;
                let update = self.optional_expr(")")?;
                Stmt::For(
                    Box::new(init),
                    condition,
                    update,
                    Box::new(self.stmt(depth + 1, function)?),
                )
            }
            Token::Word("function") if depth == 0 => {
                self.take();
                let name = self.name()?;
                self.expect("(")?;
                let mut params = Vec::new();
                if !self.eat(Token::Symbol(")")) {
                    loop {
                        params.push(self.name()?);
                        if !self.eat(Token::Symbol(",")) {
                            break;
                        }
                    }
                    self.expect(")")?;
                }
                Stmt::Function(name, params, self.block(depth, true)?)
            }
            Token::Word("function") => {
                return Err(error("function declarations must be top-level"));
            }
            Token::Word("return") if function => {
                self.take();
                let value =
                    if self.tokens[self.at].1 || matches!(self.peek(), Token::Symbol(";" | "}")) {
                        None
                    } else {
                        Some(self.expr(0, 0)?)
                    };
                self.end_stmt()?;
                Stmt::Return(value)
            }
            Token::Word("return") => return Err(error("return outside function")),
            _ => {
                let stmt = if let Some(decl) = self.decl()? {
                    decl
                } else {
                    Stmt::Expression(self.expr(0, 0)?)
                };
                self.end_stmt()?;
                stmt
            }
        })
    }
    fn optional_expr(&mut self, end: &'static str) -> Result<Option<Id>> {
        if self.eat(Token::Symbol(end)) {
            return Ok(None);
        }
        let value = self.expr(0, 0)?;
        self.expect(end)?;
        Ok(Some(value))
    }
    fn list(&mut self, end: &'static str, depth: usize) -> Result<Vec<Id>> {
        let mut list = Vec::new();
        while !self.eat(Token::Symbol(end)) {
            list.push(self.expr(0, depth + 1)?);
            if !self.eat(Token::Symbol(",")) {
                self.expect(end)?;
                break;
            }
        }
        Ok(list)
    }
    fn push(&mut self, expr: Expr<'a>) -> Id {
        let id = self.exprs.len();
        self.exprs.push(expr);
        id
    }
    fn expr(&mut self, min_bp: u8, depth: usize) -> Result<Id> {
        if depth >= MAX_DEPTH {
            return Err(error("expression nesting limit exceeded"));
        }
        let prefix = match self.take() {
            Token::Literal(value) => Expr::Literal(value),
            Token::Word("undefined") => Expr::Literal(Value::Undefined),
            Token::Word("console") if self.eat(Token::Symbol(".")) => {
                if !self.eat(Token::Word("log")) {
                    return Err(error("only console.log is supported"));
                }
                self.expect("(")?;
                Expr::Call("console.log", self.list(")", depth)?)
            }
            Token::Word(name) => Expr::Name(name),
            Token::Symbol("[") => Expr::Array(self.list("]", depth)?),
            Token::Symbol("(") => {
                let inner = self.expr(0, depth + 1)?;
                self.expect(")")?;
                return self.tail(inner, min_bp, depth);
            }
            Token::Symbol(op @ ("!" | "+" | "-")) => Expr::Unary(op, self.expr(8, depth + 1)?),
            Token::Symbol(op @ ("++" | "--")) => {
                let name = self.name()?;
                Expr::Increment(name, if op == "++" { 1.0 } else { -1.0 }, true)
            }
            _ => return Err(error("expected expression")),
        };
        let left = self.push(prefix);
        self.tail(left, min_bp, depth)
    }
    fn tail(&mut self, mut left: Id, min_bp: u8, depth: usize) -> Result<Id> {
        while let Token::Symbol(op) = *self.peek() {
            let bp = match op {
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" => 1,
                "||" => 2,
                "&&" => 3,
                "==" | "!=" | "===" | "!==" => 4,
                "<" | "<=" | ">" | ">=" => 5,
                "+" | "-" => 6,
                "*" | "/" | "%" => 7,
                "(" | "[" | "." | "++" | "--" => 9,
                _ => break,
            };
            if bp < min_bp || (matches!(op, "++" | "--") && self.tokens[self.at].1) {
                break;
            }
            self.take();
            let name = || match self.exprs[left] {
                Expr::Name(name) => Ok(name),
                _ => Err(error("expected identifier target")),
            };
            let expr = match op {
                "(" => Expr::Call(name()?, self.list(")", depth)?),
                "[" => {
                    let index = self.expr(0, depth + 1)?;
                    self.expect("]")?;
                    Expr::Index(left, index)
                }
                "." => {
                    if !self.eat(Token::Word("length")) {
                        return Err(error("only .length is supported"));
                    }
                    Expr::Length(left)
                }
                "++" | "--" => Expr::Increment(name()?, if op == "++" { 1.0 } else { -1.0 }, false),
                _ if bp == 1 => Expr::Assign(op, name()?, self.expr(bp, depth + 1)?),
                _ => Expr::Binary(op, left, self.expr(bp + 1, depth + 1)?),
            };
            left = self.push(expr);
        }
        Ok(left)
    }
}
