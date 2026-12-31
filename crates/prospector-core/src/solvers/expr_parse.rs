//! Pure-Rust algebraic inequality & symbolic check expression parser.
//!
//! Unifies two workflows behind one verified Rust parser (zero external deps):
//! 1. Standalone numeric comparisons (`"margin: (90-4)*220 >= 9600+78*120"`),
//!    matching Pi's `prospect_check` line grammar (optional `label:`, unary
//!    `+`/`-`, parentheses, `+ - * /`, `<= >= < > = ==`, `;` or `\n` separators).
//! 2. Compact symbolic `Decision.checks` strings referencing `Fact` IDs
//!    (`"loop_ok: imu_ms + ekf_ms + mesh_ms + ctrl_ms <= loop_cap"` or
//!    `"2 * node_w + 15 <= bus_cap"`), inferring constant units from sibling
//!    facts so authors and LLMs need not hand-write verbose nested JSON ASTs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::calculation::{Expr, Op, Rule};
use crate::decisions::{Check, Fact, Kind};

const SYNTAX_HELP: &str = "Give one comparison per line, e.g. margin: (90-4)*220 >= 9600+78*120 or loop_ok: a + b <= cap. Supports optional label:, unary minus, + - * / ( ) and <= >= < > =.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParsedNumericLine {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub line: String,
    pub rule: Rule,
    pub facts: Vec<Fact>,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(String, f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
    Cmp(Op),
}

fn split_optional_label(raw: &str) -> (Option<String>, &str) {
    let trimmed = raw.trim();
    let Some(colon) = trimmed.find(':') else {
        return (None, trimmed);
    };
    let head = trimmed[..colon].trim();
    let tail = trimmed[colon + 1..].trim();
    if head.is_empty() || head.len() > 48 || tail.is_empty() {
        return (None, trimmed);
    }
    let mut chars = head.chars();
    let Some(first) = chars.next() else {
        return (None, trimmed);
    };
    if !first.is_ascii_alphabetic() && first != '_' {
        return (None, trimmed);
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ' | '/')) {
        return (None, trimmed);
    }
    (Some(head.to_string()), tail)
}

fn parse_number_token(raw: &str) -> Result<f64, String> {
    let significant: usize = raw
        .trim_start_matches('0')
        .chars()
        .filter(|&c| c != '.')
        .count();
    if significant > 15 {
        return Err("Use smaller numbers or rescale first.".into());
    }
    let val: f64 = raw.parse().map_err(|_| SYNTAX_HELP.to_string())?;
    if !val.is_finite() || (val == 0.0 && raw.chars().any(|c| c.is_ascii_digit() && c != '0')) {
        return Err("Use smaller numbers or rescale first.".into());
    }
    Ok(val)
}

fn tokenize(input: &str, allow_idents: bool) -> Result<Vec<Tok>, String> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'+' {
            out.push(Tok::Plus);
            i += 1;
        } else if b == b'-' {
            out.push(Tok::Minus);
            i += 1;
        } else if b == b'*' {
            out.push(Tok::Star);
            i += 1;
        } else if b == b'/' {
            out.push(Tok::Slash);
            i += 1;
        } else if b == b'(' {
            out.push(Tok::LParen);
            i += 1;
        } else if b == b')' {
            out.push(Tok::RParen);
            i += 1;
        } else if i + 1 < bytes.len() && &bytes[i..i + 2] == b"<=" {
            out.push(Tok::Cmp(Op::Le));
            i += 2;
        } else if i + 1 < bytes.len() && &bytes[i..i + 2] == b">=" {
            out.push(Tok::Cmp(Op::Ge));
            i += 2;
        } else if i + 1 < bytes.len() && &bytes[i..i + 2] == b"==" {
            out.push(Tok::Cmp(Op::Eq));
            i += 2;
        } else if b == b'<' {
            out.push(Tok::Cmp(Op::Lt));
            i += 1;
        } else if b == b'>' {
            out.push(Tok::Cmp(Op::Gt));
            i += 1;
        } else if b == b'=' {
            out.push(Tok::Cmp(Op::Eq));
            i += 1;
        } else if b.is_ascii_digit() || (b == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            let mut dots = 0usize;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                if bytes[i] == b'.' {
                    dots += 1;
                    if dots > 1 {
                        return Err(SYNTAX_HELP.into());
                    }
                }
                i += 1;
            }
            // Reject glued unit suffixes like `10ms` in numeric-only mode so unit mistakes fail closed.
            if i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
                return Err(SYNTAX_HELP.into());
            }
            let raw = &input[start..i];
            let val = parse_number_token(raw)?;
            out.push(Tok::Num(raw.to_string(), val));
        } else if allow_idents && (b.is_ascii_alphabetic() || b == b'_') {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
            {
                // Stop before `-` if followed by whitespace or digit after whitespace; only allow
                // hyphen inside valid fact IDs when immediately followed by an ASCII letter.
                if bytes[i] == b'-'
                    && (i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_alphabetic())
                {
                    break;
                }
                i += 1;
            }
            out.push(Tok::Ident(input[start..i].to_string()));
        } else {
            return Err(SYNTAX_HELP.into());
        }
    }
    if out.is_empty() {
        return Err(SYNTAX_HELP.into());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 1. Standalone numeric line parser (prospect_check parity)
// ---------------------------------------------------------------------------

struct NumericParser<'a> {
    tokens: &'a [Tok],
    pos: usize,
    raw_line: &'a str,
    facts: Vec<Fact>,
}

