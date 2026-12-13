//! The reuse report (`--reuse-report`): for each declaration, which matched cells die and become the memory of a
//! new cell (Perceus reuse, the basis of functional-but-in-place code), which are freed because nothing of their
//! size is built after them, and which cells always take fresh memory. It reads the IR after reference counting,
//! so it shows what the generated code does. A reuse is in place only when the cell is unique at run time; a
//! `--checked` build counts the reuses that happen (`PURSC_STATS=1`, `reused=`).
use crate::ir::*;
use crate::rc::Rc;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

#[derive(Default)]
struct Decl {
    /// Dying matched cells made into new cells: (from, to, fields written, fields).
    reused: Vec<(String, String, usize, usize)>,
    /// Dying matched cells freed: (name, field count).
    freed: Vec<(String, u16)>,
    /// Cells built in fresh memory, by name.
    fresh: BTreeMap<String, usize>,
}

impl Decl {
    fn is_empty(&self) -> bool { self.reused.is_empty() && self.freed.is_empty() && self.fresh.is_empty() }
}

struct Walk<'a> {
    names: &'a Names,
    /// The constructors the declaration's source names.
    used: Option<&'a std::collections::BTreeSet<String>>,
    rc: &'a Rc,
    /// A reuse token's cell: (variable, tag, field count).
    tokens: HashMap<V, (V, u16, u16)>,
    decl: Decl,
}

impl Walk<'_> {
    fn cell(&self, x: V, tag: u16, nf: u16) -> String {
        match self.names.cells.get(&(x, tag)) {
            Some(n) => n.clone(),
            None => self.shape(tag, nf),
        }
    }

    fn shape(&self, tag: u16, nf: u16) -> String {
        match tag {
            REC => "record".into(),
            ARR => "array".into(),
            _ => {
                let all = self.names.shapes.get(&(tag, nf));
                let mine: Vec<&String> = all.into_iter().flatten().filter(|n| self.used.is_some_and(|u| u.contains(*n))).collect();
                let ns: Vec<&String> = if mine.is_empty() { all.into_iter().flatten().collect() } else { mine };
                match ns.len() {
                    1..=2 => ns.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(" or "),
                    _ => format!("{nf}-field cell"),
                }
            }
        }
    }

    fn walk(&mut self, t: &T, cells: &HashMap<V, (u16, u16)>) {
        match t {
            T::Let(v, r, b) => {
                self.rhs(*v, r, cells);
                self.walk(b, cells);
            }
            T::Tail(r) => self.rhs(V::MAX, r, cells),
            T::IsCtor(x, tag, nf, _, a, b) => {
                let mut inner = cells.clone();
                if *nf > 0 { inner.insert(*x, (*tag, *nf)); }
                self.walk(a, &inner);
                self.walk(b, cells);
            }
            T::Cell(x, tag, nf, b) => {
                let mut inner = cells.clone();
                if *nf > 0 { inner.insert(*x, (*tag, *nf)); }
                self.walk(b, &inner);
            }
            T::Dup(_, b) | T::Drop(_, b) | T::Let2(_, _, _, _, b) => self.walk(b, cells),
            T::If(_, a, b) | T::Join(_, a, b) => { self.walk(a, cells); self.walk(b, cells); }
            T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
        }
    }

    fn rhs(&mut self, v: V, r: &Rhs, cells: &HashMap<V, (u16, u16)>) {
        match r {
            Rhs::Block(t) => self.walk(t, cells),
            Rhs::DropSpec { x, nf, reuse, .. } => {
                let tag = cells.get(x).map(|c| c.0).or_else(|| self.rc.tok_origin.get(&v).map(|o| o.1)).unwrap_or(u16::MAX);
                if *reuse {
                    self.tokens.insert(v, (*x, tag, *nf));
                } else {
                    let name = self.cell(*x, tag, *nf);
                    self.decl.freed.push((name, *nf));
                }
            }
            Rhs::AllocAt(tok, tag, a) => {
                let Some(&(x, orig_tag, nf)) = self.tokens.get(tok) else { return };
                let from = self.cell(x, orig_tag, nf);
                let to = self.shape(*tag, a.len() as u16);
                let to = if to == "record" || to == "array" || !to.contains(" or ") { to } else if to.split(" or ").any(|n| n == from) { from.clone() } else { to };
                let n = a.len() as u16;
                let written = (0..a.len())
                    .filter(|&i| {
                        let i = i as u16;
                        !(self.rc.field_kind(orig_tag, n, i) == self.rc.field_kind(*tag, n, i) && self.rc.field_src.get(&a[i as usize]) == Some(&(x, i)))
                    })
                    .count();
                self.decl.reused.push((from, to, written, a.len()));
            }
            Rhs::Alloc(tag, a) if !a.is_empty() => {
                *self.decl.fresh.entry(self.shape(*tag, a.len() as u16)).or_default() += 1;
            }
            _ => {}
        }
    }
}

