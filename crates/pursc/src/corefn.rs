//! CoreFn JSON (purs 0.15) -> a small owned AST. Loads a module and everything it imports.
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value as J;
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::Mutex, time::SystemTime};

#[derive(Clone, Debug)]
pub enum Lit { Int(i64), Num(f64), Bool(bool), Str(Vec<u16>), Other(String) }

/// Globals are module-qualified (`Data.Semiring.add`); locals are plain names.
#[derive(Clone, Debug)]
pub enum Ex {
    Lit(Lit),
    Var(String),
    Global(String),
    /// An immediate word made by the compiler (`unit`, bounds).
    Raw(i64),
    App(Box<Ex>, Box<Ex>),
    Abs(String, Box<Ex>),
    Case(Vec<Ex>, Vec<Alt>),
    Let(Vec<(String, Ex, bool)>, Box<Ex>),
    Ctor(String, String, usize),
    Rec(Vec<(String, Ex)>),
    Arr(Vec<Ex>),
    Accessor(String, Box<Ex>),
    Update(Box<Ex>, Vec<(String, Ex)>),
}

#[derive(Clone, Debug)]
pub struct Alt { pub binders: Vec<Binder>, pub body: Body }

#[derive(Clone, Debug)]
pub enum Body { Plain(Ex), Guarded(Vec<(Ex, Ex)>) }

#[derive(Clone, Debug)]
pub enum Binder { Null, Var(String), Lit(Lit), Named(String, Box<Binder>), Ctor(String, Vec<Binder>), Rec(Vec<(String, Binder)>), Arr(Vec<Binder>) }

#[derive(Clone)]
pub struct Module {
    pub name: String,
    pub path: String,
    pub decls: Vec<(String, Ex)>,
    pub foreign: Vec<String>,
    /// Where each top-level declaration starts, as (line, column).
    pub starts: HashMap<String, (u64, u64)>,
}

/// The module at `main` and every module it imports, dependencies first in import order. Imports are read
/// from sibling directories of the output folder (`output/<Module>/corefn.json`), each level of the import
/// graph parsed in parallel.
pub fn load(main: &Path) -> Result<Vec<Module>> {
    let out = main.parent().and_then(Path::parent).ok_or_else(|| anyhow!("{} is not in an output folder", main.display()))?;
    let (mut parsed, mut queued, mut root) = (HashMap::new(), HashSet::new(), None);
    let mut level = vec![main.to_path_buf()];
    while !level.is_empty() {
        for (imports, m) in crate::pkg::par_map(std::mem::take(&mut level), |f| parse_kept(&f))? {
            level.extend(imports.iter().filter(|i| queued.insert((*i).clone())).map(|i| out.join(i).join("corefn.json")));
            let name = root.get_or_insert_with(|| m.name.clone());
            queued.insert(name.clone());
            parsed.insert(m.name.clone(), (imports, m));
        }
    }
    let root = root.ok_or_else(|| anyhow!("empty CoreFn file"))?;
    let mut mods = vec![];
    order(&root, &mut parsed, &mut HashSet::from([root.clone()]), &mut mods);
    Ok(mods)
}

fn order(name: &str, parsed: &mut HashMap<String, (Vec<String>, Module)>, seen: &mut HashSet<String>, mods: &mut Vec<Module>) {
    let Some((imports, m)) = parsed.remove(name) else { return };
    for i in imports {
        if seen.insert(i.clone()) { order(&i, parsed, seen, mods) }
    }
    mods.push(m);
}

/// The modules parsed so far, by file, with the file's modification time and length, once `keep_parsed` is called:
/// `pursc watch` builds the program again after each edit, and most of its modules have not changed.
static KEPT: Mutex<Option<HashMap<PathBuf, (SystemTime, u64, Vec<String>, Module)>>> = Mutex::new(None);

pub fn keep_parsed() {
    KEPT.lock().unwrap().get_or_insert_with(HashMap::new);
}

fn parse_kept(file: &Path) -> Result<(Vec<String>, Module)> {
    let stamp = std::fs::metadata(file).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    {
        let kept = KEPT.lock().unwrap();
        let Some(kept) = kept.as_ref() else { return parse(file) };
        if let (Some((t, n)), Some((kt, kn, imports, m))) = (stamp, kept.get(file)) && t == *kt && n == *kn {
            return Ok((imports.clone(), m.clone()));
        }
    }
    let (imports, m) = parse(file)?;
    if let Some((t, n)) = stamp && let Some(kept) = KEPT.lock().unwrap().as_mut() {
        kept.insert(file.to_path_buf(), (t, n, imports.clone(), m.clone()));
    }
    Ok((imports, m))
}

