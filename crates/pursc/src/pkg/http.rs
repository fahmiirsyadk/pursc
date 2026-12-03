//! Blocking HTTPS GET for the registry and release downloads, one shared agent so connections are reused.
use anyhow::{Context, Result};
use std::{io::Read, sync::OnceLock};

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(ureq::Agent::new_with_defaults)
}

pub fn get(url: &str) -> Result<Vec<u8>> {
    let mut body = agent().get(url).call().with_context(|| format!("GET {url}"))?.into_body();
    let mut bytes = vec![];
    body.as_reader().take(1 << 30).read_to_end(&mut bytes).with_context(|| format!("reading {url}"))?;
    Ok(bytes)
}
