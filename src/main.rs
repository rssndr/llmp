use std::process::ExitCode;

const USAGE: &str = "\
usage:
  llmp proxy --upstream HOST:PORT [--listen HOST:PORT] [--out FILE] [--digest] [--max-body BYTES]
  llmp analyze FILE... [--json] [--tokenize URL] [--gap-seconds N]
  llmp --version
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("llmp {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some("proxy") => proxy(&args[1..]),
        Some("analyze") => analyze(&args[1..]),
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn proxy(args: &[String]) -> ExitCode {
    todo!("W1: llmp proxy {}", args.join(" "))
}

fn analyze(args: &[String]) -> ExitCode {
    todo!("W4: llmp analyze {}", args.join(" "))
}
