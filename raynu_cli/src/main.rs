use raynu_cli::app::{run, Ctx};
use std::io::IsTerminal;
use std::time::Duration;

fn main() {
    let mut argv = Vec::new();
    for a in std::env::args_os().skip(1) {
        match a.into_string() {
            Ok(s) => argv.push(s),
            Err(_) => {
                eprintln!("error: arguments must be valid UTF-8");
                std::process::exit(raynu_cli::error::EXIT_USAGE);
            }
        }
    }
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal().then_some(0);
    let env = |k: &str| std::env::var(k).ok();
    let mut ctx = Ctx {
        env: &env,
        stdin: Box::new(stdin.lock()),
        stdout: Box::new(std::io::stdout()),
        stderr: Box::new(std::io::stderr()),
        tty,
        tls_versions: Default::default(),
        retry_backoff: Duration::from_millis(500),
        clone_poll: Duration::from_secs(2),
        follow_limit: None,
    };
    let code = run(&argv, &mut ctx);
    std::process::exit(code);
}
