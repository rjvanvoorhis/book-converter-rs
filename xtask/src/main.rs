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
//! `clap` parses the arguments (one flag spelling shared with `bin`, which
//! they are forwarded to); everything else is plain `std` process
//! orchestration. See `CLAUDE.md` for why this lives outside the hexagon's
//! crate rules, same reasoning as `web/`.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

use clap::Parser;

const POLL_INTERVAL: Duration = Duration::from_millis(300);

/// Run `bin` (HTTP API) and `trunk serve` (web UI) together.
///
/// Does NOT start pocket-tts-adapter (a separate sibling project) — have that
/// running first; `bin` calls it at startup and fails fast if unreachable.
///
/// The `--library-dir`/`--abs-*` flags are forwarded to `bin` as they are
/// (all four, or none: `bin` checks), enabling publishing finished audiobooks
/// into an Audiobookshelf library.
///
/// Every flag can instead come from its `FORGE_*` environment variable, and
/// those are read first from a git-ignored `.env` at the repo root, so local
/// defaults (including the Audiobookshelf API key) live there. Precedence:
/// a flag, then the real environment, then `.env`.
#[derive(Parser)]
struct Args {
    /// pocket-tts-adapter base URL.
    #[arg(
        long,
        env = "FORGE_ENGINE_URL",
        default_value = "http://localhost:8000"
    )]
    engine_url: String,
    /// bin's HTTP bind address.
    #[arg(long, env = "FORGE_BIND_ADDR", default_value = "127.0.0.1:3000")]
    bind_addr: String,
    /// bin's data directory.
    #[arg(long, env = "FORGE_OUTPUT_DIR", default_value = "forge-out")]
    output_dir: String,
    /// GLiNER model dir for NER speaker detection (e.g.
    /// models/gliner_small-v2.1); omitted: heuristic-only.
    #[arg(long, env = "FORGE_NER_MODEL_DIR")]
    ner_model_dir: Option<String>,
    /// The Audiobookshelf library folder as this machine sees it.
    #[arg(long, env = "FORGE_LIBRARY_DIR")]
    library_dir: Option<String>,
    /// Audiobookshelf server URL.
    #[arg(long, env = "FORGE_ABS_URL")]
    abs_url: Option<String>,
    /// The Audiobookshelf library id.
    #[arg(long, env = "FORGE_ABS_LIBRARY_ID")]
    abs_library_id: Option<String>,
    /// An Audiobookshelf admin's API token. Passed to `bin` through its
    /// environment, never its arguments.
    #[arg(long, env = "FORGE_ABS_TOKEN", hide_env_values = true)]
    abs_token: Option<String>,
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
    let repo_root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask/ has a parent directory")
        .to_path_buf();

    // Local defaults. Variables already in the environment win; a missing
    // file is fine.
    let env_file = repo_root.join(".env");
    match dotenvy::from_path(&env_file) {
        Ok(()) => println!("[xtask] loaded defaults from {}", env_file.display()),
        Err(e) if e.not_found() => {}
        Err(e) => {
            eprintln!("error: reading {}: {e}", env_file.display());
            return ExitCode::FAILURE;
        }
    }
    let args = Args::parse();
    let web_dir = repo_root.join("web");

    let mut bin_flags = vec![
        "--engine-url".to_owned(),
        args.engine_url.clone(),
        "--bind-addr".to_owned(),
        args.bind_addr.clone(),
        "--output-dir".to_owned(),
        args.output_dir.clone(),
    ];
    for (flag, value) in [
        ("--ner-model-dir", &args.ner_model_dir),
        ("--library-dir", &args.library_dir),
        ("--abs-url", &args.abs_url),
        ("--abs-library-id", &args.abs_library_id),
    ] {
        if let Some(value) = value {
            bin_flags.push(flag.to_owned());
            bin_flags.push(value.clone());
        }
    }

    let mut bin_cmd = Command::new("cargo");
    bin_cmd
        .current_dir(&repo_root)
        // Optimized: this is the everyday way to run the app, and a debug
        // build is several times slower at everything it does with text.
        .args(["run", "--quiet", "--release", "-p", "bin", "--"])
        .args(&bin_flags);
    // The token travels only through the environment, so it never shows up
    // in a process listing or in the echo below.
    if let Some(token) = &args.abs_token {
        bin_cmd.env("FORGE_ABS_TOKEN", token);
    }

    let mut web_cmd = Command::new("trunk");
    web_cmd.current_dir(&web_dir).arg("serve");

    println!(
        "[xtask] starting bin: cargo run --release -p bin -- {}{}",
        bin_flags.join(" "),
        if args.abs_token.is_some() {
            " (abs token via env)"
        } else {
            ""
        }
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
