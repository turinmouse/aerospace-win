use aerospace_core::command::{parse_cmd_args, root_usage, CmdArgs, ParseCmdError, ParseOptions};
use aerospace_ipc::{default_pipe_name, send_request, ClientRequest, IpcError, PipeStream};
use std::io::{self, BufRead, IsTerminal};
use std::process::ExitCode;

const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.is_empty() {
        eprint!("{}", root_usage());
        return ExitCode::from(2);
    }

    let mut pipe_name = std::env::var("AEROSPACE_PIPE_NAME").unwrap_or_else(|_| default_pipe_name());
    let mut args = Vec::with_capacity(raw_args.len());
    let mut i = 0;
    while i < raw_args.len() {
        if raw_args[i] == "--pipe" && i + 1 < raw_args.len() && args.is_empty() {
            pipe_name = raw_args[i + 1].clone();
            i += 2;
            continue;
        }
        args.push(raw_args[i].clone());
        i += 1;
    }

    if args.is_empty() {
        eprint!("{}", root_usage());
        return ExitCode::from(2);
    }

    if args[0] == "-h" || args[0] == "--help" {
        print!("{}", root_usage());
        return ExitCode::SUCCESS;
    }

    if args[0] == "-v" || args[0] == "--version" {
        println!("aerospace CLI client version: {CLI_VERSION}");
        let req = ClientRequest {
            args: Vec::new(),
            stdin: String::new(),
            window_id: None,
            workspace: None,
        };
        match send_request(&pipe_name, &req) {
            Ok(ans) => {
                println!("AeroSpace.exe server version: {}", ans.server_version_and_hash);
                if ans.server_version_and_hash != CLI_VERSION {
                    eprintln!(
                        "Warning: CLI version ({CLI_VERSION}) differs from server version ({})",
                        ans.server_version_and_hash
                    );
                }
                return ExitCode::SUCCESS;
            }
            Err(IpcError::ProtocolMismatch { client, server }) => {
                eprintln!(
                    "Incompatible protocol version (client={client}, server={server}). Restart aerospace-win.exe"
                );
                return ExitCode::from(2);
            }
            Err(_) => {
                println!("AeroSpace.exe server version: <not running>");
                return ExitCode::SUCCESS;
            }
        }
    }

    // Validate command syntax client-side for immediate help / error feedback.
    let parsed = match parse_cmd_args(&args, ParseOptions::default()) {
        Ok(cmd) => cmd,
        Err(ParseCmdError::Help(help)) => {
            println!("{help}");
            return ExitCode::SUCCESS;
        }
        Err(ParseCmdError::Err(msg)) => {
            eprintln!("ERROR: {msg}");
            return ExitCode::from(2);
        }
    };

    // Determine stdin forwarding.
    let explicit_stdin = match &parsed {
        CmdArgs::Workspace { explicit_stdin, .. }
        | CmdArgs::MoveNodeToWorkspace { explicit_stdin, .. } => *explicit_stdin,
        CmdArgs::Eval { stdin, .. } => {
            if *stdin {
                Some(true)
            } else {
                Some(false)
            }
        }
        _ => Some(false),
    };

    let stdin_text = if explicit_stdin == Some(true) {
        read_stdin_bounded(1000)
    } else if explicit_stdin.is_none() && !io::stdin().is_terminal() {
        eprintln!(
            "ERROR: Implicit stdin is disallowed. Pass '--stdin' to read workspace list from stdin or '--no-stdin' to ignore stdin"
        );
        return ExitCode::from(2);
    } else {
        String::new()
    };

    let window_id = match std::env::var("AEROSPACE_WINDOW_ID") {
        Ok(raw) if !raw.is_empty() => match raw.parse::<u64>() {
            Ok(v) => Some(v),
            Err(_) => {
                eprintln!("ERROR: Invalid AEROSPACE_WINDOW_ID '{raw}'");
                return ExitCode::from(2);
            }
        },
        _ => None,
    };
    let workspace = std::env::var("AEROSPACE_WORKSPACE")
        .ok()
        .filter(|s| !s.is_empty());

    let req = ClientRequest {
        args,
        stdin: stdin_text,
        window_id,
        workspace,
    };

    if matches!(parsed, CmdArgs::Subscribe { .. }) {
        return run_subscribe(&pipe_name, &req);
    }

    match send_request(&pipe_name, &req) {
        Ok(ans) => {
            if !ans.stdout.is_empty() {
                println!("{}", ans.stdout);
            }
            if !ans.stderr.is_empty() {
                eprintln!("{}", ans.stderr);
            }
            let code = ans.exit_code.clamp(0, 255) as u8;
            ExitCode::from(code)
        }
        Err(e) => {
            eprintln!("ERROR: {e}");
            ExitCode::from(2)
        }
    }
}

fn run_subscribe(pipe_name: &str, req: &ClientRequest) -> ExitCode {
    let mut stream = match PipeStream::connect(pipe_name) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ERROR: {e}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = stream.client_handshake() {
        eprintln!("ERROR: {e}");
        return ExitCode::from(2);
    }
    if let Err(e) = stream.write_frame(req) {
        eprintln!("ERROR: {e}");
        return ExitCode::from(2);
    }
    while let Ok(bytes) = stream.read_raw_frame() {
        if let Ok(line) = String::from_utf8(bytes) {
            println!("{line}");
        }
    }
    ExitCode::SUCCESS
}

fn read_stdin_bounded(max_lines: usize) -> String {
    let stdin = io::stdin();
    let mut lines = Vec::new();
    for line in stdin.lock().lines().take(max_lines) {
        match line {
            Ok(l) => lines.push(l),
            Err(_) => break,
        }
    }
    lines.join("\n")
}