/// A declaration's key and source, `Module.name (path:line:col)`, split.
fn split(origin: &str) -> (&str, &str) {
    match origin.split_once(" (") {
        Some((k, rest)) => (k, rest.trim_end_matches(')')),
        None => (origin, ""),
    }
}

/// The source position, for sorting: (path, line, column).
fn position(src: &str) -> (String, usize, usize) {
    let mut it = src.rsplitn(3, ':');
    let col = it.next().and_then(|c| c.parse().ok()).unwrap_or(0);
    let line = it.next().and_then(|l| l.parse().ok()).unwrap_or(0);
    (it.next().unwrap_or("").to_string(), line, col)
}

/// Whether a source is the project's own: a package in the cache reads `<name>-<version>/src/...` (see
/// `corefn::source_path`), and a path outside the project stays absolute.
fn own(src: &str) -> bool {
    let first = src.split('/').next().unwrap_or("");
    let package = first.rsplit_once('-').is_some_and(|(name, v)| !name.is_empty() && v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '+'));
    !src.is_empty() && !src.starts_with('/') && !package
}

pub fn report(prog: &Program, rc: &Rc, module: &str) -> String {
    let mut decls: BTreeMap<String, Decl> = BTreeMap::new();
    for (i, origin) in prog.frames() {
        let mut w = Walk { names: &prog.names, used: prog.names.decls.get(origin), rc, tokens: HashMap::new(), decl: Decl::default() };
        w.walk(&prog.funcs[i].body, &HashMap::new());
        let d = decls.entry(origin.to_string()).or_default();
        d.reused.extend(w.decl.reused);
        d.freed.extend(w.decl.freed);
        for (k, n) in w.decl.fresh { *d.fresh.entry(k).or_default() += n }
    }
    let mut mine: Vec<(&String, &Decl)> = decls.iter().filter(|(o, d)| own(split(o).1) && !d.is_empty()).collect();
    mine.sort_by_key(|(o, _)| position(split(o).1));
    let total = |ds: &mut dyn Iterator<Item = &Decl>| ds.fold((0, 0, 0), |(r, f, a), d| (r + d.reused.len(), f + d.freed.len(), a + d.fresh.values().sum::<usize>()));
    let (r, f, a) = total(&mut mine.iter().map(|(_, d)| *d));
    let (pr, pf, pa) = total(&mut decls.iter().filter(|(o, _)| !own(split(o).1)).map(|(_, d)| d));
    let mut out = String::new();
    let _ = writeln!(out, "Reuse report for {module}");
    let _ = writeln!(out);
    let _ = writeln!(out, "Your code: {r} cells reused in place, {f} freed after a match, {a} built in fresh memory.");
    let _ = writeln!(out, "Packages: {pr} reused, {pf} freed, {pa} fresh (not listed).");
    let _ = writeln!(out, "A reuse happens at run time only when the matched cell is not shared; a --checked build with PURSC_STATS=1 counts them.");
    for (o, d) in mine {
        let (k, src) = split(o);
        let _ = writeln!(out);
        let _ = writeln!(out, "{k}  {src}");
        let mut reused: BTreeMap<(&str, &str, usize), Vec<usize>> = BTreeMap::new();
        for (from, to, written, n) in &d.reused { reused.entry((from, to, *n)).or_default().push(*written) }
        for ((from, to, n), ws) in reused {
            let all = ws.iter().filter(|w| **w == n).count();
            let writes = |w: usize| match (w, n) {
                (1, 1) => "its field".to_string(),
                (0, 1) => "no field".to_string(),
                (w, n) if w == n => format!("all {n} fields"),
                (w, n) => format!("{w} of {n} fields"),
            };
            let fields = if ws.len() == 1 {
                format!("writes {}", writes(ws[0]))
            } else if ws.iter().all(|w| *w == ws[0]) {
                format!("each writes {}", writes(ws[0]))
            } else {
                format!("{all} write all {n} fields, {} write fewer", ws.len() - all)
            };
            let times = if ws.len() == 1 { String::new() } else { format!(" ×{}", ws.len()) };
            let _ = writeln!(out, "  reuses  {from} as {to}{times} ({fields})");
        }
        let mut freed: BTreeMap<(&str, u16), usize> = BTreeMap::new();
        for (name, nf) in &d.freed { *freed.entry((name, *nf)).or_default() += 1 }
        for ((name, nf), k) in freed {
            let times = if k == 1 { String::new() } else { format!(" ×{k}") };
            let _ = writeln!(out, "  frees   {name}{times}: no {nf}-field cell is built after it");
        }
        if !d.fresh.is_empty() {
            let list: Vec<String> = d.fresh.iter().map(|(k, n)| if *n == 1 { k.clone() } else { format!("{k} ×{n}") }).collect();
            let _ = writeln!(out, "  fresh   {}", list.join(", "));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prog(funcs: Vec<Func>, origins: &[(&str, &str)], names: Names) -> Program {
        let origins = origins.iter().map(|(f, o)| (f.to_string(), o.to_string())).collect();
        Program { funcs, statics: vec![], ncafs: 0, nvars: 40, missing: Default::default(), user_exts: vec![], user_libs: vec![], box_label: None, origins, names, entry2: Default::default() }
    }

    fn report_of(p: Program) -> String {
        let repr = crate::repr::analyze(&p);
        let mut rc = Rc::new(p.nvars, repr, &p.funcs);
        let p = Program { funcs: p.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect(), ..p };
        report(&p, &rc, "M")
    }

    #[test]
    fn names_reused_freed_and_fresh_cells() {
        // keep (Cons x xs) = Cons x (keep xs); keep Nil = Nil
        let keep = T::IsCtor(1, 1, 2, true,
            bx(T::Let(2, Rhs::Field(1, 0, Some((1, 2))), bx(T::Let(3, Rhs::Field(1, 1, Some((1, 2))),
                bx(T::Let(4, Rhs::Call(0, vec![3]), bx(T::Tail(Rhs::Alloc(1, vec![2, 4]))))))))),
            bx(T::Tail(Rhs::Imm(imm(0)))));
        // first (Cons x _) = Just x; first other = other, which owns the list, so the Cons dies where Just, with
        // 1 field, is built: it is freed.
        let head = T::IsCtor(10, 1, 2, true,
            bx(T::Let(11, Rhs::Field(10, 0, Some((1, 2))), bx(T::Tail(Rhs::Alloc(1, vec![11]))))),
            bx(T::Ret(10)));
        let funcs = vec![
            Func { name: "keep".into(), params: vec![1], body: keep, closure: false, ret2: false },
            Func { name: "head".into(), params: vec![10], body: head, closure: false, ret2: false },
        ];
        let mut names = Names::default();
        names.cells.insert((1, 1), "Cons".into());
        names.cells.insert((10, 1), "Cons".into());
        names.shapes.entry((1, 2)).or_default().insert("Cons".into());
        names.shapes.entry((1, 1)).or_default().insert("Just".into());
        let out = report_of(prog(funcs, &[("keep", "M.keep (src/M.purs:3:1)"), ("head", "M.head (src/M.purs:7:1)")], names));
        assert!(out.contains("Your code: 1 cells reused in place, 1 freed after a match, 1 built in fresh memory."), "{out}");
        assert!(out.contains("M.keep  src/M.purs:3:1\n  reuses  Cons as Cons (writes 1 of 2 fields)\n"), "{out}");
        assert!(out.contains("M.head  src/M.purs:7:1\n  frees   Cons: no 2-field cell is built after it\n  fresh   Just\n"), "{out}");
        assert!(out.find("M.keep").unwrap() < out.find("M.head").unwrap(), "declarations in source order: {out}");
    }

    #[test]
    fn packages_are_counted_not_listed() {
        let body = T::Let(2, Rhs::Alloc(REC, vec![1, 1]), bx(T::Ret(2)));
        let funcs = vec![Func { name: "pair".into(), params: vec![1], body, closure: false, ret2: false }];
        let out = report_of(prog(funcs, &[("pair", "Data.Pair.pair (pairs-1.0.0/src/Data/Pair.purs:4:1)")], Names::default()));
        assert!(out.contains("Packages: 0 reused, 0 freed, 1 fresh (not listed)."), "{out}");
        assert!(!out.contains("Data.Pair.pair"), "{out}");
        assert!(own("src/Main.purs:3:1") && own("../lib/pkg/src/A.purs:1:1") && own("test/Main.purs:1:1"));
        assert!(!own("prelude-6.0.1/src/Data/Ord.purs:9:1") && !own("/elsewhere/A.purs:1:1") && !own(""));
        assert!(!own("pursc-http-0.1.4+6397a9a2fb2c/src/Pursc/HTTP/Path.purs:130:1"));
    }
}
