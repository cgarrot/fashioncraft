//! CLI for the same bounded rest-pattern search used by the agent tools.
use fashioncraft::jacket_search::run;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let input = args
        .next()
        .ok_or("usage: jacket_search request.json [--drape]")?;
    let drape = match args.next().as_deref() {
        None => false,
        Some("--drape") => true,
        _ => return Err("Expected --drape".into()),
    };
    if args.next().is_some() {
        return Err("Unexpected arguments".into());
    }
    let request = serde_json::from_slice(&std::fs::read(input).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&run(request, drape)?).map_err(|e| e.to_string())?
    );
    Ok(())
}
