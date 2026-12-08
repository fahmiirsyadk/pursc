package main

import (
	"bufio"
	"fmt"
	"os"
	"slices"
	"strings"
)

func main() {
	data, err := os.ReadFile("benchmarks/compute/tmp/access.log")
	if err != nil {
		panic(err)
	}
	total := 0
	counts := make(map[string]int, 128)
	for _, line := range strings.Split(string(data), "\n") {
		if line == "" {
			continue
		}
		cols := strings.Split(line, " ")
		if len(cols) >= 3 {
			total++
			counts[cols[1]+" "+cols[2]]++
		}
	}
	keys := make([]string, 0, len(counts))
	for k := range counts {
		keys = append(keys, k)
	}
	slices.Sort(keys)
	w := bufio.NewWriter(os.Stdout)
	fmt.Fprintf(w, "total %d\n", total)
	for _, k := range keys {
		fmt.Fprintf(w, "%s %d\n", k, counts[k])
	}
	w.Flush()
}
