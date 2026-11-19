use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> &'static str {
    "Usage: rdaw-headless [--dump-schema [--out <dir>]]\n\n\
     --dump-schema        write tools.json, schema.json and README.md\n\
     --out <dir>          output directory (default: <repo>/ui/src/gen)"
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        println!("{}", rdaw_headless::crate_name());
        return ExitCode::SUCCESS;
    }

    let mut dump_schema = false;
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dump-schema" => dump_schema = true,
            "--out" => {
                i += 1;
                let Some(dir) = args.get(i) else {
                    eprintln!("error: --out requires a directory argument\n{}", usage());
                    return ExitCode::from(2);
                };
                out = Some(PathBuf::from(dir));
            }
            "-h" | "--help" => {
                println!("{}", usage());
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("error: unknown argument '{other}'\n{}", usage());
                return ExitCode::from(2);
            }
        }
        i += 1;
    }

    if dump_schema {
        let dir = out.unwrap_or_else(rdaw_headless::schema::default_out_dir);
        if let Err(e) = rdaw_headless::schema::write_schema_dir(&dir) {
            eprintln!("error: failed to write schema to {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
        println!("wrote {}", dir.display());
        return ExitCode::SUCCESS;
    }

    if out.is_some() {
        eprintln!("error: --out is only valid with --dump-schema\n{}", usage());
        return ExitCode::from(2);
    }
    println!("{}", rdaw_headless::crate_name());
    ExitCode::SUCCESS
}
