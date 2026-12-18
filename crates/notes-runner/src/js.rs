//! A deliberately small, capability-free interpreter, not a browser or Node runtime.

mod parser;

use std::{collections::BTreeMap, rc::Rc};

use crate::{Capture, ExecutionError, ExecutionOutput, RunnerPolicy};
use parser::{Decl, Expr, Id, MAX_DEPTH, Stmt};

type Result<T> = std::result::Result<T, ExecutionError>;

fn error(reason: impl Into<String>) -> ExecutionError {
    ExecutionError::JavaScript(reason.into())
}

const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_ARRAY_DEPTH: usize = 32;

#[derive(Clone, PartialEq)]
enum Value {
    Undefined,
    Bool(bool),
    Number(f64),
    Text(Rc<str>),
    Array(Rc<[Value]>, usize, usize),
}

impl Value {
    fn array(values: Vec<Value>) -> Result<Self> {
        let mut bytes = 2;
        let mut depth = 1;
        for value in &values {
            bytes += match value {
                Self::Text(text) => text.len() + 1,
                Self::Array(_, size, nesting) => {
                    depth = depth.max(nesting + 1);
                    size + 1
                }
                _ => 32,
            };
            if bytes > MAX_VALUE_BYTES || depth > MAX_ARRAY_DEPTH {
                return Err(error("array size or nesting limit exceeded"));
            }
        }
        Ok(Self::Array(values.into(), bytes, depth))
    }

    fn truthy(&self) -> bool {
        match self {
            Self::Undefined => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::Text(value) => !value.is_empty(),
            Self::Array(..) => true,
        }
    }

    fn number(&self) -> f64 {
        match self {
            Self::Number(value) => *value,
            Self::Bool(value) => u8::from(*value).into(),
            Self::Text(value) if value.trim().is_empty() => 0.0,
            Self::Text(value) => value.trim().parse().unwrap_or(f64::NAN),
            _ => f64::NAN,
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Undefined => "undefined".into(),
            Self::Bool(value) => value.to_string(),
            Self::Number(value) if *value == f64::INFINITY => "Infinity".into(),
            Self::Number(value) if *value == f64::NEG_INFINITY => "-Infinity".into(),
            Self::Number(value) if *value == 0.0 => "0".into(),
            Self::Number(value) if !(1e-6..1e21).contains(&value.abs()) => format!("{value:e}"),
            Self::Number(value) => value.to_string(),
            Self::Text(value) => value.to_string(),
            Self::Array(items, ..) => {
                let mut output = String::new();
                for (i, item) in items.iter().enumerate() {
                    if i != 0 {
                        output.push(',');
                    }
                    if !matches!(item, Self::Undefined) {
                        output.push_str(&item.text());
                    }
                }
                output
            }
        }
    }

    fn json(&self) -> serde_json::Value {
        match self {
            Self::Undefined => serde_json::Value::Null,
            Self::Number(value) => serde_json::Value::from(*value),
            Self::Bool(value) => serde_json::Value::Bool(*value),
            Self::Text(value) => serde_json::Value::String(value.to_string()),
            Self::Array(items, ..) => {
                serde_json::Value::Array(items.iter().map(Self::json).collect())
            }
        }
    }

    fn equals(&self, other: &Self, loose: bool) -> bool {
        match (self, other) {
            (Self::Array(a, ..), Self::Array(b, ..)) => Rc::ptr_eq(a, b),
            (Self::Array(..), _) | (_, Self::Array(..)) => false,
            _ if std::mem::discriminant(self) == std::mem::discriminant(other) => self == other,
            _ if loose => self.number() == other.number(),
            _ => false,
        }
    }
}

fn binary(op: &str, left: Value, right: Value) -> Result<Value> {
    if op == "+"
        && (matches!(left, Value::Text(_) | Value::Array(..))
            || matches!(right, Value::Text(_) | Value::Array(..)))
    {
        let mut text = left.text();
        let suffix = right.text();
        if text.len() + suffix.len() > MAX_VALUE_BYTES {
            return Err(error("string size limit exceeded"));
        }
        text.push_str(&suffix);
        return Ok(Value::Text(text.into()));
    }
    if matches!(op, "==" | "!=" | "===" | "!==") {
        return Ok(Value::Bool(
            left.equals(&right, op.len() == 2) ^ op.starts_with('!'),
        ));
    }
    if matches!(op, "<" | "<=" | ">" | ">=") {
        use std::cmp::Ordering::{Equal, Greater, Less};
        let order = match (&left, &right) {
            (Value::Text(a), Value::Text(b)) => Some(a.encode_utf16().cmp(b.encode_utf16())),
            _ => left.number().partial_cmp(&right.number()),
        };
        return Ok(Value::Bool(match op {
            "<" => matches!(order, Some(Less)),
            "<=" => matches!(order, Some(Less | Equal)),
            ">" => matches!(order, Some(Greater)),
            _ => matches!(order, Some(Greater | Equal)),
        }));
    }
    let (a, b) = (left.number(), right.number());
    Ok(Value::Number(match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        "/" => a / b,
        "%" => a % b,
        _ => return Err(error("unsupported operator")),
    }))
}

