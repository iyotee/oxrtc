//! The server's life as a process: load the configuration, start every
//! listener, wait to be stopped, stop, and start again when the API asked for
//! a restart. What stops it is the caller's: Ctrl+C or SIGTERM for the console
//! program (`main.rs`), the service control manager's stop for the Windows
//! service (`service.rs`) - both end up cancelling one token.

use std::path::PathBuf;

use oxrtc_api::Command as ApiCommand;
use oxrtc_api::config::Layer;
use oxrtc_core::CancellationToken;

use crate::logging::LogHandle;
use crate::{App, Launch, VERSION};

/// Runs the server until `stop` is cancelled, or until `POST /api/exit`; `POST
/// /api/restart` stops it and starts it again from the file, in this process.
/// A restart that cannot start (the file changed since the route checked it, a
/// port another program holds) starts again from the configuration that ran
/// before, so that the API asked to restart is still there to answer (go2rtc
/// goes on without a listener it cannot bind). `started` is called once, after
/// the first start succeeded: the service manager is told it is running then.
/// The result is the process's exit code: 0 after a stop, 1 when the server
/// cannot start, the code `POST /api/exit` gave.
pub async fn serve(layers: &[Layer], logs: &LogHandle, stop: CancellationToken, started: impl Fn()) -> u8 {
    tracing::info!(version = VERSION, platform = std::env::consts::OS, arch = std::env::consts::ARCH, "oxrtc");
    let path = config_path(layers);
    // One command at a time: a second while the first is acted on waits.
    let (commands, mut received) = tokio::sync::mpsc::channel(1);
    // The configuration the running server started from, once one has.
    let mut ran: Option<oxrtc_api::config::Config> = None;
    let mut announced = false;
    loop {
        let launch =
            || Launch { config_path: path.clone(), logs: Some(logs.memory()), commands: Some(commands.clone()) };
        let started_from_file = match oxrtc_api::config::load_layers(layers) {
            Ok(config) => start(config, logs, launch()).await,
            // A YAML error may quote the line it failed on.
            Err(error) => Err(format!("config: {}", oxrtc_core::spec::redact(&error.to_string()))),
        };
        let (config, app) = match (started_from_file, ran.take()) {
            (Ok(started), _) => started,
            (Err(error), None) => {
                tracing::error!("{error}");
                return 1;
            }
            (Err(error), Some(previous)) => {
                tracing::error!("{error}: starting again from the configuration that ran before");
                match start(previous, logs, launch()).await {
                    Ok(started) => started,
                    Err(error) => {
                        tracing::error!("{error}");
                        return 1;
                    }
                }
            }
        };
        ran = Some(config);
        if !announced {
            announced = true;
            started();
        }
        let command = tokio::select! {
            () = stop.cancelled() => None,
            command = received.recv() => command,
        };
        tracing::info!("stopping");
        app.shutdown().await;
        tracing::info!("stopped");
        match command {
            Some(ApiCommand::Restart) => tracing::info!("restarting from the configuration"),
            Some(ApiCommand::Exit(code)) => return code,
            None => return 0,
        }
    }
}

/// The first file among the pieces, absolute: the one `/api/config` reads
/// and writes (go2rtc's `ConfigPath`, as `GET /api` names it).
fn config_path(layers: &[Layer]) -> Option<PathBuf> {
    layers.iter().find_map(|layer| match layer {
        Layer::File(path) => Some(std::path::absolute(path).unwrap_or_else(|_| path.clone())),
        _ => None,
    })
}

/// Starts the server from `config`, its log level first; the configuration
/// is handed back with the running server.
async fn start(
    config: oxrtc_api::config::Config,
    logs: &LogHandle,
    launch: Launch,
) -> Result<(oxrtc_api::config::Config, App), String> {
    logs.set_level(&config.log.level);
    match App::start_with(&config, std::env::var_os("OXRTC_FFMPEG"), launch).await {
        Ok(app) => Ok((config, app)),
        Err(error) => Err(error.to_string()),
    }
}
