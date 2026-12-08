package main

import "fmt"

const (
	kVal = iota
	kVar
	kAdd
	kMul
	kPow
	kLn
)

type Expr struct {
	kind int
	val  int
	name string
	l, r *Expr
}

func val(n int) *Expr   { return &Expr{kind: kVal, val: n} }
func varE(s string) *Expr { return &Expr{kind: kVar, name: s} }

func add(f, g *Expr) *Expr {
	if f.kind == kVal && f.val == 0 {
		return g
	}
	if g.kind == kVal && g.val == 0 {
		return f
	}
	if f.kind == kVal && g.kind == kVal {
		return val(f.val + g.val)
	}
	return &Expr{kind: kAdd, l: f, r: g}
}

func mul(f, g *Expr) *Expr {
	if (f.kind == kVal && f.val == 0) || (g.kind == kVal && g.val == 0) {
		return val(0)
	}
	if f.kind == kVal && f.val == 1 {
		return g
	}
	if g.kind == kVal && g.val == 1 {
		return f
	}
	if f.kind == kVal && g.kind == kVal {
		return val(f.val * g.val)
	}
	return &Expr{kind: kMul, l: f, r: g}
}

func pow(f, g *Expr) *Expr {
	if f.kind == kVal && f.val == 0 {
		return val(0)
	}
	if g.kind == kVal && g.val == 0 {
		return val(1)
	}
	if g.kind == kVal && g.val == 1 {
		return f
	}
	return &Expr{kind: kPow, l: f, r: g}
}

func ln(f *Expr) *Expr {
	if f.kind == kVal && f.val == 1 {
		return val(0)
	}
	return &Expr{kind: kLn, l: f}
}

func deriv(x string, e *Expr) *Expr {
	switch e.kind {
	case kVal:
		return val(0)
	case kVar:
		if x == e.name {
			return val(1)
		}
		return val(0)
	case kAdd:
		return add(deriv(x, e.l), deriv(x, e.r))
	case kMul:
		return add(mul(e.l, deriv(x, e.r)), mul(e.r, deriv(x, e.l)))
	case kPow:
		return mul(
			pow(e.l, e.r),
			add(
				mul(mul(e.r, deriv(x, e.l)), pow(e.l, val(-1))),
				mul(ln(e.l), deriv(x, e.r)),
			),
		)
	case kLn:
		return mul(deriv(x, e.l), pow(e.l, val(-1)))
	}
	panic("unreachable")
}

func count(e *Expr) int {
	switch e.kind {
	case kVal, kVar:
		return 1
	case kLn:
		return 1 + count(e.l)
	default:
		return 1 + count(e.l) + count(e.r)
	}
}

func main() {
	e := &Expr{kind: kPow, l: varE("x"), r: varE("x")}
	for i := 0; i < 9; i++ {
		e = deriv("x", e)
	}
	fmt.Println(count(e))
}
