package main

import (
	"fmt"
	"net/http"
	"os"
	"runtime"
	"strconv"
)

type Tree struct {
	l *Tree
	v int
	r *Tree
}

func ins(x int, t *Tree) *Tree {
	if t == nil {
		return &Tree{nil, x, nil}
	}
	if x < t.v {
		return &Tree{ins(x, t.l), t.v, t.r}
	}
	if x > t.v {
		return &Tree{t.l, t.v, ins(x, t.r)}
	}
	return t
}

func size(t *Tree) int {
	if t == nil {
		return 0
	}
	return 1 + size(t.l) + size(t.r)
}

func workBody() string {
	var acc *Tree
	for n := 2000; n > 0; n-- {
		acc = ins((n*7919)%10007, acc)
	}
	return "{\"size\":" + strconv.Itoa(size(acc)) + "}"
}

func main() {
	if p := os.Getenv("GOMAXPROCS"); p == "" {
		runtime.GOMAXPROCS(4)
	}
	mux := http.NewServeMux()
	mux.HandleFunc("/", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/plain")
		if r.URL.Path == "/work" {
			fmt.Fprint(w, workBody())
		} else {
			fmt.Fprint(w, "Hello, World!")
		}
	})
	if err := http.ListenAndServe("127.0.0.1:8080", mux); err != nil {
		panic(err)
	}
}
