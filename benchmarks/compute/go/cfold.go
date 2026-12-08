package main

import "fmt"

const (
	kVar = iota
	kVal
	kAdd
	kMul
)

type Expr struct {
	kind int
	val  int
	l, r *Expr
}

func mkExpr(n, v int) *Expr {
	if n == 0 {
		if v == 0 {
			return &Expr{kind: kVar, val: 1}
		}
		return &Expr{kind: kVal, val: v}
	}
	bArg := 0
	if v > 0 {
		bArg = v - 1
	}
	a := mkExpr(n-1, v+1)
	b := mkExpr(n-1, bArg)
	if n%2 == 0 {
		return &Expr{kind: kAdd, l: a, r: b}
	}
	return &Expr{kind: kMul, l: a, r: b}
}

func constFolding(e *Expr) *Expr {
	switch e.kind {
	case kAdd:
		l, r := constFolding(e.l), constFolding(e.r)
		if l.kind == kVal && r.kind == kVal {
			return &Expr{kind: kVal, val: (l.val + r.val) % 10007}
		}
		if l.kind == kVal && r.kind == kAdd && r.l.kind == kVal {
			return &Expr{kind: kAdd, l: &Expr{kind: kVal, val: (l.val + r.l.val) % 10007}, r: r.r}
		}
		if l.kind == kAdd && l.l.kind == kVal && r.kind == kVal {
			return &Expr{kind: kAdd, l: &Expr{kind: kVal, val: (l.l.val + r.val) % 10007}, r: l.r}
		}
		return &Expr{kind: kAdd, l: l, r: r}
	case kMul:
		l, r := constFolding(e.l), constFolding(e.r)
		if l.kind == kVal && r.kind == kVal {
			return &Expr{kind: kVal, val: (l.val * r.val) % 10007}
		}
		if l.kind == kVal && r.kind == kMul && r.l.kind == kVal {
			return &Expr{kind: kMul, l: &Expr{kind: kVal, val: (l.val * r.l.val) % 10007}, r: r.r}
		}
		if l.kind == kMul && l.l.kind == kVal && r.kind == kVal {
			return &Expr{kind: kMul, l: &Expr{kind: kVal, val: (l.l.val * r.val) % 10007}, r: l.r}
		}
		return &Expr{kind: kMul, l: l, r: r}
	default:
		return e
	}
}

func eval(e *Expr) int {
	switch e.kind {
	case kVar:
		return e.val
	case kVal:
		return e.val % 10007
	case kAdd:
		return (eval(e.l) + eval(e.r)) % 10007
	case kMul:
		return (eval(e.l) * eval(e.r)) % 10007
	}
	panic("unreachable")
}

func main() {
	fmt.Println(eval(constFolding(mkExpr(20, 1))))
}
