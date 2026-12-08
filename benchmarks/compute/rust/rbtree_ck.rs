use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Color {
    R,
    B,
}

enum Tree {
    E,
    T(Color, Rc<Tree>, i32, Rc<Tree>),
}

fn node(c: Color, l: Rc<Tree>, v: i32, r: Rc<Tree>) -> Rc<Tree> {
    Rc::new(Tree::T(c, l, v, r))
}

fn balance(color: Color, a: Rc<Tree>, x: i32, b: Rc<Tree>) -> Rc<Tree> {
    if color == Color::B {
        if let Tree::T(Color::R, al, av, ar) = &*a {
            if let Tree::T(Color::R, all, alv, alr) = &**al {
                return node(Color::R, node(Color::B, Rc::clone(all), *alv, Rc::clone(alr)), *av, node(Color::B, Rc::clone(ar), x, b));
            }
            if let Tree::T(Color::R, arl, arv, arr) = &**ar {
                return node(Color::R, node(Color::B, Rc::clone(al), *av, Rc::clone(arl)), *arv, node(Color::B, Rc::clone(arr), x, b));
            }
        }
        if let Tree::T(Color::R, bl, bv, br) = &*b {
            if let Tree::T(Color::R, bll, blv, blr) = &**bl {
                return node(Color::R, node(Color::B, a, x, Rc::clone(bll)), *blv, node(Color::B, Rc::clone(blr), *bv, Rc::clone(br)));
            }
            if let Tree::T(Color::R, brl, brv, brr) = &**br {
                return node(Color::R, node(Color::B, a, x, Rc::clone(bl)), *bv, node(Color::B, Rc::clone(brl), *brv, Rc::clone(brr)));
            }
        }
    }
    node(color, a, x, b)
}

fn ins(x: i32, t: &Rc<Tree>) -> Rc<Tree> {
    match &**t {
        Tree::E => node(Color::R, Rc::clone(t), x, Rc::clone(t)),
        Tree::T(color, a, y, b) => {
            if x < *y {
                balance(*color, ins(x, a), *y, Rc::clone(b))
            } else if x > *y {
                balance(*color, Rc::clone(a), *y, ins(x, b))
            } else {
                Rc::clone(t)
            }
        }
    }
}

fn insert(x: i32, s: &Rc<Tree>) -> Rc<Tree> {
    let t = ins(x, s);
    match &*t {
        Tree::T(_, a, y, b) => node(Color::B, Rc::clone(a), *y, Rc::clone(b)),
        Tree::E => Rc::clone(&t),
    }
}

fn count(t: &Tree) -> i32 {
    match t {
        Tree::E => 0,
        Tree::T(_, a, _, b) => 1 + count(a) + count(b),
    }
}

fn root_val(t: &Tree) -> i32 {
    match t {
        Tree::E => 0,
        Tree::T(_, _, v, _) => *v,
    }
}

fn main() {
    let mut acc = Rc::new(Tree::E);
    let mut saved = Vec::with_capacity(1000);
    for n in (1..=500_000).rev() {
        acc = insert(n, &acc);
        if n % 500 == 0 {
            saved.push(Rc::clone(&acc));
        }
    }
    let sum: i32 = saved.iter().map(|t| root_val(t)).sum();
    println!("{}", count(&acc) + sum);
}