pub(super) fn run(source: &str, policy: &RunnerPolicy) -> Result<ExecutionOutput> {
    let program = parser::parse(source)?;
    let mut runtime = Runtime {
        exprs: &program.exprs,
        functions: BTreeMap::new(),
        scopes: vec![BTreeMap::new()],
        frame: 0,
        steps: policy.max_steps,
        console: Capture::default(),
        remaining: policy.max_output_bytes,
    };

    for stmt in &program.stmts {
        if let Stmt::Function(name, params, body) = stmt {
            runtime.functions.insert(*name, (params, body));
        }
    }

    let mut last = None;
    runtime.statements(&program.stmts, 0, &mut last)?;
    Ok(ExecutionOutput {
        truncated: runtime.console.truncated,
        stdout: runtime.console.into_text(),
        exit_code: Some(0),
        value: last
            .filter(|v| !matches!(v, Value::Undefined))
            .map(|v| v.json()),
        ..ExecutionOutput::default()
    })
}

struct Binding {
    value: Value,
    kind: Decl,
}

type Function<'a, 'p> = (&'p [&'a str], &'p [Stmt<'a>]);

struct Runtime<'a, 'p> {
    exprs: &'p [Expr<'a>],
    functions: BTreeMap<&'a str, Function<'a, 'p>>,
    scopes: Vec<BTreeMap<&'a str, Binding>>,
    frame: usize,
    steps: usize,
    console: Capture,
    remaining: usize,
}

