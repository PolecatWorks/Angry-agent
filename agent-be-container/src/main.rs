use agentrs_be::api::{create_prefixed_router, AppState};
use agentrs_be::auth::auth_middleware;
use agentrs_be::cli::{Cli, Commands, MigrationAction};
use agentrs_be::config::ServiceConfig;
use agentrs_be::error::{BootError, ConfigError};
use agentrs_be::hams::init_hams;
use agentrs_be::migrations::{rollback_migrations, run_migrations, MIGRATOR};
use agentrs_be::reload;
use agentrs_be::session_store::SessionStore;
use clap::Parser;
use hams::watcher::SecretWatcher;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing::{error, info, warn};

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,tower_http=debug".into()),
        )
        .init();

    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Migrate {
            action,
            config,
            secrets,
        } => tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(BootError::Runtime)
            .and_then(|rt| rt.block_on(run_migrate_cmd(action, &config, secrets.as_deref()))),
        Commands::Start { config, secrets } => run_start_cmd(&config, secrets.as_deref()),
    };

    if let Err(err) = result {
        error!("Fatal error: {err}");
        std::process::exit(1);
    }
}

fn load_service_config(
    config_path: &Path,
    secrets_path: Option<&Path>,
) -> Result<ServiceConfig, ConfigError> {
    info!("Loading configuration from {}", config_path.display());
    ServiceConfig::from_yaml_and_secrets(config_path, secrets_path)
}

async fn create_pg_pool_from_config(
    config: &ServiceConfig,
) -> Result<Option<sqlx::PgPool>, BootError> {
    let Some(db_cfg) = config.persistence.as_ref().and_then(|p| p.db.as_ref()) else {
        warn!("No database configuration present. Running without database pool.");
        return Ok(None);
    };

    let Some(conn_cfg) = db_cfg.connection.as_ref() else {
        warn!("No database connection URL configured. Running without database pool.");
        return Ok(None);
    };

    if conn_cfg.url.as_deref().is_none_or(|u| u.trim().is_empty()) {
        warn!("No database connection URL configured. Running without database pool.");
        return Ok(None);
    }

    let connect_options = conn_cfg.connect_options(db_cfg.role.as_deref())?;

    info!("Connecting to PostgreSQL database...");
    let pool = PgPoolOptions::new()
        .max_connections(db_cfg.pool_size)
        .min_connections(db_cfg.min_connections)
        .acquire_timeout(Duration::from_secs(db_cfg.acquire_timeout))
        .idle_timeout(Duration::from_secs(db_cfg.idle_timeout_seconds))
        .max_lifetime(Duration::from_secs(db_cfg.max_lifetime_seconds))
        .connect_with(connect_options)
        .await
        .map_err(BootError::DatabaseConnect)?;

    info!("Connected to PostgreSQL database successfully");
    Ok(Some(pool))
}

async fn run_migrate_cmd(
    action: MigrationAction,
    config: &Path,
    secrets: Option<&Path>,
) -> Result<(), BootError> {
    info!("Running migrate command with action: {:?}", action);
    let cfg = load_service_config(config, secrets)?;

    match action {
        MigrationAction::List => {
            for m in MIGRATOR.iter() {
                info!(
                    "Migration {}: {} ({:?})",
                    m.version, m.description, m.migration_type
                );
            }
            info!("Migration action list completed.");
        }
        MigrationAction::Apply => {
            let pool = create_pg_pool_from_config(&cfg)
                .await?
                .ok_or(BootError::DatabaseMissing)?;
            run_migrations(&pool).await?;
            info!("Migrations applied successfully.");
        }
        MigrationAction::Rollback => {
            let pool = create_pg_pool_from_config(&cfg)
                .await?
                .ok_or(BootError::DatabaseMissing)?;
            rollback_migrations(&pool).await?;
            info!("Migrations rolled back successfully.");
        }
    }

    Ok(())
}

