//! Pure expression evaluation and static checks. No scripting engine is involved.

use std::fmt;

use lamina_scene::{BinOp, Expr, ProtoValue, VarType, VariableId};

/// Deepest expression tree accepted. Bounds recursion on hostile or corrupt input.
pub const MAX_EXPR_DEPTH: usize = 32;

/// Why an expression could not be evaluated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvalError {
    UnknownVariable(VariableId),
    TypeMismatch,
    /// A literal or a result was NaN or infinite.
    NonFinite,
    TooDeep,
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::UnknownVariable(v) => write!(f, "variable {} does not exist", v.0),
            EvalError::TypeMismatch => f.write_str("operand types do not match the operator"),
            EvalError::NonFinite => f.write_str("a number is not finite"),
            EvalError::TooDeep => f.write_str("expression is nested too deeply"),
        }
    }
}

impl std::error::Error for EvalError {}

fn finite(v: f64) -> Result<f64, EvalError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(EvalError::NonFinite)
    }
}

/// Evaluates `e`. `vars` returns the current value of a variable. `&&` and `||` short-circuit,
/// so the right side of `false && x` is not evaluated.
pub fn eval(e: &Expr, vars: &dyn Fn(VariableId) -> Option<ProtoValue>) -> Result<ProtoValue, EvalError> {
    eval_at(e, vars, 0)
}

fn eval_at(e: &Expr, vars: &dyn Fn(VariableId) -> Option<ProtoValue>, depth: usize) -> Result<ProtoValue, EvalError> {
    if depth > MAX_EXPR_DEPTH {
        return Err(EvalError::TooDeep);
    }
    match e {
        Expr::Lit(v) => {
            if let ProtoValue::Number(n) = v {
                finite(*n)?;
            }
            Ok(v.clone())
        }
        Expr::Var(id) => vars(*id).ok_or(EvalError::UnknownVariable(*id)),
        Expr::Not(inner) => match eval_at(inner, vars, depth + 1)? {
            ProtoValue::Bool(b) => Ok(ProtoValue::Bool(!b)),
            _ => Err(EvalError::TypeMismatch),
        },
        Expr::Bin(op, l, r) => {
            let lv = eval_at(l, vars, depth + 1)?;
            match op {
                BinOp::And | BinOp::Or => {
                    let ProtoValue::Bool(a) = lv else { return Err(EvalError::TypeMismatch) };
                    if (*op == BinOp::And && !a) || (*op == BinOp::Or && a) {
                        // The right side is skipped but must still be well typed to be valid; the
                        // static `check` enforces that, evaluation does not need it.
                        return Ok(ProtoValue::Bool(a));
                    }
                    match eval_at(r, vars, depth + 1)? {
                        ProtoValue::Bool(b) => Ok(ProtoValue::Bool(b)),
                        _ => Err(EvalError::TypeMismatch),
                    }
                }
                _ => {
                    let rv = eval_at(r, vars, depth + 1)?;
                    binary(*op, lv, rv)
                }
            }
        }
    }
}

fn binary(op: BinOp, l: ProtoValue, r: ProtoValue) -> Result<ProtoValue, EvalError> {
    use ProtoValue::{Bool, Number, Text};
    match (op, l, r) {
        (BinOp::Eq, a, b) if a.ty() == b.ty() => Ok(Bool(a == b)),
        (BinOp::Ne, a, b) if a.ty() == b.ty() => Ok(Bool(a != b)),
        (BinOp::Lt, Number(a), Number(b)) => Ok(Bool(a < b)),
        (BinOp::Gt, Number(a), Number(b)) => Ok(Bool(a > b)),
        (BinOp::Le, Number(a), Number(b)) => Ok(Bool(a <= b)),
        (BinOp::Ge, Number(a), Number(b)) => Ok(Bool(a >= b)),
        (BinOp::Lt, Text(a), Text(b)) => Ok(Bool(a < b)),
        (BinOp::Gt, Text(a), Text(b)) => Ok(Bool(a > b)),
        (BinOp::Le, Text(a), Text(b)) => Ok(Bool(a <= b)),
        (BinOp::Ge, Text(a), Text(b)) => Ok(Bool(a >= b)),
        (BinOp::Add, Number(a), Number(b)) => Ok(Number(finite(a + b)?)),
        (BinOp::Add, Text(a), Text(b)) => Ok(Text(a + &b)),
        (BinOp::Sub, Number(a), Number(b)) => Ok(Number(finite(a - b)?)),
        _ => Err(EvalError::TypeMismatch),
    }
}

/// Type-checks `e` without evaluating it, so a bad expression is rejected when it is edited
/// rather than when it first runs. `types` returns the declared type of a variable.
pub fn check(e: &Expr, types: &dyn Fn(VariableId) -> Option<VarType>) -> Result<VarType, EvalError> {
    check_at(e, types, 0)
}