impl<'a> Runtime<'a, '_> {
    fn tick(&mut self, depth: usize) -> Result<()> {
        self.steps = self
            .steps
            .checked_sub(1)
            .ok_or(ExecutionError::StepLimitExceeded)?;
        if depth >= MAX_DEPTH {
            return Err(error("execution nesting limit exceeded"));
        }
        Ok(())
    }

    fn lookup(&self, name: &str) -> Result<usize> {
        (self.frame..self.scopes.len())
            .rev()
            .chain((self.frame != 0).then_some(0))
            .find(|&i| self.scopes[i].contains_key(name))
            .ok_or_else(|| error(format!("unknown identifier: {name}")))
    }

    fn bind(&mut self, name: &'a str, value: Value, kind: Decl) -> Result<()> {
        use std::collections::btree_map::Entry;
        let scope = if kind == Decl::Var {
            self.frame
        } else {
            self.scopes.len() - 1
        };
        match self.scopes[scope].entry(name) {
            Entry::Vacant(entry) => {
                entry.insert(Binding { value, kind });
            }
            Entry::Occupied(mut entry) if kind == Decl::Var && entry.get().kind == Decl::Var => {
                entry.get_mut().value = value;
            }
            _ => return Err(error(format!("duplicate declaration: {name}"))),
        }
        Ok(())
    }

    fn get(&self, name: &str) -> Result<Value> {
        Ok(self.scopes[self.lookup(name)?][name].value.clone())
    }

    fn set(&mut self, name: &str, value: Value) -> Result<Value> {
        let scope = self.lookup(name)?;
        let binding = self.scopes[scope].get_mut(name).expect("binding exists");
        if binding.kind == Decl::Const {
            return Err(error("cannot assign to const"));
        }
        binding.value = value.clone();
        Ok(value)
    }

    fn statements(
        &mut self,
        stmts: &[Stmt<'a>],
        depth: usize,
        last: &mut Option<Value>,
    ) -> Result<Option<Value>> {
        for stmt in stmts {
            if let Some(value) = self.stmt(stmt, depth, last)? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    fn stmt(
        &mut self,
        stmt: &Stmt<'a>,
        depth: usize,
        last: &mut Option<Value>,
    ) -> Result<Option<Value>> {
        self.tick(depth)?;
        let next = depth + 1;
        match stmt {
            Stmt::Empty | Stmt::Function(..) => {}
            Stmt::Block(stmts) => {
                self.scopes.push(BTreeMap::new());
                let result = self.statements(stmts, next, last);
                self.scopes.pop();
                return result;
            }
            Stmt::Declare(kind, bindings) => {
                for &(name, initializer) in bindings {
                    self.tick(next)?;
                    if *kind == Decl::Var
                        && initializer.is_none()
                        && self.scopes[self.frame]
                            .get(name)
                            .is_some_and(|b| b.kind == Decl::Var)
                    {
                        continue;
                    }
                    let value = self.maybe_expr(initializer, next)?;
                    self.bind(name, value, *kind)?;
                }
            }
            Stmt::Expression(id) => *last = Some(self.eval(*id, next)?),
            Stmt::If(condition, yes, no) => {
                if self.eval(*condition, next)?.truthy() {
                    return self.stmt(yes, next, last);
                }
                if let Some(no) = no {
                    return self.stmt(no, next, last);
                }
            }
            Stmt::While(condition, body) => {
                while self.eval(*condition, next)?.truthy() {
                    if let Some(value) = self.stmt(body, next, last)? {
                        return Ok(Some(value));
                    }
                }
            }
            Stmt::For(init, condition, update, body) => {
                self.scopes.push(BTreeMap::new());
                let result = (|| {
                    self.stmt(init, next, &mut None)?;
                    loop {
                        if let Some(id) = condition
                            && !self.eval(*id, next)?.truthy()
                        {
                            break Ok(None);
                        }
                        if let Some(value) = self.stmt(body, next, last)? {
                            break Ok(Some(value));
                        }
                        self.maybe_expr(*update, next)?;
                    }
                })();
                self.scopes.pop();
                return result;
            }
            Stmt::Return(value) => return self.maybe_expr(*value, next).map(Some),
        }
        Ok(None)
    }

    fn maybe_expr(&mut self, id: Option<Id>, depth: usize) -> Result<Value> {
        id.map_or(Ok(Value::Undefined), |id| self.eval(id, depth))
    }

    fn eval(&mut self, id: Id, depth: usize) -> Result<Value> {
        self.tick(depth)?;
        let next = depth + 1;
        match &self.exprs[id] {
            Expr::Literal(value) => Ok(value.clone()),
            Expr::Name(name) => self.get(name),
            Expr::Array(items) => Value::array(self.args(items, next)?),
            Expr::Length(value) => Ok(Value::Number(match self.eval(*value, next)? {
                Value::Array(items, ..) => items.len() as f64,
                Value::Text(text) => text.encode_utf16().count() as f64,
                _ => return Err(error(".length requires an array or string")),
            })),
            Expr::Index(value, index) => {
                let value = self.eval(*value, next)?;
                let index = self.eval(*index, next)?.number();
                match value {
                    Value::Array(items, ..) if index >= 0.0 && index.fract() == 0.0 => Ok(items
                        .get(index as usize)
                        .cloned()
                        .unwrap_or(Value::Undefined)),
                    Value::Array(..) => Ok(Value::Undefined),
                    _ => Err(error("indexing requires an array")),
                }
            }
            Expr::Unary(op, value) => {
                let value = self.eval(*value, next)?;
                Ok(match *op {
                    "!" => Value::Bool(!value.truthy()),
                    "-" => Value::Number(-value.number()),
                    _ => Value::Number(value.number()),
                })
            }
            Expr::Binary(op, left, right) => {
                let left = self.eval(*left, next)?;
                match *op {
                    "&&" if !left.truthy() => Ok(left),
                    "||" if left.truthy() => Ok(left),
                    "&&" | "||" => self.eval(*right, next),
                    _ => binary(op, left, self.eval(*right, next)?),
                }
            }
            Expr::Assign(op, name, id) => {
                let value = if *op == "=" {
                    self.eval(*id, next)?
                } else {
                    binary(&op[..1], self.get(name)?, self.eval(*id, next)?)?
                };
                self.set(name, value)
            }
            Expr::Increment(name, delta, prefix) => {
                let old = self.get(name)?.number();
                let updated = self.set(name, Value::Number(old + delta))?;
                Ok(if *prefix { updated } else { Value::Number(old) })
            }
            Expr::Call(name, args) => {
                if *name == "console.log" {
                    for (i, value) in self.args(args, next)?.into_iter().enumerate() {
                        if i != 0 {
                            self.console.push(b" ", &mut self.remaining);
                        }
                        if self.remaining == 0 {
                            self.console.truncated = true;
                        } else {
                            self.console
                                .push(value.text().as_bytes(), &mut self.remaining);
                        }
                    }
                    self.console.push(b"\n", &mut self.remaining);
                    return Ok(Value::Undefined);
                }
                let (params, body) = self
                    .functions
                    .get(name)
                    .copied()
                    .ok_or_else(|| error(format!("unknown function: {name}")))?;
                let values = self.args(args, next)?;
                let previous = self.frame;
                self.frame = self.scopes.len();
                self.scopes.push(BTreeMap::new());
                let result = (|| {
                    for (i, &name) in params.iter().enumerate() {
                        self.tick(next)?;
                        self.bind(
                            name,
                            values.get(i).cloned().unwrap_or(Value::Undefined),
                            Decl::Var,
                        )?;
                    }
                    self.statements(body, next, &mut None)
                })();
                self.scopes.pop();
                self.frame = previous;
                Ok(result?.unwrap_or(Value::Undefined))
            }
        }
    }

    fn args(&mut self, ids: &[Id], depth: usize) -> Result<Vec<Value>> {
        ids.iter().map(|&id| self.eval(id, depth)).collect()
    }
}
