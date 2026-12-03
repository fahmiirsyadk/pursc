//! CoreFn JSON (purs 0.15) -> a small owned AST.
use anyhow::{anyhow, bail, Result};
use serde_json::Value as J;

#[derive(Clone, Debug)]
pub enum Lit { Int(i64), Bool(bool), Str(String) }

#[derive(Clone, Debug)]
pub enum Ex {
    Lit(Lit),
    Var(Option<String>, String),
    App(Box<Ex>, Box<Ex>),
    Abs(String, Box<Ex>),
    Case(Vec<Ex>, Vec<Alt>),
    Let(Vec<(String, Ex, bool)>, Box<Ex>),
    Ctor(String, String, usize),
    Rec(Vec<(String, Ex)>),
    Accessor(String, Box<Ex>),
    Update(Box<Ex>, Vec<(String, Ex)>),
}

#[derive(Clone, Debug)]
pub struct Alt { pub binders: Vec<Binder>, pub body: Body }

#[derive(Clone, Debug)]
pub enum Body { Plain(Ex), Guarded(Vec<(Ex, Ex)>) }

#[derive(Clone, Debug)]
pub enum Binder { Null, Var(String), Lit(Lit), Named(String, Box<Binder>), Ctor(String, Vec<Binder>), Rec(Vec<(String, Binder)>) }

pub struct Module { pub name: String, pub decls: Vec<(String, Ex)> }

pub fn parse(src: &str) -> Result<Module> {
    let mut de = serde_json::Deserializer::from_str(src);
    de.disable_recursion_limit();
    let j: J = de.into_iter().next().ok_or_else(|| anyhow!("empty CoreFn file"))??;
    let decls = binds(&j["decls"])?.into_iter().map(|(n, e, _)| (n, e)).collect();
    Ok(Module { name: qual(&j["moduleName"]), decls })
}

fn qual(j: &J) -> String {
    j.as_array().map(|a| a.iter().filter_map(J::as_str).collect::<Vec<_>>().join(".")).unwrap_or_default()
}

fn s(j: &J) -> Result<String> {
    j.as_str().map(String::from).ok_or_else(|| anyhow!("expected string, got {j}"))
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

fn lit(j: &J) -> Result<Lit> {
    Ok(match j["literalType"].as_str() {
        Some("IntLiteral") => Lit::Int(j["value"].as_i64().ok_or_else(|| anyhow!("int"))?),
        Some("BooleanLiteral") => Lit::Bool(j["value"].as_bool().ok_or_else(|| anyhow!("bool"))?),
        Some("StringLiteral") => Lit::Str(s(&j["value"])?),
        t => bail!("unsupported literal {t:?}"),
    })
}

fn expr(j: &J) -> Result<Ex> {
    let b = |k: &str| expr(&j[k]).map(Box::new);
    Ok(match j["type"].as_str().unwrap_or_default() {
        "Literal" if j["value"]["literalType"] == "ObjectLiteral" => Ex::Rec(fields(&j["value"]["value"], expr)?),
        "Literal" => Ex::Lit(lit(&j["value"])?),
        "Var" => Ex::Var(j["value"].get("moduleName").map(qual), s(&j["value"]["identifier"])?),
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
        "LiteralBinder" => Binder::Lit(lit(&j["literal"])?),
        "NamedBinder" => Binder::Named(s(&j["identifier"])?, Box::new(binder(&j["binder"])?)),
        "ConstructorBinder" if j["annotation"]["meta"]["metaType"] == "IsNewtype" => binder(&j["binders"][0])?,
        "ConstructorBinder" => Binder::Ctor(
            s(&j["constructorName"]["identifier"])?,
            arr(&j["binders"])?.iter().map(binder).collect::<Result<_>>()?,
        ),
        t => bail!("unsupported binder {t:?}"),
    })
}
