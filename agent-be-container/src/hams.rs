use hams::error::HamsError;
use hams::hams::config::HamsConfig;
use hams::hams::Hams;
use hams::probe::manual::Manual as ProbeManual;
use hams::watcher::{SecretWatcher, SecretWatcherHandle};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use tracing::info;

pub struct HamsHandle {
    hams: Hams,
    ready_probe: ProbeManual,
    ready: AtomicBool,
    secret_watcher_handle: Option<SecretWatcherHandle>,
}

impl HamsHandle {
    pub fn start(&mut self) -> Result<(), HamsError> {
        self.hams.start()
    }

    pub fn stop(&mut self) -> Result<(), HamsError> {
        self.hams.stop()
    }

    pub fn mark_ready(&self) {
        self.ready_probe.enable();
        self.ready.store(true, Ordering::Release);
    }

    pub fn mark_not_ready(&self) {
        self.ready_probe.disable();
        self.ready.store(false, Ordering::Release);
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn secret_watcher_handle(&self) -> Option<SecretWatcherHandle> {
        self.secret_watcher_handle.clone()
    }
}

pub fn init_hams(
    hams_port: u16,
    secret_watcher: Option<SecretWatcher>,
    ct: CancellationToken,
) -> Result<HamsHandle, HamsError> {
    let config = HamsConfig {
        name: env!("CARGO_PKG_NAME").to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        address: SocketAddr::from(([0, 0, 0, 0], hams_port)),
        ..Default::default()
    };

    info!(
        "Initializing HaMS for {} on {}",
        config.name, config.address
    );

    let mut hams = Hams::new(config);

    // Register initial liveness, readiness (starts false until boot completes), and startup probes
    let service_alive_probe = ProbeManual::new("agentrs-alive", true);
    hams.alive_insert(Arc::new(service_alive_probe));

    let service_ready_probe = ProbeManual::new("agentrs-ready", false);
    hams.ready_insert(Arc::new(service_ready_probe.clone()));

    let startup_probe = ProbeManual::new("agentrs-startup", true);
    hams.startup_insert(Arc::new(startup_probe));

    let secret_watcher_handle = match secret_watcher {
        Some(watcher) => Some(hams.register_secret_watcher(watcher)?),
        None => None,
    };

    hams.register_shutdown_closure(move || {
        info!("HaMS shutdown callback triggered, cancelling application token");
        ct.cancel();
    })?;

    Ok(HamsHandle {
        hams,
        ready_probe: service_ready_probe,
        ready: AtomicBool::new(false),
        secret_watcher_handle,
    })
}
