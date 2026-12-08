package main

import "fmt"

const (
	red   = false
	black = true
)

type Tree struct {
	color bool
	left  *Tree
	val   int
	right *Tree
}

type List struct {
	head *Tree
	tail *List
}

func balance(color bool, a *Tree, x int, b *Tree) *Tree {
	if color == black {
		if a != nil && a.color == red {
			if a.left != nil && a.left.color == red {
				return &Tree{red, &Tree{black, a.left.left, a.left.val, a.left.right}, a.val, &Tree{black, a.right, x, b}}
			}
			if a.right != nil && a.right.color == red {
				return &Tree{red, &Tree{black, a.left, a.val, a.right.left}, a.right.val, &Tree{black, a.right.right, x, b}}
			}
		}
		if b != nil && b.color == red {
			if b.left != nil && b.left.color == red {
				return &Tree{red, &Tree{black, a, x, b.left.left}, b.left.val, &Tree{black, b.left.right, b.val, b.right}}
			}
			if b.right != nil && b.right.color == red {
				return &Tree{red, &Tree{black, a, x, b.left}, b.val, &Tree{black, b.right.left, b.right.val, b.right.right}}
			}
		}
	}
	return &Tree{color, a, x, b}
}

func ins(x int, t *Tree) *Tree {
	if t == nil {
		return &Tree{red, nil, x, nil}
	}
	if x < t.val {
		return balance(t.color, ins(x, t.left), t.val, t.right)
	}
	if x > t.val {
		return balance(t.color, t.left, t.val, ins(x, t.right))
	}
	return &Tree{t.color, t.left, t.val, t.right}
}

func insert(x int, s *Tree) *Tree {
	t := ins(x, s)
	if t == nil {
		return nil
	}
	return &Tree{black, t.left, t.val, t.right}
}

func count(t *Tree) int {
	if t == nil {
		return 0
	}
	return 1 + count(t.left) + count(t.right)
}

func sumRoots(l *List) int {
	acc := 0
	for l != nil {
		if l.head != nil {
			acc += l.head.val
		}
		l = l.tail
	}
	return acc
}

func main() {
	var acc *Tree
	var saved *List
	for n := 500000; n > 0; n-- {
		acc = insert(n, acc)
		if n%500 == 0 {
			saved = &List{acc, saved}
		}
	}
	fmt.Println(count(acc) + sumRoots(saved))
}
