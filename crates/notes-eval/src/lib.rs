use notes_domain::InlineAnnotation;

/// Extract arithmetic lines ending in "=". The ranges are UTF-8 byte offsets.
pub fn annotate(source: &str) -> Vec<InlineAnnotation> {
    let mut annotations = Vec::new();
    let mut offset = 0;
    for (line_index, line) in source.split_inclusive('\n').enumerate() {
        if let Some(prefix) = line.trim_end().strip_suffix('=') {
            let expression = prefix.trim();
            let start = offset + prefix.len() - prefix.trim_start().len();
            // shortcut: parse at most 256 bytes per expression; use an incremental parser for larger formulas.
            if expression.len() <= 256 && expression.contains(['+', '-', '*', '/']) {
                let mut parser = Parser(expression);
                if let Some(value) = parser.expression(0)
                    && parser.0.trim().is_empty()
                    && value.is_finite()
                {
                    annotations.push(InlineAnnotation {
                        source_bytes: start..start + expression.len(),
                        line: line_index,
                        expression: expression.to_owned(),
                        display: value.to_string(),
                        value: Some(value),
                        error: None,
                    });
                }
            }
        }
        offset += line.len();
    }
    annotations
}

struct Parser<'a>(&'a str);

impl Parser<'_> {
    fn expression(&mut self, minimum_precedence: u8) -> Option<f64> {
        let mut value = self.atom()?;
        loop {
            self.0 = self.0.trim_start();
            let Some(op) = self.0.as_bytes().first().copied() else {
                break;
            };
            let precedence = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => break,
            };
            if precedence < minimum_precedence {
                break;
            }
            self.0 = &self.0[1..];
            let rhs = self.expression(precedence + 1)?;
            value = match op {
                b'+' => value + rhs,
                b'-' => value - rhs,
                b'*' => value * rhs,
                b'/' if rhs != 0.0 => value / rhs,
                _ => return None,
            };
            if !value.is_finite() {
                return None;
            }
        }
        Some(value)
    }

    fn atom(&mut self) -> Option<f64> {
        self.0 = self.0.trim_start();
        if let Some(rest) = self.0.strip_prefix('-') {
            self.0 = rest;
            return Some(-self.atom()?);
        }
        if let Some(rest) = self.0.strip_prefix('(') {
            self.0 = rest;
            let result = self.expression(0)?;
            self.0 = self.0.strip_prefix(')')?;
            return Some(result);
        }
        let end = self
            .0
            .bytes()
            .take_while(|c| c.is_ascii_digit() || *c == b'.')
            .count();
        let (number, rest) = self.0.split_at(end);
        self.0 = rest;
        number.parse().ok()
    }
}
