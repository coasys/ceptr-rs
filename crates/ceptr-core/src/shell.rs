//! Interactive CLI shell for the ceptr runtime.
//!
//! Provides a REPL-style command interface for inspecting and controlling
//! the [`VMHost`]. Available commands:
//!
//! | Command | Description |
//! |---------|-------------|
//! | `time` | Display current time as a semantic TICK tree |
//! | `receptors` | List all installed receptors and their state |
//! | `debug` | Toggle debug output mode |
//! | `quit` / `exit` | Shut down the VMHost and exit |
//! | `help` / `?` | Show available commands |
//!
//! The C version uses stream-edge receptors, protocols, and threaded
//! processing. This Rust version provides the same user-facing commands
//! via a simpler synchronous loop that operates directly on the VMHost.
//!
//! Maps from C: `shell.c`, plus magic commands in `process.c`.

use std::io::{self, BufRead, Write};

use ceptr_tree::base_defs::*;
use ceptr_tree::dump;
use tracing::debug;

use crate::vmhost::{VMHost, SYS_RECEPTOR, CLOCK_RECEPTOR};
use crate::receptor::ReceptorState;

/// Result of executing a shell command.
///
/// Returned by [`execute_command`] to indicate what the shell loop
/// should do next: print output, quit, or report an unknown command.
pub enum CommandResult {
    /// Print this output and continue
    Output(String),
    /// Quit the shell
    Quit,
    /// Unknown command
    Unknown(String),
}

/// Execute a single shell command against the VMHost.
///
/// Dispatches the trimmed `line` to the appropriate command handler.
/// Empty lines produce an empty [`CommandResult::Output`].
///
/// Maps from the magic command handlers in `process.c`.
pub fn execute_command(vm: &mut VMHost, line: &str) -> CommandResult {
    let line = line.trim();
    if line.is_empty() {
        return CommandResult::Output(String::new());
    }

    match line {
        "time" => cmd_time(vm),
        "receptors" => cmd_receptors(vm),
        "debug" => cmd_debug(vm),
        "quit" | "exit" => cmd_quit(vm),
        "help" | "?" => cmd_help(),
        _ => CommandResult::Unknown(line.to_string()),
    }
}

/// Display current time via the signal pipeline.
///
/// Sends a CLOCK_TELL_TIME request signal to the clock receptor,
/// which matches the expectation and triggers the tick-building action.
/// Maps from the clock protocol interaction in C.
fn cmd_time(vm: &mut VMHost) -> CommandResult {
    match vm.send_request(
        SYS_RECEPTOR,
        CLOCK_RECEPTOR,
        tell_time,
        CLOCK_TELL_TIME,
        ceptr_tree::Surface::None,
    ) {
        Some((tree, root)) => {
            CommandResult::Output(dump::dump_tree(&tree, root))
        }
        None => CommandResult::Output("error: clock receptor not available".to_string()),
    }
}

/// List all receptors. Maps from MagicReceptors (process.c:1254).
fn cmd_receptors(vm: &VMHost) -> CommandResult {
    let mut out = String::new();
    for i in 0..vm.receptor_count() {
        if let Some(r) = vm.receptor(i) {
            let state = match r.state {
                ReceptorState::Alive => "alive",
                ReceptorState::Dead => "dead",
            };
            let active = if vm.is_active(i) { " [active]" } else { "" };
            out.push_str(&format!(
                "  {}: context={} id={} ({}){}\n",
                i, r.symbol.context, r.symbol.id, state, active
            ));
        }
    }
    CommandResult::Output(out)
}

/// Toggle debug mode. Maps from MagicDebug (process.c:1276).
fn cmd_debug(_vm: &VMHost) -> CommandResult {
    CommandResult::Output(
        "Debug output is controlled via RUST_LOG environment variable.\n\
         \n\
         Examples:\n\
         \x20 RUST_LOG=ceptr=debug cargo run           # all debug output\n\
         \x20 RUST_LOG=ceptr=trace cargo run           # verbose trace output\n\
         \x20 RUST_LOG=ceptr::signals=debug cargo run  # signal routing only\n\
         \n\
         Targets:\n\
         \x20 ceptr::boot     - VMHost startup, receptor creation\n\
         \x20 ceptr::signals  - signal routing, matching, delivery\n\
         \x20 ceptr::step     - process reduction steps\n\
         \x20 ceptr::stream   - stream I/O operations".to_string()
    )
}

