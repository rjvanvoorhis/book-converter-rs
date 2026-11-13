//! `cargo xtask` — runs the HTTP API (`bin`) and the Leptos UI (`trunk
//! serve`, in `web/`) together for local development. Whichever exits
//! first, the other is stopped too; Ctrl+C stops both (they share this
//! process's console/process group, so the OS delivers it to all three).
//!
//! Does *not* start `pocket-tts-adapter` — that's a separate sibling
//! project with its own toolchain; have it running first (default
//! `http://localhost:8000`, its own default port). `bin` calls it once at
//! startup (`RefreshVoices`) and fails fast if it's unreachable.
//!
//! No dependencies beyond `std` — this is plain process orchestration, not
//! worth a `clap`/`tokio` dependency for. See `CLAUDE.md` for why this
//! lives outside the hexagon's crate rules, same reasoning as `web/`.

use std::env;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

const DEFAULT_ENGINE_URL: &str = "http://localhost:8000";
const DEFAULT_BIND_ADDR: &str = "127.0.0.1:3000";
const DEFAULT_OUTPUT_DIR: &str = "forge-out";
const POLL_INTERVAL: Duration = Duration::from_millis(300);

struct Args {
    engine_url: String,
    bind_addr: String,
    output_dir: String,
    /// `bin`'s optional 4th positional: a GLiNER model directory for
    /// NER-backed speaker detection. `None` means `bin` runs its
    /// heuristic-only fallback (and says so on startup).
    ner_model_dir: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut engine_url = DEFAULT_ENGINE_URL.to_owned();
    let mut bind_addr = DEFAULT_BIND_ADDR.to_owned();
    let mut output_dir = DEFAULT_OUTPUT_DIR.to_owned();
    let mut ner_model_dir = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--engine-url" => engine_url = args.next().ok_or("--engine-url needs a value")?,
            "--bind-addr" => bind_addr = args.next().ok_or("--bind-addr needs a value")?,
            "--output-dir" => output_dir = args.next().ok_or("--output-dir needs a value")?,
            "--ner-model-dir" => {
                ner_model_dir = Some(args.next().ok_or("--ner-model-dir needs a value")?);
            }
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other} (see --help)")),
        }
    }
    Ok(Args {
        engine_url,
        bind_addr,
        output_dir,
        ner_model_dir,
    })
}

fn print_help() {
    println!("cargo xtask — run `bin` (HTTP API) and `trunk serve` (web UI) together\n");
    println!("Does NOT start pocket-tts-adapter (a separate sibling project) — have that");
    println!("running first; `bin` calls it at startup and fails fast if unreachable.\n");
    println!("Options:");
    println!("  --engine-url URL   pocket-tts-adapter base URL (default: {DEFAULT_ENGINE_URL})");
    println!("  --bind-addr ADDR   bin's HTTP bind address      (default: {DEFAULT_BIND_ADDR})");
    println!("  --output-dir DIR   bin's data directory          (default: {DEFAULT_OUTPUT_DIR})");
    println!("  --ner-model-dir D  GLiNER model dir for NER speaker detection (e.g.");
    println!("                     models/gliner_small-v2.1); omitted: heuristic-only");
}

/// Spawns `cmd` with its stdout/stderr piped back through this process,
/// each line prefixed with `label` so interleaved output from `bin` and
/// `trunk` can't be misread as coming from the other (e.g. `bin` reporting
/// its own bind address must not read like it's the UI's address). Gives a
/// clearer error than the raw OS one when the program itself isn't found on
/// `PATH`.
fn spawn(mut cmd: Command, program: &str, label: &str) -> Result<Child, String> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("`{program}` not found on PATH — is it installed?")
        } else {
            format!("failed to start `{program}`: {e}")
        }
    })?;
    if let Some(stdout) = child.stdout.take() {
        spawn_prefixed_reader(stdout, label.to_owned(), false);
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_prefixed_reader(stderr, label.to_owned(), true);
    }
    Ok(child)
}

/// Reads `reader` line by line on a background thread, printing each line
/// prefixed with `[label]` to this process's stdout/stderr (matching
/// whichever stream the child wrote to).
fn spawn_prefixed_reader<R: Read + Send + 'static>(reader: R, label: String, is_stderr: bool) {
    thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if is_stderr {
                eprintln!("[{label}] {line}");
            } else {
                println!("[{label}] {line}");
            }
        }
    });
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            print_help();
            return ExitCode::FAILURE;
        }
    };

    let repo_root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask/ has a parent directory")
        .to_path_buf();
    let web_dir = repo_root.join("web");

    let mut bin_cmd = Command::new("cargo");
    bin_cmd.current_dir(&repo_root).args([
        "run",
        "--quiet",
        "-p",
        "bin",
        "--",
        &args.engine_url,
        &args.bind_addr,
        &args.output_dir,
    ]);
    // bin takes the model dir as an optional 4th positional, so it can only
    // be passed when set — positionals have no "absent" spelling.
    if let Some(dir) = &args.ner_model_dir {
        bin_cmd.arg(dir);
    }

    let mut web_cmd = Command::new("trunk");
    web_cmd.current_dir(&web_dir).arg("serve");

    println!(
        "[xtask] starting bin: cargo run -p bin -- {} {} {}{}",
        args.engine_url,
        args.bind_addr,
        args.output_dir,
        args.ner_model_dir
            .as_deref()
            .map(|d| format!(" {d}"))
            .unwrap_or_default()
    );
    let mut bin_child = match spawn(bin_cmd, "cargo", "bin") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    println!(
        "[xtask] starting web: trunk serve (in {})",
        web_dir.display()
    );
    let mut web_child = match spawn(web_cmd, "trunk", "web") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            let _ = bin_child.kill();
            let _ = bin_child.wait();
            return ExitCode::FAILURE;
        }
    };

    // Poll both rather than block on either `.wait()` — whichever exits
    // first, stop the other side too instead of leaving a half-running dev
    // environment.
    loop {
        if let Ok(Some(status)) = bin_child.try_wait() {
            println!("[xtask] bin exited ({status}); stopping web");
            let _ = web_child.kill();
            let _ = web_child.wait();
            return exit_code_for(status.success());
        }
        if let Ok(Some(status)) = web_child.try_wait() {
            println!("[xtask] web exited ({status}); stopping bin");
            let _ = bin_child.kill();
            let _ = bin_child.wait();
            return exit_code_for(status.success());
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn exit_code_for(success: bool) -> ExitCode {
    if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
