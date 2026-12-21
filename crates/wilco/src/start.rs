//! Starting the engine and the address, shared by `wilco serve` and the app.
use std::time::Duration;
use wilco_core::{
    config, engines,
    gateway::{self, Gateway},
    machine, models,
    router::Engine,
};

pub struct Running {
    pub engine: Engine,
    pub gateway: Gateway,
    pub server: tiny_http::Server,
}

/// Claims the address first (so a second copy fails at once), then gets the
/// engine, starts it and waits until it answers.
pub fn start(
    cfg: &config::Config,
    run: &std::path::Path,
    on_progress: &mut dyn FnMut(u64, u64),
    on_note: &mut dyn FnMut(&str),
) -> Result<Running, String> {
    let m = machine::detect();
    let (gateway, server) = open(cfg)?;
    let (engine, _) = bring_up(cfg, &m, &gateway.routes, run, on_progress, on_note)?;
    Ok(Running {
        engine,
        gateway,
        server,
    })
}

/// Claims the address (so a second copy fails at once), with no models yet.
pub fn open(cfg: &config::Config) -> Result<(Gateway, tiny_http::Server), String> {
    let gateway = Gateway {
        port: cfg.gateway_port,
        key: cfg.key.clone(),
        routes: Default::default(),
        browse: Default::default(),
    };
    let server = gateway.listen().map_err(|e| {
        format!(
            "Could not open the address on port {}: {e}. Is Wilco already running?",
            cfg.gateway_port
        )
    })?;
    Ok((gateway, server))
}

/// Reads the models, starts the engine with them, waits until it answers, and
/// points the address at it. Used at start and after a model is added.
/// `run` holds the engine's preset and log.
pub fn bring_up(
    cfg: &config::Config,
    m: &machine::Machine,
    routes: &std::sync::RwLock<gateway::Routes>,
    run: &std::path::Path,
    on_progress: &mut dyn FnMut(u64, u64),
    on_note: &mut dyn FnMut(&str),
) -> Result<(Engine, Vec<models::LocalModel>), String> {
    let (mut list, notes) = models::import(cfg.preset.as_deref(), &cfg.models_dir, &|p| p.exists());
    // taken off the list by the user: the files stay, the engine leaves them out
    list.retain(|m| !cfg.hidden.contains(&m.id));
    for n in &notes {
        on_note(&format!("Skipped {n}"));
    }
    if list.is_empty() {
        return Err(format!(
            "No models found in {}. Get a small one with: wilco get talk (or put a GGUF model there).",
            cfg.models_dir.display()
        ));
    }
    let bin = engines::ensure_llama(m, on_progress)?;
    on_note("Starting the engine...");
    let mut engine = Engine::start(
        &bin,
        &list,
        run,
        wilco_core::router::Limits {
            sleep_minutes: cfg.sleep_minutes,
            models_at_once: cfg.models_at_once,
        },
    )?;
    engine.wait_healthy(Duration::from_secs(60))?;
    *routes.write().unwrap() = gateway::Routes {
        aliases: config::merged_aliases(cfg, models::default_aliases(m.class, &list)),
        ids: list.iter().map(|m| m.id.clone()).collect(),
        upstream: engine.port,
        upstream_key: engine.key.clone(),
        tts: bin.with_file_name(wilco_core::engines::bin("llama-tts")),
        models_dir: cfg.models_dir.clone(),
        voice: cfg
            .voice
            .as_deref()
            .and_then(|id| wilco_core::voices::chosen(&cfg.models_dir, id, cfg.speaker.as_deref())),
    };
    Ok((engine, list))
}
