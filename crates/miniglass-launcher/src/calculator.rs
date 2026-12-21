/// Safe recursive-descent math expression evaluator for Spotlight inline calculator.
pub fn evaluate_expression(raw: &str) -> Option<f64> {
    let trimmed = raw.trim().trim_start_matches('=').trim();
    if trimmed.is_empty() {
        return None;
    }
    // Require at least one digit and either an operator, parens, or function call
    if !trimmed.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let has_math_cue = trimmed.contains(['+', '-', '*', '/', '^', '%', '(', ')'])
        || raw.trim().starts_with('=');
    if !has_math_cue {
        return None;
    }

    let tokens = tokenize(trimmed)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        depth: 0,
    };
    let val = parser.parse_expr()?;
    if parser.pos != tokens.len() || !val.is_finite() {
        return None;
    }
    Some(val)
}

pub fn format_calc_result(v: f64) -> String {
    if (v - v.round()).abs() < 1e-10 && v.abs() < 1e14 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{:.6}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Plus,
    Minus,
    Mul,
    Div,
    Pow,
    Mod,
    LParen,
    RParen,
}

fn tokenize(s: &str) -> Option<Vec<Tok>> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || c == '.' {
            let start = i;
            let mut dots = if c == '.' { 1 } else { 0 };
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                if chars[i] == '.' {
                    dots += 1;
                    if dots > 1 {
                        return None;
                    }
                }
                i += 1;
            }
            let num: f64 = chars[start..i].iter().collect::<String>().parse().ok()?;
            out.push(Tok::Num(num));
            continue;
        }
        if c.is_ascii_alphabetic() {
            let start = i;
            i += 1;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            out.push(Tok::Ident(ident.to_ascii_lowercase()));
            continue;
        }
        let tok = match c {
            '+' => Tok::Plus,
            '-' => Tok::Minus,
            '*' | '×' => Tok::Mul,
            '/' | '÷' => Tok::Div,
            '^' => Tok::Pow,
            '%' => Tok::Mod,
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            _ => return None,
        };
        out.push(tok);
        i += 1;
    }
    Some(out)
}

const MAX_DEPTH: usize = 64;

struct Parser<'a> {
    tokens: &'a [Tok],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn with_depth<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let res = f(self);
        self.depth -= 1;
        res
    }

    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&Tok> {
        let t = self.tokens.get(self.pos);
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn parse_expr(&mut self) -> Option<f64> {
        self.with_depth(|this| {
            let mut lhs = this.parse_term()?;
            while let Some(t) = this.peek() {
                match t {
                    Tok::Plus => {
                        this.next();
                        lhs += this.parse_term()?;
                    }
                    Tok::Minus => {
                        this.next();
                        lhs -= this.parse_term()?;
                    }
                    _ => break,
                }
            }
            Some(lhs)
        })
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        while let Some(t) = self.peek() {
            match t {
                Tok::Mul => {
                    self.next();
                    lhs *= self.parse_power()?;
                }
                Tok::Div => {
                    self.next();
                    let rhs = self.parse_power()?;
                    if rhs.abs() < 1e-15 {
                        return None;
                    }
                    lhs /= rhs;
                }
                Tok::Mod => {
                    self.next();
                    let rhs = self.parse_power()?;
                    if rhs.abs() < 1e-15 {
                        return None;
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_power(&mut self) -> Option<f64> {
        self.with_depth(|this| {
            let base = this.parse_unary()?;
            if matches!(this.peek(), Some(Tok::Pow)) {
                this.next();
                let exp = this.parse_power()?;
                Some(base.powf(exp))
            } else {
                Some(base)
            }
        })
    }

    fn parse_unary(&mut self) -> Option<f64> {
        self.with_depth(|this| match this.peek() {
            Some(Tok::Minus) => {
                this.next();
                Some(-this.parse_unary()?)
            }
            Some(Tok::Plus) => {
                this.next();
                this.parse_unary()
            }
            _ => this.parse_primary(),
        })
    }

    fn parse_primary(&mut self) -> Option<f64> {
        self.with_depth(|this| match this.next()?.clone() {
            Tok::Num(n) => Some(n),
            Tok::LParen => {
                let v = this.parse_expr()?;
                if !matches!(this.next(), Some(Tok::RParen)) {
                    return None;
                }
                Some(v)
            }
            Tok::Ident(name) => {
                if matches!(this.peek(), Some(Tok::LParen)) {
                    this.next();
                    let arg = this.parse_expr()?;
                    if !matches!(this.next(), Some(Tok::RParen)) {
                        return None;
                    }
                    match name.as_str() {
                        "sqrt" => Some(arg.sqrt()),
                        "sin" => Some(arg.sin()),
                        "cos" => Some(arg.cos()),
                        "tan" => Some(arg.tan()),
                        "abs" => Some(arg.abs()),
                        "ln" => Some(arg.ln()),
                        "log" => Some(arg.log10()),
                        "round" => Some(arg.round()),
                        "floor" => Some(arg.floor()),
                        "ceil" => Some(arg.ceil()),
                        _ => None,
                    }
                } else {
                    match name.as_str() {
                        "pi" => Some(std::f64::consts::PI),
                        "e" => Some(std::f64::consts::E),
                        _ => None,
                    }
                }
            }
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_expressions_accurately() {
        assert_eq!(evaluate_expression("1920*0.75"), Some(1440.0));
        assert_eq!(evaluate_expression("=sqrt(144)+2^3"), Some(20.0));
        assert_eq!(evaluate_expression("(10 + 5) * -2"), Some(-30.0));
        assert!(evaluate_expression("10 / 0").is_none());
        assert!(evaluate_expression("chrome").is_none());
        assert_eq!(format_calc_result(1440.0), "1440");
        assert_eq!(format_calc_result(3.25), "3.25");
    }

    #[test]
    fn rejects_deeply_nested_expressions_without_stack_overflow() {
        let deep_parens = format!("{}1{}", "(".repeat(1000), ")".repeat(1000));
        assert!(evaluate_expression(&deep_parens).is_none());

        let deep_unary = format!("{}1", "-".repeat(1000));
        assert!(evaluate_expression(&deep_unary).is_none());

        let deep_pow = "2^".repeat(1000) + "2";
        assert!(evaluate_expression(&deep_pow).is_none());
    }
}
