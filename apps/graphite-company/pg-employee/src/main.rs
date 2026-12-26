mod pilot_cli;

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    let single = args.len() == 1;
    let result = match args.peek().and_then(|arg| arg.to_str()) {
        Some("company") => pilot_cli::run(args.skip(1)),
        Some("--help" | "-h") if single => {
            println!(
                "形象工具  pg-employee preview <配方> <临时.png> [角度]\n          pg-employee create <配方> <Home根目录>\n          pg-employee render <工号.glb> <临时.png> [角度]\n员工试用  pg-employee company --help"
            );
            Ok(())
        }
        _ => pg_employee::avatar_cli(args),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
