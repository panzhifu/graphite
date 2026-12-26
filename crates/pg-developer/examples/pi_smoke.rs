use pg_developer::DeveloperBackend;
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let workspace = args.next().unwrap_or_else(|| ".".into());
    let prompt = args.collect::<Vec<_>>().join(" ");
    let backend = pg_developer::PiBackend::new();
    let mut request = pg_developer::DeveloperRequest::new(workspace, prompt);
    request.timeout = Some(Duration::from_secs(120));
    let result = backend.run(&request, &mut |event| eprintln!("{event:?}"))?;
    println!("{}", result.final_text);
    Ok(())
}