impl<'a> NumericParser<'a> {
    fn push_fact(&mut self, spelling: &str, value: f64) -> Expr {
        let id = format!("n{}", self.facts.len());
        self.facts.push(Fact {
            id: id.clone(),
            text: format!("{id} = {spelling}"),
            kind: Kind::Supplied,
            quote: self.raw_line.to_string(),
            source: "Proposed numeric scenario".into(),
            unit: "1".into(),
            quality: "exact".into(),
            value: Some(value),
            ..Default::default()
        });
        Expr::Fact(id)
    }

    fn parse_expr(&mut self, min_prec: u8) -> Result<Expr, String> {
        let tok = self.tokens.get(self.pos).ok_or_else(|| SYNTAX_HELP.to_string())?.clone();
        self.pos += 1;
        let mut left = match tok {
            Tok::Minus => {
                let zero = self.push_fact("0", 0.0);
                let rhs = self.parse_expr(3)?;
                Expr::Sub(Box::new([zero, rhs]))
            }
            Tok::Plus => self.parse_expr(3)?,
            Tok::LParen => {
                let inner = self.parse_expr(0)?;
                if !matches!(self.tokens.get(self.pos), Some(Tok::RParen)) {
                    return Err(SYNTAX_HELP.into());
                }
                self.pos += 1;
                inner
            }
            Tok::Num(raw, val) => self.push_fact(&raw, val),
            _ => return Err(SYNTAX_HELP.into()),
        };

        while let Some(next) = self.tokens.get(self.pos) {
            let prec = match next {
                Tok::Plus | Tok::Minus => 1,
                Tok::Star | Tok::Slash => 2,
                _ => break,
            };
            if prec <= min_prec {
                break;
            }
            let op_tok = next.clone();
            self.pos += 1;
            let rhs = self.parse_expr(prec)?;
            left = match op_tok {
                Tok::Plus => Expr::Add(vec![left, rhs]),
                Tok::Minus => Expr::Sub(Box::new([left, rhs])),
                Tok::Star => Expr::Mul(vec![left, rhs]),
                Tok::Slash => Expr::Div(Box::new([left, rhs])),
                _ => unreachable!(),
            };
        }
        Ok(left)
    }
}

/// Parse a single numeric comparison line into a `Rule::Compare` + dimensionless facts.
pub fn parse_numeric_line(raw_line: &str) -> Result<ParsedNumericLine, String> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return Err(SYNTAX_HELP.into());
    }
    let (label, expr_body) = split_optional_label(trimmed);
    let tokens = tokenize(expr_body, false)?;
    let mut parser = NumericParser {
        tokens: &tokens,
        pos: 0,
        raw_line: trimmed,
        facts: Vec::new(),
    };
    let left = parser.parse_expr(0)?;
    let Some(Tok::Cmp(op)) = parser.tokens.get(parser.pos).cloned() else {
        return Err(SYNTAX_HELP.into());
    };
    parser.pos += 1;
    let right = parser.parse_expr(0)?;
    if parser.pos != parser.tokens.len() {
        return Err(SYNTAX_HELP.into());
    }
    Ok(ParsedNumericLine {
        label,
        line: trimmed.to_string(),
        rule: Rule::Compare { left, op, right },
        facts: parser.facts,
    })
}

