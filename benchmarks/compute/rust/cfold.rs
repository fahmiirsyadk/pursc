enum Expr {
    Var(i32),
    Val(i32),
    Add(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
}

fn mk_expr(n: i32, v: i32) -> Expr {
    if n == 0 {
        return if v == 0 { Expr::Var(1) } else { Expr::Val(v) };
    }
    let b_arg = if v > 0 { v - 1 } else { 0 };
    let a = Box::new(mk_expr(n - 1, v + 1));
    let b = Box::new(mk_expr(n - 1, b_arg));
    if n % 2 == 0 {
        Expr::Add(a, b)
    } else {
        Expr::Mul(a, b)
    }
}

fn const_folding(e: Expr) -> Expr {
    match e {
        Expr::Add(l, r) => match (const_folding(*l), const_folding(*r)) {
            (Expr::Val(a), Expr::Val(b)) => Expr::Val((a + b) % 10007),
            (Expr::Val(a), Expr::Add(lb, x)) => match *lb {
                Expr::Val(b) => Expr::Add(Box::new(Expr::Val((a + b) % 10007)), x),
                other => Expr::Add(Box::new(Expr::Val(a)), Box::new(Expr::Add(Box::new(other), x))),
            },
            (Expr::Add(la, x), Expr::Val(b)) => match *la {
                Expr::Val(a) => Expr::Add(Box::new(Expr::Val((a + b) % 10007)), x),
                other => Expr::Add(Box::new(Expr::Add(Box::new(other), x)), Box::new(Expr::Val(b))),
            },
            (l2, r2) => Expr::Add(Box::new(l2), Box::new(r2)),
        },
        Expr::Mul(l, r) => match (const_folding(*l), const_folding(*r)) {
            (Expr::Val(a), Expr::Val(b)) => Expr::Val((a * b) % 10007),
            (Expr::Val(a), Expr::Mul(lb, x)) => match *lb {
                Expr::Val(b) => Expr::Mul(Box::new(Expr::Val((a * b) % 10007)), x),
                other => Expr::Mul(Box::new(Expr::Val(a)), Box::new(Expr::Mul(Box::new(other), x))),
            },
            (Expr::Mul(la, x), Expr::Val(b)) => match *la {
                Expr::Val(a) => Expr::Mul(Box::new(Expr::Val((a * b) % 10007)), x),
                other => Expr::Mul(Box::new(Expr::Mul(Box::new(other), x)), Box::new(Expr::Val(b))),
            },
            (l2, r2) => Expr::Mul(Box::new(l2), Box::new(r2)),
        },
        other => other,
    }
}

fn eval(e: &Expr) -> i32 {
    match e {
        Expr::Var(x) => *x,
        Expr::Val(v) => *v % 10007,
        Expr::Add(l, r) => (eval(l) + eval(r)) % 10007,
        Expr::Mul(l, r) => (eval(l) * eval(r)) % 10007,
    }
}

fn main() {
    println!("{}", eval(&const_folding(mk_expr(20, 1))));
}
