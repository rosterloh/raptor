use clap::{Parser, Subcommand};
use raptord::config::Config;
use raptord::coredump::Collector;
use raptord::heartbeat::Heartbeat;
use raptord::spool::Spool;
use raptord::status;
use raptord::uploader::Uploader;
use std::ffi::OsString;
use std::io;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::PathBuf;
use std::process::ExitCode;
use tokio::signal::unix::{SignalKind, signal};

/// Sends crash and reboot reports from this device to raptor.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[arg(long, global = true, default_value = "/etc/raptord/config.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Collect and upload crashes and heartbeats until stopped (the systemd service)
    Run,
    /// Show the spooled reports, the last upload and the last error
    Status,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = Config::load(&cli.config).and_then(|cfg| match cli.command {
        Command::Run => run(cfg),
        Command::Status => status::render(&Spool::view(cfg.spool.clone()))
            .map(|text| print!("{text}"))
            .map_err(|e| format!("reading {}: {e}", cfg.spool.dir.display())),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("raptord: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cfg: Config) -> Result<(), String> {
    let spool = Spool::open(cfg.spool.clone())
        .map_err(|e| format!("opening {}: {e}", cfg.spool.dir.display()))?;
    let mut state_file = None;
    let mut crashes = Default::default();
    if cfg.coredump.enabled {
        let collector = Collector::new(&cfg, spool.clone()).map_err(|e| e.to_string())?;
        state_file = Some(collector.state_file());
        crashes = collector.crashes();
        // Ends with the process. What it was working on is done again next time.
        std::thread::spawn(|| collector.run());
    }
    let mut heartbeat = match cfg.heartbeat.interval_secs {
        0 => None,
        _ => Some(Heartbeat::new(&cfg, spool.clone(), crashes).map_err(|e| e.to_string())?),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let result = runtime.block_on(async {
        let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
        let mut int = signal(SignalKind::interrupt()).map_err(|e| e.to_string())?;
        let uploader = Uploader::new(cfg, spool).map_err(|e| format!("HTTP client: {e:?}"))?;
        notify("READY=1");
        tokio::select! {
            () = uploader.run() => {}
            () = beats(&mut heartbeat) => {}
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
        notify("STOPPING=1");
        if let Some(h) = &mut heartbeat {
            h.last();
        }
        Ok(())
    });
    // Without waiting for a DNS lookup, which can take long on a dead network.
    runtime.shutdown_background();
    if let Some(file) = state_file {
        file.flush();
    }
    result
}

async fn beats(heartbeat: &mut Option<Heartbeat>) {
    match heartbeat {
        Some(h) => h.run().await,
        None => std::future::pending().await,
    }
}

/// `sd_notify(3)`; does nothing outside systemd.
fn notify(state: &str) {
    let Some(socket) = std::env::var_os("NOTIFY_SOCKET") else {
        return;
    };
    let send = || -> io::Result<()> {
        let addr = match socket.as_bytes() {
            [b'@', name @ ..] => SocketAddr::from_abstract_name(name)?,
            path => SocketAddr::from_pathname(OsString::from_vec(path.to_vec()))?,
        };
        UnixDatagram::unbound()?.send_to_addr(state.as_bytes(), &addr)?;
        Ok(())
    };
    if let Err(e) = send() {
        eprintln!("<4>sd_notify: {e}");
    }
}
