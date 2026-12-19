use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    fmt,
};

use notes_domain::{CompareOp, ControlValue, Expr, NoteId};

use crate::document::{normalize_base_key, normalize_key};
use crate::extract::extract_note_key_values;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum EvalValue {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<EvalValue>),
    Record(BTreeMap<String, EvalValue>),
}

impl From<&ControlValue> for EvalValue {
    fn from(value: &ControlValue) -> Self {
        match value {
            ControlValue::Text(value) => Self::Text(value.clone()),
            ControlValue::Number(value) => Self::Number(*value),
            ControlValue::Bool(value) => Self::Bool(*value),
        }
    }
}

#[derive(Debug, Default)]
pub struct EvalContext {
    pub vars: BTreeMap<String, EvalValue>,
    pub controls: BTreeMap<String, ControlValue>,
    pub note_texts: HashMap<NoteId, String>,
    pub note_vars: HashMap<NoteId, BTreeMap<String, EvalValue>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvalError {
    MissingVariable(String),
    MissingControl(String),
    MissingNote(NoteId),
    MissingNoteVariable(NoteId, String),
    MissingField(String),
    TypeMismatch(&'static str),
    DivisionByZero,
    NonFiniteNumber,
    EmptyAggregate,
    DepthLimit,
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingVariable(name) => write!(f, "Unknown variable: {name}"),
            Self::MissingControl(name) => write!(f, "Unknown control: {name}"),
            Self::MissingNote(id) => write!(f, "Unknown note: {}", id.0),
            Self::MissingNoteVariable(id, name) => {
                write!(f, "Unknown variable {name} in note {}", id.0)
            }
            Self::MissingField(field) => write!(f, "Unknown field: {field}"),
            Self::TypeMismatch(expected) => write!(f, "Expected {expected}"),
            Self::DivisionByZero => f.write_str("Division by zero"),
            Self::NonFiniteNumber => f.write_str("Non-finite number"),
            Self::EmptyAggregate => f.write_str("Cannot aggregate an empty collection"),
            Self::DepthLimit => f.write_str("View Spec nesting limit exceeded"),
        }
    }
}

impl std::error::Error for EvalError {}

pub(crate) const MAX_DEPTH: usize = 64;

pub fn eval_expr(expr: &Expr, ctx: &EvalContext) -> Result<EvalValue, EvalError> {
    eval(expr, &ctx.vars, &ctx.controls, ctx, MAX_DEPTH)
}

pub(crate) fn eval(
    expr: &Expr,
    vars: &BTreeMap<String, EvalValue>,
    controls: &BTreeMap<String, ControlValue>,
    ctx: &EvalContext,
    depth: usize,
) -> Result<EvalValue, EvalError> {
    let depth = depth.checked_sub(1).ok_or(EvalError::DepthLimit)?;
    let run = |expr| eval(expr, vars, controls, ctx, depth);
    Ok(match expr {
        Expr::Text(value) => EvalValue::Text(value.clone()),
        Expr::Number(value) => number(*value)?,
        Expr::Bool(value) => EvalValue::Bool(*value),
        Expr::Var(name) => vars
            .get(name)
            .cloned()
            .ok_or_else(|| EvalError::MissingVariable(name.clone()))?,
        Expr::Control(name) => controls
            .get(name)
            .map(EvalValue::from)
            .ok_or_else(|| EvalError::MissingControl(name.clone()))?,
        Expr::NoteText(id) => EvalValue::Text(
            ctx.note_texts
                .get(id)
                .cloned()
                .ok_or(EvalError::MissingNote(*id))?,
        ),
        Expr::NoteVar { note_id, var } => resolve_note_var(ctx, *note_id, var)
            .ok_or_else(|| EvalError::MissingNoteVariable(*note_id, var.clone()))?,
        Expr::Field { target, field } => {
            let record = run(target)?;
            lookup_record_field(&record, field)?.clone()
        }
        Expr::Add(a, b) | Expr::Sub(a, b) | Expr::Mul(a, b) | Expr::Div(a, b) => {
            let (a, b) = (run(a)?.as_number()?, run(b)?.as_number()?);
            number(match expr {
                Expr::Add(..) => a + b,
                Expr::Sub(..) => a - b,
                Expr::Mul(..) => a * b,
                _ => divide(a, b)?,
            })?
        }
        Expr::Neg(value) => number(-run(value)?.as_number()?)?,
        Expr::Sum(input) | Expr::Avg(input) | Expr::Min(input) | Expr::Max(input) => {
            let input = run(input)?;
            let (count, mut values) = input.values()?;
            let first = match expr {
                Expr::Sum(_) => 0.0,
                _ => values
                    .next()
                    .ok_or(EvalError::EmptyAggregate)?
                    .as_aggregate_number()?,
            };
            let result = values.try_fold(first, |acc, item| {
                let item = item.as_aggregate_number()?;
                Ok(match expr {
                    Expr::Min(_) => f64::min(acc, item),
                    Expr::Max(_) => f64::max(acc, item),
                    _ => acc + item,
                })
            })?;
            number(if matches!(expr, Expr::Avg(_)) {
                result / count as f64
            } else {
                result
            })?
        }
        Expr::Count(input) => EvalValue::Number(run(input)?.values()?.0 as f64),
        Expr::Filter {
            input,
            field,
            op,
            value,
        } => {
            let value = run(value)?;
            let mut kept = Vec::new();
            for row in run(input)?.into_list()? {
                if compare(row.field(field)?, *op, &value)? {
                    kept.push(row);
                }
            }
            EvalValue::List(kept)
        }
        Expr::SortBy {
            input,
            field,
            descending,
        } => EvalValue::List(sort(run(input)?.into_list()?, field, *descending)?),
        Expr::GroupBy { input, field } => EvalValue::Record(
            group(run(input)?.into_list()?, field)?
                .into_iter()
                .map(|(key, rows)| (key, EvalValue::List(rows)))
                .collect(),
        ),
        Expr::If {
            cond,
            then_branch,
            else_branch,
        } => {
            return run(if run(cond)?.as_bool()? {
                then_branch
            } else {
                else_branch
            });
        }
        Expr::Compare { left, op, right } => {
            EvalValue::Bool(compare(&run(left)?, *op, &run(right)?)?)
        }
    })
}