/// Per-line parse outcome `(raw_line, parsed_or_error)`.
pub type NumericLineParseResult = (String, Result<ParsedNumericLine, String>);

/// Split a multi-line or semicolon-delimited string into individual lines,
/// returning per-line `Result`s so one bad line never erases valid siblings.
pub fn parse_numeric_lines(lines: &str) -> Result<Vec<NumericLineParseResult>, String> {
    let rows: Vec<&str> = lines
        .split(['\n', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if rows.is_empty() {
        return Err("Supply at least one comparison.".into());
    }
    Ok(rows
        .into_iter()
        .map(|r| (r.to_string(), parse_numeric_line(r)))
        .collect())
}

// ---------------------------------------------------------------------------
// 2. Symbolic Fact-referencing Check string parser for Decision.checks
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum SymAst {
    Fact(String),
    Num(String, f64),
    Neg(Box<SymAst>),
    Bin(char, Box<SymAst>, Box<SymAst>),
}

struct SymParser<'a> {
    tokens: &'a [Tok],
    pos: usize,
}

impl<'a> SymParser<'a> {
    fn parse_expr(&mut self, min_prec: u8) -> Result<SymAst, String> {
        let tok = self.tokens.get(self.pos).ok_or_else(|| SYNTAX_HELP.to_string())?.clone();
        self.pos += 1;
        let mut left = match tok {
            Tok::Minus => SymAst::Neg(Box::new(self.parse_expr(3)?)),
            Tok::Plus => self.parse_expr(3)?,
            Tok::LParen => {
                let inner = self.parse_expr(0)?;
                if !matches!(self.tokens.get(self.pos), Some(Tok::RParen)) {
                    return Err(SYNTAX_HELP.into());
                }
                self.pos += 1;
                inner
            }
            Tok::Ident(id) => SymAst::Fact(id),
            Tok::Num(raw, val) => SymAst::Num(raw, val),
            _ => return Err(SYNTAX_HELP.into()),
        };

        while let Some(next) = self.tokens.get(self.pos) {
            let (op_ch, prec) = match next {
                Tok::Plus => ('+', 1),
                Tok::Minus => ('-', 1),
                Tok::Star => ('*', 2),
                Tok::Slash => ('/', 2),
                _ => break,
            };
            if prec <= min_prec {
                break;
            }
            self.pos += 1;
            let rhs = self.parse_expr(prec)?;
            left = SymAst::Bin(op_ch, Box::new(left), Box::new(rhs));
        }
        Ok(left)
    }
}

fn infer_unit(node: &SymAst, fact_units: &BTreeMap<String, String>) -> Option<String> {
    match node {
        SymAst::Fact(id) => fact_units.get(id).cloned().filter(|u| !u.trim().is_empty()),
        SymAst::Num(_, _) => None,
        SymAst::Neg(inner) => infer_unit(inner, fact_units),
        SymAst::Bin('+' | '-', a, b) => infer_unit(a, fact_units).or_else(|| infer_unit(b, fact_units)),
        SymAst::Bin('*', a, b) => match (infer_unit(a, fact_units), infer_unit(b, fact_units)) {
            (Some(u), None) | (None, Some(u)) => Some(u),
            _ => None,
        },
        SymAst::Bin('/', a, b) => match (infer_unit(a, fact_units), infer_unit(b, fact_units)) {
            (Some(u), None) => Some(u),
            _ => None,
        },
        SymAst::Bin(_, _, _) => None,
    }
}

fn slug_check_id(raw: &str, fallback: &str) -> String {
    let mut s = String::new();
    let mut prev_under = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
            prev_under = false;
        } else if !prev_under {
            s.push('_');
            prev_under = true;
        }
    }
    let trimmed = s.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_sym(
    node: &SymAst,
    expected_unit: &str,
    in_coeff_slot: bool,
    check_id: &str,
    raw_check: &str,
    fact_units: &BTreeMap<String, String>,
    extra_facts: &mut Vec<Fact>,
    used_ids: &mut std::collections::BTreeSet<String>,
) -> Expr {
    match node {
        SymAst::Fact(id) => Expr::Fact(id.clone()),
        SymAst::Num(raw, val) => {
            if in_coeff_slot && *val > 0.0 && val.fract() == 0.0 && *val <= f64::from(u32::MAX) {
                return Expr::Factor(*val as u32);
            }
            let mut idx = extra_facts.len() + 1;
            let mut fid = format!("{check_id}_c{idx}");
            while used_ids.contains(&fid) || fact_units.contains_key(&fid) {
                idx += 1;
                fid = format!("{check_id}_c{idx}");
            }
            used_ids.insert(fid.clone());
            let unit = if in_coeff_slot || expected_unit.is_empty() {
                "1".to_string()
            } else {
                expected_unit.to_string()
            };
            extra_facts.push(Fact {
                id: fid.clone(),
                text: format!("{raw}{}", if unit == "1" { String::new() } else { format!(" {unit}") }),
                kind: Kind::Supplied,
                quote: raw_check.to_string(),
                source: "Check expression constant".into(),
                unit,
                quality: "exact".into(),
                value: Some(*val),
                auxiliary: false,
                ..Default::default()
            });
            Expr::Fact(fid)
        }
        SymAst::Neg(inner) => {
            let zero = lower_sym(
                &SymAst::Num("0".into(), 0.0),
                expected_unit,
                false,
                check_id,
                raw_check,
                fact_units,
                extra_facts,
                used_ids,
            );
            let rhs = lower_sym(
                inner,
                expected_unit,
                false,
                check_id,
                raw_check,
                fact_units,
                extra_facts,
                used_ids,
            );
            Expr::Sub(Box::new([zero, rhs]))
        }
        SymAst::Bin('+', a, b) => {
            let u = infer_unit(a, fact_units)
                .or_else(|| infer_unit(b, fact_units))
                .unwrap_or_else(|| expected_unit.to_string());
            let la = lower_sym(a, &u, false, check_id, raw_check, fact_units, extra_facts, used_ids);
            let lb = lower_sym(b, &u, false, check_id, raw_check, fact_units, extra_facts, used_ids);
            Expr::Add(vec![la, lb])
        }
        SymAst::Bin('-', a, b) => {
            let u = infer_unit(a, fact_units)
                .or_else(|| infer_unit(b, fact_units))
                .unwrap_or_else(|| expected_unit.to_string());
            let la = lower_sym(a, &u, false, check_id, raw_check, fact_units, extra_facts, used_ids);
            let lb = lower_sym(b, &u, false, check_id, raw_check, fact_units, extra_facts, used_ids);
            Expr::Sub(Box::new([la, lb]))
        }
        SymAst::Bin('*', a, b) => {
            let a_is_num = matches!(**a, SymAst::Num(_, _));
            let b_is_num = matches!(**b, SymAst::Num(_, _));
            let la = lower_sym(
                a,
                expected_unit,
                a_is_num && !b_is_num,
                check_id,
                raw_check,
                fact_units,
                extra_facts,
                used_ids,
            );
            let lb = lower_sym(
                b,
                expected_unit,
                b_is_num && !a_is_num,
                check_id,
                raw_check,
                fact_units,
                extra_facts,
                used_ids,
            );
            Expr::Mul(vec![la, lb])
        }
        SymAst::Bin('/', a, b) => {
            let b_is_num = matches!(**b, SymAst::Num(_, _));
            let la = lower_sym(a, expected_unit, false, check_id, raw_check, fact_units, extra_facts, used_ids);
            let lb = lower_sym(b, expected_unit, b_is_num, check_id, raw_check, fact_units, extra_facts, used_ids);
            Expr::Div(Box::new([la, lb]))
        }
        SymAst::Bin(_, _, _) => unreachable!(),
    }
}

