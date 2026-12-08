use std::rc::Rc;

enum Expr {
    Val(i32),
    Var(&'static str),
    Add(Rc<Expr>, Rc<Expr>),
    Mul(Rc<Expr>, Rc<Expr>),
    Pow(Rc<Expr>, Rc<Expr>),
    Ln(Rc<Expr>),
}

fn val(n: i32) -> Rc<Expr> {
    Rc::new(Expr::Val(n))
}

fn add(f: Rc<Expr>, g: Rc<Expr>) -> Rc<Expr> {
    match (&*f, &*g) {
        (Expr::Val(0), _) => g,
        (_, Expr::Val(0)) => f,
        (Expr::Val(a), Expr::Val(b)) => val(a + b),
        _ => Rc::new(Expr::Add(f, g)),
    }
}

fn mul(f: Rc<Expr>, g: Rc<Expr>) -> Rc<Expr> {
    match (&*f, &*g) {
        (Expr::Val(0), _) | (_, Expr::Val(0)) => val(0),
        (Expr::Val(1), _) => g,
        (_, Expr::Val(1)) => f,
        (Expr::Val(a), Expr::Val(b)) => val(a * b),
        _ => Rc::new(Expr::Mul(f, g)),
    }
}

fn pow(f: Rc<Expr>, g: Rc<Expr>) -> Rc<Expr> {
    match (&*f, &*g) {
        (Expr::Val(0), _) => val(0),
        (_, Expr::Val(0)) => val(1),
        (_, Expr::Val(1)) => f,
        _ => Rc::new(Expr::Pow(f, g)),
    }
}

fn ln(f: Rc<Expr>) -> Rc<Expr> {
    match &*f {
        Expr::Val(1) => val(0),
        _ => Rc::new(Expr::Ln(f)),
    }
}

fn deriv(x: &str, e: &Rc<Expr>) -> Rc<Expr> {
    match &**e {
        Expr::Val(_) => val(0),
        Expr::Var(y) => val(if x == *y { 1 } else { 0 }),
        Expr::Add(f, g) => add(deriv(x, f), deriv(x, g)),
        Expr::Mul(f, g) => add(mul(Rc::clone(f), deriv(x, g)), mul(Rc::clone(g), deriv(x, f))),
        Expr::Pow(f, g) => mul(
            pow(Rc::clone(f), Rc::clone(g)),
            add(
                mul(mul(Rc::clone(g), deriv(x, f)), pow(Rc::clone(f), val(-1))),
                mul(ln(Rc::clone(f)), deriv(x, g)),
            ),
        ),
        Expr::Ln(f) => mul(deriv(x, f), pow(Rc::clone(f), val(-1))),
    }
}

fn count(e: &Expr) -> usize {
    match e {
        Expr::Val(_) | Expr::Var(_) => 1,
        Expr::Add(f, g) | Expr::Mul(f, g) | Expr::Pow(f, g) => 1 + count(f) + count(g),
        Expr::Ln(f) => 1 + count(f),
    }
}

fn main() {
    let mut e = Rc::new(Expr::Pow(Rc::new(Expr::Var("x")), Rc::new(Expr::Var("x"))));
    for _ in 0..9 {
        e = deriv("x", &e);
    }
    println!("{}", count(&e));
}