fn run_start_cmd(config_path: &Path, secrets_path: Option<&Path>) -> Result<(), BootError> {
    // 1. Load & validate configuration
    let cfg = load_service_config(config_path, secrets_path)?;

    // Resolve ports from validated config
    let port: u16 = cfg.webservice.port()?;
    let hams_port: u16 = cfg.hams.port;

    // 2. Fail-fast initialize SecretWatcher before opening DB or binding HTTP when --secrets is set
    let (secret_watcher, secret_rx) = match secrets_path {
        Some(sec_dir) => {
            let watcher_cfg = cfg.secrets_watcher.to_watcher_config(sec_dir.to_path_buf());
            let watcher = SecretWatcher::new(watcher_cfg)?;
            let rx = watcher.subscribe();
            (Some(watcher), Some((sec_dir.to_path_buf(), rx)))
        }
        None => (None, None),
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(BootError::Runtime)?;

    let (listener, app, addr, pool) = rt.block_on(async {
        // 3. Connect PgPool (fatal if DB URL configured and connect fails)
        let pool = create_pg_pool_from_config(&cfg).await?;

        // 4. Run migrations (fatal on error)
        if let Some(ref p) = pool {
            let automigrate = cfg
                .persistence
                .as_ref()
                .and_then(|persist| persist.db.as_ref())
                .is_some_and(|db| db.automigrate);

            if automigrate {
                info!("Automigrate is enabled. Running migrations...");
                run_migrations(p).await?;
            }
        }

        // 5. Init stores, catalog, and router
        let store = SessionStore::new();
        let catalog = agentrs_be::catalog::FormCatalog::new();
        let state = AppState {
            store,
            catalog,
            pool: pool.clone(),
        };

        let cors = CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any);

        let prefix = &cfg.webservice.prefix;
        let mut app = create_prefixed_router(state, prefix)
            .layer(cors)
            .layer(TraceLayer::new_for_http());

        // Attach JWKS auth middleware when auth is configured
        if let Some(ref auth_cfg) = cfg.auth {
            let verifier = Arc::new(
                agentrs_be::auth::JwksVerifier::new(auth_cfg.clone()).map_err(|e| {
                    BootError::Config(agentrs_be::error::ConfigError::InvalidAuthConfig(
                        e.to_string(),
                    ))
                })?,
            );
            app = app
                .layer(axum::middleware::from_fn(auth_middleware))
                .layer(axum::Extension(verifier));
        }

        // 6. Bind TcpListener before starting HaMS or marking ready
        let addr = SocketAddr::from(([0, 0, 0, 0], port));
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|source| BootError::Bind { addr, source })?;

        Ok::<_, BootError>((listener, app, addr, pool))
    })?;

    // 7. Start HaMS & flip ready probe outside Tokio runtime (hams uses internal block_on)
    // only after all boot checks, migrations, and TCP bind succeed.
    let ct = CancellationToken::new();
    let mut hams = init_hams(hams_port, secret_watcher, ct.clone())?;
    hams.start()?;
    hams.mark_ready();
    info!(
        "HaMS health service running on port {hams_port} (/hams/alive, /hams/ready, /hams/startup)"
    );

    // 8. Spawn secret reload task on application runtime if --secrets was configured
    let reload_handle = match (secret_rx, hams.secret_watcher_handle()) {
        (Some((sec_dir, rx)), Some(watcher_handle)) => {
            let reload_ctx = reload::ReloadContext {
                config_path: config_path.to_path_buf(),
                secrets_dir: sec_dir,
                settings: cfg.secrets_watcher.clone(),
                pool,
                m2m_client: None,
            };
            let reload_ct = ct.clone();
            Some(rt.spawn(reload::run_reload_loop(
                reload_ctx,
                rx,
                watcher_handle,
                reload_ct,
            )))
        }
        _ => None,
    };

    // 9. Serve HTTP traffic with graceful shutdown tied to HaMS CancellationToken
    info!("🚀 agentrs-be-container starting on http://{}", addr);
    let serve_result = rt.block_on(async {
        let res = axum::serve(listener, app)
            .with_graceful_shutdown(ct.cancelled_owned())
            .await
            .map_err(BootError::Serve);
        if let Some(handle) = reload_handle {
            let _ = handle.await;
        }
        res
    });

    hams.mark_not_ready();
    if let Err(e) = hams.stop() {
        info!("HaMS stopped or already stopped: {e}");
    }

    serve_result
}