/// Compile a shorthand symbolic check expression (e.g.
/// `"loop_ok: imu_ms + ekf_ms + mesh_ms + ctrl_ms <= loop_cap"` or
/// `"2 * replica_w + 15 <= 120"`) into a typed `Check` plus any synthesized
/// unit-matched constant `Fact`s.
pub fn parse_symbolic_check(
    raw: &str,
    default_id: &str,
    fact_units: &BTreeMap<String, String>,
) -> Result<(Check, Vec<Fact>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SYNTAX_HELP.into());
    }
    let (opt_label, body) = split_optional_label(trimmed);
    let check_id = opt_label
        .as_deref()
        .map(|l| slug_check_id(l, default_id))
        .unwrap_or_else(|| default_id.to_string());
    let label = opt_label.unwrap_or_else(|| body.to_string());

    let tokens = tokenize(body, true)?;
    let mut parser = SymParser { tokens: &tokens, pos: 0 };
    let left_ast = parser.parse_expr(0)?;
    let Some(Tok::Cmp(op)) = parser.tokens.get(parser.pos).cloned() else {
        return Err(SYNTAX_HELP.into());
    };
    parser.pos += 1;
    let right_ast = parser.parse_expr(0)?;
    if parser.pos != parser.tokens.len() {
        return Err(SYNTAX_HELP.into());
    }

    let shared_unit = infer_unit(&left_ast, fact_units)
        .or_else(|| infer_unit(&right_ast, fact_units))
        .unwrap_or_else(|| "1".to_string());

    let mut extra_facts = Vec::new();
    let mut used_ids = std::collections::BTreeSet::new();
    let left = lower_sym(
        &left_ast,
        &shared_unit,
        false,
        &check_id,
        trimmed,
        fact_units,
        &mut extra_facts,
        &mut used_ids,
    );
    let right = lower_sym(
        &right_ast,
        &shared_unit,
        false,
        &check_id,
        trimmed,
        fact_units,
        &mut extra_facts,
        &mut used_ids,
    );

    Ok((
        Check {
            id: check_id,
            label,
            rule: Rule::Compare { left, op, right },
        },
        extra_facts,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calculation::{Input, Status, compute};

    fn eval_line(line: &str) -> Status {
        let parsed = parse_numeric_line(line).unwrap();
        let inputs: BTreeMap<String, Input> = parsed
            .facts
            .into_iter()
            .map(|f| (f.id.clone(), f.input().unwrap()))
            .collect();
        compute(&parsed.rule, &inputs).status
    }

    #[test]
    fn numeric_line_supports_labels_unary_minus_precedence_and_parentheses() {
        assert_eq!(eval_line("margin: (90-4)*220 >= 9600+78*120"), Status::Failed);
        assert_eq!(eval_line("headroom: (95-4)*220 >= 9600+78*120"), Status::Met);
        assert_eq!(eval_line("neg: -4.2 <= -3.9"), Status::Met);
        assert_eq!(eval_line("eq: 6 + 5 + 2 + 3 == 16"), Status::Met);
        assert!(parse_numeric_line("10ms <= 20ms").is_err());
    }

    #[test]
    fn symbolic_check_compiles_fact_sums_factors_and_unit_matched_constants() {
        let units = BTreeMap::from([
            ("imu_ms".to_string(), "ms".to_string()),
            ("ekf_ms".to_string(), "ms".to_string()),
            ("loop_cap".to_string(), "ms".to_string()),
        ]);
        let (chk, extra) =
            parse_symbolic_check("loop_ok: 2 * imu_ms + ekf_ms + 3 <= loop_cap", "c1", &units)
                .unwrap();
        assert_eq!(chk.id, "loop_ok");
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].unit, "ms");
        let mut inputs = BTreeMap::from([
            (
                "imu_ms".to_string(),
                Input {
                    value: 6.0,
                    upper: None,
                    unit: "ms".into(),
                    quality: "exact".into(),
                },
            ),
            (
                "ekf_ms".to_string(),
                Input {
                    value: 5.0,
                    upper: None,
                    unit: "ms".into(),
                    quality: "exact".into(),
                },
            ),
            (
                "loop_cap".to_string(),
                Input {
                    value: 20.0,
                    upper: None,
                    unit: "ms".into(),
                    quality: "hard_bound".into(),
                },
            ),
        ]);
        for f in extra {
            inputs.insert(f.id.clone(), f.input().unwrap());
        }
        let res = compute(&chk.rule, &inputs);
        assert_eq!(res.status, Status::Met);
    }
}
