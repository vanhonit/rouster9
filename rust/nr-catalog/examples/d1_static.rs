// D1 probe: emits the static-fallback `buildModelsList(["llm"])` response (exactly the bytes
// `Catalog::openai_models_response` builds) for the harness `rust/testkit/d1-static-models.mjs`.
//
// Usage: d1_static <out-file>
use nr_catalog::Catalog;

type AnyResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> AnyResult<()> {
    let mut args = std::env::args().skip(1);
    let out = args.next().ok_or("usage: d1_static <out-file>")?;
    if args.next().is_some() {
        return Err("usage: d1_static <out-file>".into());
    }
    let body = Catalog::load()?.openai_models_response()?;
    std::fs::write(out, body)?;
    Ok(())
}