pub(crate) fn finite(value: f64) -> Result<f64, EvalError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(EvalError::NonFiniteNumber)
    }
}

pub(crate) fn divide(left: f64, right: f64) -> Result<f64, EvalError> {
    if right == 0.0 {
        Err(EvalError::DivisionByZero)
    } else {
        finite(left / right)
    }
}

fn number(value: f64) -> Result<EvalValue, EvalError> {
    finite(value).map(EvalValue::Number)
}

impl EvalValue {
    pub(crate) fn as_number(&self) -> Result<f64, EvalError> {
        match self {
            Self::Number(value) if value.is_finite() => Ok(*value),
            Self::Number(_) => Err(EvalError::NonFiniteNumber),
            Self::Text(text) => crate::number::parse_number(text)
                .map(|parsed| parsed.value)
                .ok_or(EvalError::TypeMismatch("a number")),
            _ => Err(EvalError::TypeMismatch("a number")),
        }
    }

    pub(crate) fn as_aggregate_number(&self) -> Result<f64, EvalError> {
        if let Self::Record(fields) = self {
            if let Some(value) = fields.get("value") {
                return value.as_number();
            }
            if let Some(amount) = fields.get("amount") {
                return amount.as_number();
            }
            let mut numeric = fields.values().filter_map(|v| match v {
                Self::Number(n) if n.is_finite() => Some(*n),
                _ => None,
            });
            if let Some(first) = numeric.next()
                && numeric.next().is_none()
            {
                return Ok(first);
            }
            return Err(EvalError::TypeMismatch("a number"));
        }
        self.as_number()
    }

    pub(crate) fn as_bool(&self) -> Result<bool, EvalError> {
        match self {
            Self::Bool(value) => Ok(*value),
            _ => Err(EvalError::TypeMismatch("a boolean")),
        }
    }

    pub(crate) fn into_list(self) -> Result<Vec<Self>, EvalError> {
        match self {
            Self::List(items) => Ok(items),
            _ => Err(EvalError::TypeMismatch("a list")),
        }
    }

    pub(crate) fn into_rows(self) -> Result<Vec<Self>, EvalError> {
        match self {
            Self::List(items) => Ok(items),
            Self::Record(fields) => Ok(fields
                .into_iter()
                .map(|(k, v)| {
                    let mut row = BTreeMap::new();
                    row.insert("key".to_owned(), Self::Text(k));
                    row.insert("value".to_owned(), v);
                    Self::Record(row)
                })
                .collect()),
            _ => Err(EvalError::TypeMismatch("a list or record")),
        }
    }

    fn values(&self) -> Result<(usize, impl Iterator<Item = &Self>), EvalError> {
        let (len, list, record) = match self {
            Self::List(items) => (items.len(), Some(items.iter()), None),
            Self::Record(items) => (items.len(), None, Some(items.values())),
            _ => return Err(EvalError::TypeMismatch("a list or record")),
        };
        Ok((
            len,
            list.into_iter()
                .flatten()
                .chain(record.into_iter().flatten()),
        ))
    }

    pub(crate) fn field(&self, name: &str) -> Result<&Self, EvalError> {
        if let Self::Record(fields) = self {
            fields
                .get(name)
                .ok_or_else(|| EvalError::MissingField(name.to_owned()))
        } else {
            Err(EvalError::TypeMismatch("a record"))
        }
    }