fn check_at(e: &Expr, types: &dyn Fn(VariableId) -> Option<VarType>, depth: usize) -> Result<VarType, EvalError> {
    if depth > MAX_EXPR_DEPTH {
        return Err(EvalError::TooDeep);
    }
    match e {
        Expr::Lit(v) => {
            if let ProtoValue::Number(n) = v {
                finite(*n)?;
            }
            Ok(v.ty())
        }
        Expr::Var(id) => types(*id).ok_or(EvalError::UnknownVariable(*id)),
        Expr::Not(inner) => match check_at(inner, types, depth + 1)? {
            VarType::Bool => Ok(VarType::Bool),
            _ => Err(EvalError::TypeMismatch),
        },
        Expr::Bin(op, l, r) => {
            let (a, b) = (check_at(l, types, depth + 1)?, check_at(r, types, depth + 1)?);
            match op {
                BinOp::And | BinOp::Or if a == VarType::Bool && b == VarType::Bool => Ok(VarType::Bool),
                BinOp::Eq | BinOp::Ne if a == b => Ok(VarType::Bool),
                BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge if a == b && a != VarType::Bool => Ok(VarType::Bool),
                BinOp::Add if a == b && a != VarType::Bool => Ok(a),
                BinOp::Sub if a == VarType::Number && b == VarType::Number => Ok(VarType::Number),
                _ => Err(EvalError::TypeMismatch),
            }
        }
    }
}

/// Accepts only absolute `http` and `https` URLs with a host, no credentials and no
/// whitespace or control characters (Req 46.3). Returns the reason when rejected.
pub fn validate_url(url: &str) -> Result<(), &'static str> {
    if url.len() > 2048 {
        return Err("the URL is too long");
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("the URL contains whitespace or control characters");
    }
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return Err("only http and https URLs can be opened");
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.starts_with(':') {
        return Err("the URL has no host");
    }
    if authority.contains('@') {
        return Err("the URL must not contain credentials");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_vars(_: VariableId) -> Option<ProtoValue> {
        None
    }

    fn num(n: f64) -> Expr {
        Expr::Lit(ProtoValue::Number(n))
    }

    #[test]
    fn arithmetic_and_comparison() {
        let e = Expr::bin(BinOp::Gt, Expr::bin(BinOp::Add, num(2.0), num(3.0)), Expr::bin(BinOp::Sub, num(10.0), num(6.0)));
        assert_eq!(eval(&e, &no_vars), Ok(ProtoValue::Bool(true)));
    }

    #[test]
    fn variables_and_logic() {
        let vars = |id: VariableId| match id.0 {
            1 => Some(ProtoValue::Bool(true)),
            2 => Some(ProtoValue::Text("a".into())),
            _ => None,
        };
        let e = Expr::bin(
            BinOp::And,
            Expr::Var(VariableId(1)),
            Expr::not(Expr::bin(BinOp::Eq, Expr::Var(VariableId(2)), Expr::Lit(ProtoValue::Text("b".into())))),
        );
        assert_eq!(eval(&e, &vars), Ok(ProtoValue::Bool(true)));
        assert_eq!(eval(&Expr::Var(VariableId(9)), &vars), Err(EvalError::UnknownVariable(VariableId(9))));
    }

    #[test]
    fn short_circuit_skips_unknown_right_side() {
        let e = Expr::bin(BinOp::Or, Expr::Lit(ProtoValue::Bool(true)), Expr::Var(VariableId(7)));
        assert_eq!(eval(&e, &no_vars), Ok(ProtoValue::Bool(true)));
    }

    #[test]
    fn type_errors_and_non_finite() {
        let e = Expr::bin(BinOp::Add, num(1.0), Expr::Lit(ProtoValue::Text("x".into())));
        assert_eq!(eval(&e, &no_vars), Err(EvalError::TypeMismatch));
        assert_eq!(check(&e, &|_| None), Err(EvalError::TypeMismatch));
        let big = Expr::bin(BinOp::Add, num(f64::MAX), num(f64::MAX));
        assert_eq!(eval(&big, &no_vars), Err(EvalError::NonFinite));
        assert_eq!(eval(&num(f64::NAN), &no_vars), Err(EvalError::NonFinite));
    }

    #[test]
    fn deep_trees_are_rejected() {
        let mut e = num(1.0);
        for _ in 0..200 {
            e = Expr::bin(BinOp::Add, e, num(1.0));
        }
        assert_eq!(eval(&e, &no_vars), Err(EvalError::TooDeep));
        assert_eq!(check(&e, &|_| None), Err(EvalError::TooDeep));
    }

    #[test]
    fn check_reports_result_type() {
        let e = Expr::bin(BinOp::Add, Expr::Var(VariableId(1)), num(1.0));
        assert_eq!(check(&e, &|_| Some(VarType::Number)), Ok(VarType::Number));
        assert_eq!(check(&e, &|_| Some(VarType::Bool)), Err(EvalError::TypeMismatch));
    }

    #[test]
    fn urls_allow_only_http_and_https() {
        for ok in ["http://example.com", "HTTPS://Example.com/a?b#c", "https://localhost:8080"] {
            assert!(validate_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://x.com",
            "https://",
            "https:///path",
            "https://user:pw@example.com",
            "https://exa mple.com",
            "example.com",
            "",
            "https://a.com/\n",
        ] {
            assert!(validate_url(bad).is_err(), "{bad}");
        }
    }
}