/// A CoreFn file's imports (without `Prim`) and module.
fn parse(file: &Path) -> Result<(Vec<String>, Module)> {
    let src = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let mut de = serde_json::Deserializer::from_str(&src);
    de.disable_recursion_limit();
    let j: J = de.into_iter().next().ok_or_else(|| anyhow!("empty CoreFn file"))??;
    let imports = arr(&j["imports"])?.iter().map(|i| qual(&i["moduleName"])).filter(|m| m != "Prim" && !m.starts_with("Prim.")).collect();
    let decls = binds(&j["decls"])?.into_iter().map(|(n, e, _)| (n, e)).collect();
    let foreign = arr(&j["foreign"])?.iter().map(s).collect::<Result<_>>()?;
    let starts = starts(&j["decls"])?;
    Ok((imports, Module { name: qual(&j["moduleName"]), path: source_path(s(&j["modulePath"])?, file.ancestors().nth(3)), decls, foreign, starts }))
}

fn qual(j: &J) -> String {
    j.as_array().map(|a| a.iter().filter_map(J::as_str).collect::<Vec<_>>().join(".")).unwrap_or_default()
}

fn s(j: &J) -> Result<String> {
    j.as_str().map(String::from).ok_or_else(|| anyhow!("expected string, got {j}"))
}

/// The code units of a string literal: a JSON string, or an array of units when it holds a lone surrogate.
fn units(j: &J) -> Result<Vec<u16>> {
    match j {
        J::String(x) => Ok(x.encode_utf16().collect()),
        J::Array(a) => a.iter().map(|u| u.as_u64().map(|n| n as u16).ok_or_else(|| anyhow!("expected code unit, got {u}"))).collect(),
        _ => Err(anyhow!("expected string, got {j}")),
    }
}

fn arr(j: &J) -> Result<&Vec<J>> {
    j.as_array().ok_or_else(|| anyhow!("expected array, got {j}"))
}

/// `(label, value)` pairs of a record literal, update, or pattern.
fn fields<T>(j: &J, f: impl Fn(&J) -> Result<T>) -> Result<Vec<(String, T)>> {
    arr(j)?.iter().map(|p| Ok((s(&p[0])?, f(&p[1])?))).collect()
}

/// Let and top-level bindings as (name, expression, recursive).
fn binds(j: &J) -> Result<Vec<(String, Ex, bool)>> {
    let mut out = vec![];
    for d in arr(j)? {
        if d["bindType"] == "Rec" {
            for b in arr(&d["binds"])? { out.push((s(&b["identifier"])?, expr(&b["expression"])?, true)) }
        } else {
            out.push((s(&d["identifier"])?, expr(&d["expression"])?, false));
        }
    }
    Ok(out)
}

/// A module's source path as traces print it, without the build machine's directories: relative to `project` (the
/// directory of `output/<Module>/corefn.json`), and a package in the cache (`<home>/pkg/<name>-<version>/src/...`)
/// from its `<name>-<version>` on.
fn source_path(path: String, project: Option<&Path>) -> String {
    if let Some(rel) = project.and_then(|p| Path::new(&path).strip_prefix(p).ok()) { return rel.to_string_lossy().into_owned() }
    match path.rsplit_once("/pkg/") {
        Some((_, rest)) if path.starts_with('/') => rest.to_string(),
        _ => path,
    }
}

/// The (line, column) where each top-level binding starts, the bindings of recursive groups included.
fn starts(j: &J) -> Result<HashMap<String, (u64, u64)>> {
    let mut out = HashMap::new();
    for d in arr(j)? {
        let group = if d["bindType"] == "Rec" { arr(&d["binds"])?.as_slice() } else { std::slice::from_ref(d) };
        for b in group {
            let start = &b["annotation"]["sourceSpan"]["start"];
            if let (Some(line), Some(col)) = (start[0].as_u64(), start[1].as_u64()) {
                out.insert(s(&b["identifier"])?, (line, col));
            }
        }
    }
    Ok(out)
}

fn lit(j: &J) -> Result<Lit> {
    Ok(match j["literalType"].as_str() {
        Some("IntLiteral") => Lit::Int(j["value"].as_i64().ok_or_else(|| anyhow!("int"))?),
        Some("NumberLiteral") => Lit::Num(j["value"].as_f64().ok_or_else(|| anyhow!("number"))?),
        Some("BooleanLiteral") => Lit::Bool(j["value"].as_bool().ok_or_else(|| anyhow!("bool"))?),
        Some("StringLiteral") => Lit::Str(units(&j["value"])?),
        Some("CharLiteral") => Lit::Int(*units(&j["value"])?.first().ok_or_else(|| anyhow!("empty char literal"))? as i64),
        t => Lit::Other(t.unwrap_or_default().trim_end_matches("Literal").to_string()),
    })
}

