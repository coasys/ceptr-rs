//! Ceptr CLI - semantic computing platform.
//! Maps from ceptr.c main().

use clap::Parser;
use tracing_subscriber::EnvFilter;

/// Ceptr: a semantic computing platform
#[derive(Parser)]
#[command(name = "ceptr", version, about)]
struct Cli {
    /// Run a single command and exit (non-interactive mode)
    #[arg(short, long)]
    command: Option<String>,
}

fn main() {
    let cli = Cli::parse();

    // Initialize tracing — controlled by RUST_LOG env var.
    // Example: RUST_LOG=ceptr::boot=debug,ceptr::step=debug cargo run
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .without_time()
        .with_target(true)
        .init();

    // Boot the VMHost (maps to _v_new + _v_instantiate_builtins)
    let mut vm = ceptr_core::vmhost::VMHost::new();

    if let Some(cmd) = cli.command {
        // Non-interactive: run one command
        match ceptr_core::shell::execute_command(&mut vm, &cmd) {
            ceptr_core::shell::CommandResult::Output(msg) => {
                if !msg.is_empty() {
                    println!("{msg}");
                }
            }
            ceptr_core::shell::CommandResult::Quit => {}
            ceptr_core::shell::CommandResult::Unknown(cmd) => {
                eprintln!("unknown command: {cmd}");
                std::process::exit(1);
            }
        }
    } else {
        // Interactive shell loop
        ceptr_core::shell::run_shell(&mut vm);
    }
}