/// Quit the shell. Maps from MagicQuit (process.c:1286).
fn cmd_quit(vm: &mut VMHost) -> CommandResult {
    vm.shutdown();
    CommandResult::Quit
}

/// Show help text
fn cmd_help() -> CommandResult {
    CommandResult::Output(
        "Commands:\n  time       - show current time\n  receptors  - list all receptors\n  debug      - show debug/tracing usage\n  quit       - shut down and exit\n  help       - show this help".to_string()
    )
}

/// Run the interactive shell loop, reading from stdin.
///
/// Prints a banner, then loops reading lines from stdin, dispatching
/// each to [`execute_command`], and printing the result. Exits on
/// EOF, I/O error, or the `quit` command.
///
/// Maps from `makeShell` + main loop in `ceptr.c`.
pub fn run_shell(vm: &mut VMHost) {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    // Log shell startup with receptor info
    if let Some(idx) = vm.shell_receptor_idx() {
        let r = vm.receptor(idx).unwrap();
        debug!(target: "ceptr::boot", "shell REPL starting: receptor idx={}, streams={}",
            idx, r.stream_count());
    }

    // Print banner
    let _ = writeln!(stdout, "ceptr-rs v0.1.0");
    let _ = writeln!(stdout, "Type 'help' for available commands.");

    loop {
        let _ = write!(stdout, "ceptr> ");
        let _ = stdout.flush();

        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => break, // EOF
            Ok(_) => {}
            Err(_) => break,
        }

        match execute_command(vm, &line) {
            CommandResult::Output(msg) => {
                if !msg.is_empty() {
                    let _ = writeln!(stdout, "{msg}");
                }
            }
            CommandResult::Quit => break,
            CommandResult::Unknown(cmd) => {
                let _ = writeln!(stdout, "unknown command: {cmd}");
            }
        }
    }

    let _ = writeln!(stdout, "goodbye.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shell_time() {
        let mut vm = VMHost::new();
        match execute_command(&mut vm, "time") {
            CommandResult::Output(s) => {
                assert!(s.contains("TICK"));
                assert!(s.contains("TODAY"));
                assert!(s.contains("NOW"));
                assert!(s.contains("YEAR"));
                assert!(s.contains("MONTH"));
                assert!(s.contains("DAY"));
                assert!(s.contains("HOUR"));
                assert!(s.contains("MINUTE"));
                assert!(s.contains("SECOND"));
            }
            _ => panic!("expected Output"),
        }
    }

    #[test]
    fn test_shell_receptors() {
        let mut vm = VMHost::new();
        match execute_command(&mut vm, "receptors") {
            CommandResult::Output(s) => {
                // System receptor
                assert!(s.contains("context=0"));
                assert!(s.contains("alive"));
                // Clock receptor
                assert!(s.contains("context=4"));
            }
            _ => panic!("expected Output"),
        }
    }

    #[test]
    fn test_shell_debug_info() {
        let mut vm = VMHost::new();
        match execute_command(&mut vm, "debug") {
            CommandResult::Output(s) => {
                assert!(s.contains("RUST_LOG"), "should explain RUST_LOG usage");
                assert!(s.contains("ceptr::boot"), "should list targets");
            }
            _ => panic!("expected Output"),
        }
    }

    #[test]
    fn test_shell_quit() {
        let mut vm = VMHost::new();
        match execute_command(&mut vm, "quit") {
            CommandResult::Quit => {}
            _ => panic!("expected Quit"),
        }
        assert_eq!(vm.receptor(0).unwrap().state, ReceptorState::Dead);
    }

    #[test]
    fn test_shell_help() {
        let mut vm = VMHost::new();
        match execute_command(&mut vm, "help") {
            CommandResult::Output(s) => {
                assert!(s.contains("time"));
                assert!(s.contains("receptors"));
                assert!(s.contains("quit"));
            }
            _ => panic!("expected Output"),
        }
    }

    #[test]
    fn test_shell_unknown() {
        let mut vm = VMHost::new();
        match execute_command(&mut vm, "foobar") {
            CommandResult::Unknown(cmd) => assert_eq!(cmd, "foobar"),
            _ => panic!("expected Unknown"),
        }
    }

    #[test]
    fn test_shell_empty() {
        let mut vm = VMHost::new();
        match execute_command(&mut vm, "") {
            CommandResult::Output(s) => assert!(s.is_empty()),
            _ => panic!("expected empty Output"),
        }
    }
}