fn expr(j: &J) -> Result<Ex> {
    let b = |k: &str| expr(&j[k]).map(Box::new);
    Ok(match j["type"].as_str().unwrap_or_default() {
        "Literal" if j["value"]["literalType"] == "ObjectLiteral" => Ex::Rec(fields(&j["value"]["value"], expr)?),
        "Literal" if j["value"]["literalType"] == "ArrayLiteral" => Ex::Arr(arr(&j["value"]["value"])?.iter().map(expr).collect::<Result<_>>()?),
        "Literal" => Ex::Lit(lit(&j["value"])?),
        "Var" => match j["value"].get("moduleName") {
            Some(m) => Ex::Global(format!("{}.{}", qual(m), s(&j["value"]["identifier"])?)),
            None => Ex::Var(s(&j["value"]["identifier"])?),
        },
        "App" if j["abstraction"]["annotation"]["meta"]["metaType"] == "IsNewtype" => expr(&j["argument"])?,
        "App" => Ex::App(b("abstraction")?, b("argument")?),
        "Abs" => Ex::Abs(s(&j["argument"])?, b("body")?),
        "Let" => Ex::Let(binds(&j["binds"])?, b("expression")?),
        "Accessor" => Ex::Accessor(s(&j["fieldName"])?, b("expression")?),
        "ObjectUpdate" => Ex::Update(b("expression")?, fields(&j["updates"], expr)?),
        "Constructor" => Ex::Ctor(s(&j["typeName"])?, s(&j["constructorName"])?, arr(&j["fieldNames"])?.len()),
        "Case" => Ex::Case(
            arr(&j["caseExpressions"])?.iter().map(expr).collect::<Result<_>>()?,
            arr(&j["caseAlternatives"])?.iter().map(alt).collect::<Result<_>>()?,
        ),
        t => bail!("unsupported expression type {t:?}"),
    })
}

fn alt(j: &J) -> Result<Alt> {
    let binders = arr(&j["binders"])?.iter().map(binder).collect::<Result<_>>()?;
    let body = if j["isGuarded"].as_bool() == Some(true) {
        Body::Guarded(arr(&j["expressions"])?.iter().map(|g| Ok((expr(&g["guard"])?, expr(&g["expression"])?))).collect::<Result<_>>()?)
    } else {
        Body::Plain(expr(&j["expression"])?)
    };
    Ok(Alt { binders, body })
}

fn binder(j: &J) -> Result<Binder> {
    Ok(match j["binderType"].as_str().unwrap_or_default() {
        "NullBinder" => Binder::Null,
        "VarBinder" => Binder::Var(s(&j["identifier"])?),
        "LiteralBinder" if j["literal"]["literalType"] == "ObjectLiteral" => Binder::Rec(fields(&j["literal"]["value"], binder)?),
        "LiteralBinder" if j["literal"]["literalType"] == "ArrayLiteral" => Binder::Arr(arr(&j["literal"]["value"])?.iter().map(binder).collect::<Result<_>>()?),
        "LiteralBinder" => Binder::Lit(lit(&j["literal"])?),
        "NamedBinder" => Binder::Named(s(&j["identifier"])?, Box::new(binder(&j["binder"])?)),
        "ConstructorBinder" if j["annotation"]["meta"]["metaType"] == "IsNewtype" => binder(&j["binders"][0])?,
        "ConstructorBinder" => {
            let c = &j["constructorName"];
            Binder::Ctor(format!("{}.{}", qual(&c["moduleName"]), s(&c["identifier"])?), arr(&j["binders"])?.iter().map(binder).collect::<Result<_>>()?)
        }
        t => bail!("unsupported binder {t:?}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_paths_leave_out_the_build_machine() {
        let project = Some(Path::new("/work/app"));
        assert_eq!(source_path("src/Main.purs".into(), project), "src/Main.purs");
        assert_eq!(source_path("/work/app/src/Main.purs".into(), project), "src/Main.purs");
        assert_eq!(source_path("/home/u/.cache/pursc/pkg/prelude-6.0.1/src/Data/Ord.purs".into(), project), "prelude-6.0.1/src/Data/Ord.purs");
        assert_eq!(source_path("../lib/pkg/src/A.purs".into(), project), "../lib/pkg/src/A.purs");
    }

    #[test]
    fn starts_of_plain_and_recursive_binds() {
        let decls = serde_json::json!([
            { "bindType": "NonRec", "identifier": "foo", "annotation": { "sourceSpan": { "start": [3, 1], "end": [3, 11] } } },
            { "bindType": "Rec", "binds": [
                { "identifier": "even", "annotation": { "sourceSpan": { "start": [6, 1], "end": [9, 1] } } },
                { "identifier": "odd", "annotation": { "sourceSpan": { "start": [10, 1], "end": [12, 1] } } },
            ] },
            { "bindType": "NonRec", "identifier": "generated" },
        ]);
        let starts = starts(&decls).unwrap();
        assert_eq!(starts.len(), 3);
        assert_eq!(starts["foo"], (3, 1));
        assert_eq!(starts["even"], (6, 1));
        assert_eq!(starts["odd"], (10, 1));
    }
}
