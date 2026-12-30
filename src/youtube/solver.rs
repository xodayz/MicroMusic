//! La web calcula dos valores para pedir el sonido (`sig` y `n`) con un programa que Google
//! cambia a menudo. Lo entiende yt-dlp/ejs (assets/youtube, dominio público y MIT/ISC), que
//! aquí corre en un motor de JavaScript pequeño y aislado: sin red, sin disco.

use anyhow::{anyhow, bail, Result};
use rquickjs::{Context, Runtime};
use serde_json::{json, Value};
use std::collections::HashMap;

const LIB: &str = include_str!("../../assets/youtube/yt.solver.lib.min.js");
const CORE: &str = include_str!("../../assets/youtube/yt.solver.core.min.js");
/// Lo que a este motor le falta de un navegador.
const EXTRAS: &str = "
function require(name) { return lib.lib[name]; }
globalThis.structuredClone ??= (x, seen = new Map()) => {
  if (typeof x !== 'object' || x === null || x instanceof RegExp) return x;
  if (seen.has(x)) return seen.get(x);
  const y = Array.isArray(x) ? [] : {};
  seen.set(x, y);
  for (const k of Object.keys(x)) y[k] = structuredClone(x[k], seen);
  return y;
};";
const MEMORY: usize = 512 << 20;
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(40);

/// El programa del reproductor, ya preparado para resolver rápido.
#[derive(Clone)]
pub struct Script(String);

/// Lo resuelto: de cada valor, su solución.
#[derive(Default, Debug)]
pub struct Solved {
    pub n: HashMap<String, String>,
    pub sig: HashMap<String, String>,
}

impl Script {
    /// Lento (unos segundos): se hace una vez por versión del reproductor.
    pub fn prepare(code: &str) -> Result<Self> {
        let out = run(json!({ "type": "player", "player": code, "requests": [], "output_preprocessed": true }))?;
        let ready = out["preprocessed_player"].as_str().ok_or_else(|| anyhow!("No se pudo preparar el reproductor de YouTube"))?;
        Ok(Self(ready.to_owned()))
    }

    pub fn restore(ready: String) -> Self {
        Self(ready)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn solve(&self, n: Option<&str>, sig: Option<&str>) -> Result<Solved> {
        let asked: Vec<(&str, &str)> = [("n", n), ("sig", sig)].into_iter().filter_map(|(k, v)| Some((k, v?))).collect();
        let requests: Vec<Value> = asked.iter().map(|(k, v)| json!({ "type": k, "challenges": [v] })).collect();
        let out = run(json!({ "type": "preprocessed", "preprocessed_player": self.0, "requests": requests }))?;
        let mut solved = Solved::default();
        for ((kind, _), r) in asked.iter().zip(out["responses"].as_array().into_iter().flatten()) {
            if r["type"] != "result" {
                bail!("YouTube cambió su reproductor ({kind})");
            }
            let map: HashMap<String, String> = serde_json::from_value(r["data"].clone())?;
            match *kind {
                "n" => solved.n = map,
                _ => solved.sig = map,
            }
        }
        Ok(solved)
    }
}

fn run(input: Value) -> Result<Value> {
    let rt = Runtime::new()?;
    rt.set_memory_limit(MEMORY);
    rt.set_max_stack_size(4 << 20);
    let start = std::time::Instant::now();
    rt.set_interrupt_handler(Some(Box::new(move || start.elapsed() > PATIENCE)));
    let context = Context::full(&rt)?;
    let text = context.with(|ctx| -> Result<String> {
        let eval = |code: String| ctx.eval::<rquickjs::Value, _>(code).map_err(|e| {
            let why = ctx.catch().as_exception().and_then(|x| x.message()).unwrap_or_else(|| e.to_string());
            anyhow!("El reproductor de YouTube no se entendió: {}", why.chars().take(160).collect::<String>())
        });
        eval(format!("{LIB}\n{EXTRAS}\n{CORE}"))?;
        ctx.globals().set("entrada", input.to_string())?;
        let out = eval("JSON.stringify(jsc.default(JSON.parse(entrada)))".to_owned())?;
        out.as_string().ok_or_else(|| anyhow!("El reproductor de YouTube no respondió"))?.to_string().map_err(Into::into)
    })?;
    let out: Value = serde_json::from_str(&text)?;
    match out["type"].as_str() {
        Some("result") => Ok(out),
        _ => bail!("YouTube cambió su reproductor"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// El motor arranca, y si el programa no sirve se dice en vez de cerrarse.
    #[test]
    fn explains_a_bad_script() {
        let e = Script::prepare("var x = 1;").err().unwrap().to_string();
        assert!(e.contains("YouTube"), "{e}");
    }
}