    pub(crate) fn scalar_label(&self) -> Result<String, EvalError> {
        match self {
            Self::Null => Ok("null".to_owned()),
            Self::Text(value) => Ok(value.clone()),
            Self::Number(_) => Ok(self.as_number()?.to_string()),
            Self::Bool(value) => Ok(value.to_string()),
            _ => Err(EvalError::TypeMismatch("a scalar")),
        }
    }
}

fn compare(a: &EvalValue, op: CompareOp, b: &EvalValue) -> Result<bool, EvalError> {
    Ok(match op {
        CompareOp::Eq => a == b,
        CompareOp::Ne => a != b,
        CompareOp::Contains => match (a, b) {
            (EvalValue::Text(text), EvalValue::Text(part)) => text.contains(part),
            (EvalValue::List(list), _) => list.contains(b),
            (EvalValue::Record(fields), EvalValue::Text(key)) => fields.contains_key(key),
            _ => {
                return Err(EvalError::TypeMismatch(
                    "text, a list, or a record for containment",
                ));
            }
        },
        op => {
            let ordering = scalar_cmp(a, b)?;
            match op {
                CompareOp::Lt => ordering.is_lt(),
                CompareOp::Le => !ordering.is_gt(),
                CompareOp::Gt => ordering.is_gt(),
                CompareOp::Ge => !ordering.is_lt(),
                _ => unreachable!(),
            }
        }
    })
}

fn lookup_in_map<'a>(map: &'a BTreeMap<String, EvalValue>, name: &str) -> Option<&'a EvalValue> {
    if let Some(value) = map.get(name) {
        return Some(value);
    }
    let exact = normalize_key(name);
    if let Some(value) = map
        .iter()
        .find_map(|(k, v)| (normalize_key(k) == exact).then_some(v))
    {
        return Some(value);
    }
    let base = normalize_base_key(name);
    let mut matches = map.iter().filter_map(|(k, v)| {
        let kb = normalize_base_key(k);
        (kb == exact || kb == base).then_some(v)
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn lookup_record_field<'a>(value: &'a EvalValue, field: &str) -> Result<&'a EvalValue, EvalError> {
    let EvalValue::Record(fields) = value else {
        return Err(EvalError::TypeMismatch("a record"));
    };
    lookup_in_map(fields, field).ok_or_else(|| EvalError::MissingField(field.to_owned()))
}

fn resolve_note_var(ctx: &EvalContext, note_id: NoteId, var: &str) -> Option<EvalValue> {
    if let Some(vars) = ctx.note_vars.get(&note_id) {
        if let Some(value) = lookup_in_map(vars, var) {
            return Some(value.clone());
        }
        for value in vars.values() {
            if let EvalValue::Record(fields) = value
                && let Some(found) = lookup_in_map(fields, var)
            {
                return Some(found.clone());
            }
        }
    }
    let text = ctx.note_texts.get(&note_id)?;
    let fallback = extract_note_key_values(text);
    lookup_in_map(&fallback, var).cloned()
}

fn scalar_cmp(a: &EvalValue, b: &EvalValue) -> Result<Ordering, EvalError> {
    match (a, b) {
        (EvalValue::Text(a), EvalValue::Text(b)) => Ok(a.cmp(b)),
        (EvalValue::Number(_), EvalValue::Number(_)) => {
            let (a, b) = (a.as_number()?, b.as_number()?);
            Ok(a.partial_cmp(&b).expect("finite numbers are comparable"))
        }
        (EvalValue::Bool(a), EvalValue::Bool(b)) => Ok(a.cmp(b)),
        _ => Err(EvalError::TypeMismatch("matching scalar types")),
    }
}

pub(crate) fn sort(
    rows: Vec<EvalValue>,
    field: &str,
    descending: bool,
) -> Result<Vec<EvalValue>, EvalError> {
    let mut keyed = Vec::with_capacity(rows.len());
    for row in rows {
        let key = row.field(field)?.clone();
        let exemplar = keyed.first().map_or(&key, |(key, _)| key);
        scalar_cmp(&key, exemplar)?;
        keyed.push((key, row));
    }
    keyed.sort_by(|(a, _), (b, _)| {
        let order = scalar_cmp(a, b).expect("validated homogeneous sort keys");
        if descending { order.reverse() } else { order }
    });
    Ok(keyed.into_iter().map(|(_, row)| row).collect())
}

pub(crate) fn group(
    rows: Vec<EvalValue>,
    field: &str,
) -> Result<BTreeMap<String, Vec<EvalValue>>, EvalError> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for row in rows {
        groups
            .entry(row.field(field)?.scalar_label()?)
            .or_default()
            .push(row);
    }
    Ok(groups)
}
