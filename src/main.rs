mod app;
mod emit;
mod layout;
mod pdf;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let code = match args.get(1).map(String::as_str) {
        Some("--version" | "-V") => {
            println!("mocha-reader {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("--emit") if args.len() > 2 => emit::run(&args[2]),
        Some("--dump") if args.len() > 2 => {
            let num = |i: usize, d: i32| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
            emit::dump(&args[2], num(3, 1), num(4, i32::MAX))
        }
        Some("--formulas") if args.len() > 4 => emit::formulas(&args[2], args[3].parse().unwrap_or(1), &args[4]),
        _ => app::run(),
    };
    std::process::ExitCode::from(code as u8)
}
