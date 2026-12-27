//! The server's life as a process: load the configuration, start every
//! listener, wait to be stopped, stop, and start again when the API asked for
//! a restart. What stops it is the caller's: Ctrl+C or SIGTERM for the console
//! program (`main.rs`), the service control manager's stop for the Windows
//! service (`service.rs`) - both end up cancelling one token.

use std::path::PathBuf;
use std::sync::Arc;

use oxrtc_api::Command as ApiCommand;
use oxrtc_api::config::{EffectiveView, Layer, LoadedTree};
use oxrtc_core::CancellationToken;

use crate::logging::LogHandle;
use crate::reload::{
    self, ApiSettingsComponent, Engine, LimitsComponent, LogComponent, StreamsComponent, WatchComponent, Watcher,
    Watching,
};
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
    let path = config_path(layers);
    // One command at a time: a second while the first is acted on waits.
    let (commands, mut received) = tokio::sync::mpsc::channel(1);
    // The configuration the running server started from, once one has.
    let mut ran: Option<LoadedTree> = None;
    let mut announced = false;
    let mut version_said = false;
    loop {
        // One reload task per running server: it reads this channel, and
        // `POST /api/reload` (which the app builds from the sending end)
        // writes to it.
        let (ask, asks) = tokio::sync::mpsc::channel(1);
        let launch = || Launch {
            config_path: path.clone(),
            logs: Some(logs.memory()),
            commands: Some(commands.clone()),
            reload: Some(ask.clone()),
            effective: None,
        };
        // What the files are BEFORE they are read: a save that lands while the
        // server starts is then a change at the first look, not one the
        // watcher took for what was loaded.
        let watcher = Watcher::new(layers);
        let started_from_file = match oxrtc_api::config::load_layers_tree(layers) {
            Ok(loaded) => match logs.prepare(&loaded.config.log) {
                // A file the log cannot be written to refuses the start, the
                // path named (MediaMTX does; go2rtc silently keeps no file).
                Err(error) => Err(error),
                Ok(prepared) => {
                    // The file's levels, layout and sinks first, so that every
                    // line after this one (the version's included, as go2rtc's)
                    // is written as the file asks.
                    prepared.commit();
                    if !version_said {
                        version_said = true;
                        tracing::info!(
                            version = VERSION,
                            platform = std::env::consts::OS,
                            arch = std::env::consts::ARCH,
                            "oxrtc"
                        );
                    }
                    for warning in &loaded.warnings {
                        tracing::warn!("config: {warning}");
                    }
                    start(loaded, launch()).await
                }
            },
            // A YAML error may quote the line it failed on.
            Err(error) => Err(format!("config: {}", oxrtc_core::spec::redact(&error.to_string()))),
        };
        let (loaded, app, view) = match (started_from_file, ran.take()) {
            (Ok(started), _) => started,
            (Err(error), None) => {
                tracing::error!("{error}");
                return 1;
            }
            (Err(error), Some(previous)) => {
                tracing::error!("{error}: starting again from the configuration that ran before");
                logs.apply(&previous.config.log);
                match start(previous, launch()).await {
                    Ok(started) => started,
                    Err(error) => {
                        tracing::error!("{error}");
                        return 1;
                    }
                }
            }
        };
        let reloading = CancellationToken::new();
        let reload_task = app.reload_handle().map(|handle| {
            let mut engine = Engine::new(layers.to_vec(), &loaded).with_view(view.clone());
            engine.register(Box::new(StreamsComponent::new(app.hub().clone())));
            engine.register(Box::new(LimitsComponent::new(app.hub().clone())));
            engine.register(Box::new(ApiSettingsComponent::new(app.api_settings()).with_onvif(app.onvif_guard())));
            let applier = logs.applier();
            engine.register(Box::new(LogComponent::new(Arc::new(move |section| {
                let prepared = applier.prepare(section)?;
                Ok(Box::new(move || {
                    prepared.commit();
                }) as reload::CommitLog)
            }))));
            // The watcher looks at the files the server was loaded from; its
            // settings are the file's, and a reload moves them.
            let (settings, current) = tokio::sync::watch::channel(reload::WatchSettings::of(&loaded.config.app));
            engine.register(Box::new(WatchComponent::new(settings)));
            let watching = Watching { watcher, settings: current };
            tokio::spawn(reload::serve(engine, asks, handle, Some(watching), reloading.clone()))
        });
        ran = Some(loaded);
        if !announced {
            announced = true;
            started();
        }
        let command = tokio::select! {
            () = stop.cancelled() => None,
            command = received.recv() => command,
        };
        tracing::info!("stopping");
        reloading.cancel();
        if let Some(task) = reload_task {
            let _ = task.await;
        }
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

/// Starts the server from `config` (its log levels and layout are in force:
/// the caller applied them); the configuration is handed back with the
/// running server.
async fn start(loaded: LoadedTree, mut launch: Launch) -> Result<(LoadedTree, App, EffectiveView), String> {
    let view = EffectiveView::new(loaded.effective());
    launch.effective = Some(view.clone());
    match App::start_with(&loaded.config, std::env::var_os("OXRTC_FFMPEG"), launch).await {
        Ok(app) => Ok((loaded, app, view)),
        Err(error) => Err(error.to_string()),
    }
}
