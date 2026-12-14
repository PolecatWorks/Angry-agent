use crate::error::ConfigError;
use crate::reload::SecretsWatcherSettings;
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgConnectOptions;
use std::fs;
use std::path::Path;
use std::str::FromStr;
use url::Url;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ServiceConfig {
    pub webservice: WebServerConfig,
    #[serde(default)]
    pub auth: Option<AuthConfig>,
    #[serde(default)]
    pub persistence: Option<PersistenceConfig>,
    pub hams: HamsConfig,
    pub secrets_watcher: SecretsWatcherSettings,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct WebServerConfig {
    pub url: Url,
    pub prefix: String,
}

impl WebServerConfig {
    /// Extracts the TCP port from `webservice.url` using `Url::port_or_known_default()`,
    /// verifying that the scheme is `http` or `https` and a host is present.
    pub fn port(&self) -> Result<u16, ConfigError> {
        if !matches!(self.url.scheme(), "http" | "https") {
            return Err(ConfigError::InvalidWebServerUrl(self.url.to_string()));
        }
        if self.url.host_str().is_none_or(|h| h.is_empty()) {
            return Err(ConfigError::InvalidWebServerUrl(self.url.to_string()));
        }
        let port = self
            .url
            .port_or_known_default()
            .ok_or_else(|| ConfigError::InvalidWebServerPort(self.url.to_string()))?;
        if port == 0 {
            return Err(ConfigError::InvalidWebServerPort(self.url.to_string()));
        }
        Ok(port)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.port()?;
        if !self.prefix.is_empty() && self.prefix.trim().is_empty() {
            return Err(ConfigError::InvalidWebServerPrefix(
                "prefix cannot be whitespace-only".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AuthConfig {
    pub issuer_url: Url,
    pub jwks_url: Url,
    pub expected_audience: String,
    pub client_id: String,
    pub jwks_cache_ttl_seconds: u64,
    #[serde(default)]
    pub m2m_client_secret: Option<String>,
}

impl AuthConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !matches!(self.issuer_url.scheme(), "http" | "https") {
            return Err(ConfigError::InvalidAuthConfig(format!(
                "issuer_url must use http or https scheme: {}",
                self.issuer_url
            )));
        }
        if !matches!(self.jwks_url.scheme(), "http" | "https") {
            return Err(ConfigError::InvalidAuthConfig(format!(
                "jwks_url must use http or https scheme: {}",
                self.jwks_url
            )));
        }
        if self.expected_audience.trim().is_empty() {
            return Err(ConfigError::InvalidAuthConfig(
                "expected_audience cannot be empty".to_string(),
            ));
        }
        if self.client_id.trim().is_empty() {
            return Err(ConfigError::InvalidAuthConfig(
                "client_id cannot be empty".to_string(),
            ));
        }
        if self.jwks_cache_ttl_seconds == 0 {
            return Err(ConfigError::InvalidAuthConfig(
                "jwks_cache_ttl_seconds must be greater than 0".to_string(),
            ));
        }
        if let Some(ref secret) = self.m2m_client_secret {
            if secret.trim().is_empty() {
                return Err(ConfigError::InvalidAuthConfig(
                    "m2m_client_secret cannot be empty".to_string(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PersistenceConfig {
    pub db: Option<DbConfig>,
}

impl PersistenceConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if let Some(ref db) = self.db {
            db.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DbConfig {
    pub pool_size: u32,
    pub min_connections: u32,
    pub automigrate: bool,
    pub acquire_timeout: u64,
    pub idle_timeout_seconds: u64,
    pub max_lifetime_seconds: u64,
    #[serde(default)]
    pub role: Option<String>,
    pub connection: Option<DbConnectionConfig>,
}

impl DbConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.pool_size == 0 {
            return Err(ConfigError::InvalidDbConfig(
                "pool_size must be greater than 0".to_string(),
            ));
        }
        if self.min_connections > self.pool_size {
            return Err(ConfigError::InvalidDbConfig(
                "min_connections cannot exceed pool_size".to_string(),
            ));
        }
        if self.acquire_timeout == 0 {
            return Err(ConfigError::InvalidDbConfig(
                "acquire_timeout must be greater than 0".to_string(),
            ));
        }
        if self.idle_timeout_seconds == 0 {
            return Err(ConfigError::InvalidDbConfig(
                "idle_timeout_seconds must be greater than 0".to_string(),
            ));
        }
        if self.max_lifetime_seconds == 0 {
            return Err(ConfigError::InvalidDbConfig(
                "max_lifetime_seconds must be greater than 0".to_string(),
            ));
        }
        if let Some(ref role) = self.role {
            let trimmed = role.trim();
            if trimmed.is_empty()
                || !trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(ConfigError::InvalidDbConfig(
                    "database.role must be a non-empty PostgreSQL identifier (ASCII alphanumeric and '_')"
                        .to_string(),
                ));
            }
        }
        if let Some(ref conn) = self.connection {
            if let Some(ref url) = conn.url {
                if url.trim().is_empty() {
                    return Err(ConfigError::InvalidDbConfig(
                        "connection.url cannot be empty".to_string(),
                    ));
                }
                // Validate that connection options can be parsed cleanly at boot.
                conn.connect_options(self.role.as_deref())?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct DbConnectionConfig {
    pub url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl DbConnectionConfig {
    /// Builds `PgConnectOptions` by parsing `url` with `url::Url` so usernames and
    /// passwords containing special characters (`@`, `:`, `#`, `%`, `/`) are safely
    /// percent-encoded rather than interpolated into a raw string, and optionally
    /// sets the PostgreSQL startup `role` parameter (`SET ROLE <role>`).
    pub fn connect_options(&self, role: Option<&str>) -> Result<PgConnectOptions, ConfigError> {
        let raw_url = self
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ConfigError::InvalidDbConfig("connection.url is required".to_string())
            })?;

        let mut parsed = Url::parse(raw_url).map_err(|e| {
            ConfigError::InvalidDbConfig(format!("invalid connection.url '{raw_url}': {e}"))
        })?;

        if !matches!(parsed.scheme(), "postgres" | "postgresql") {
            return Err(ConfigError::InvalidDbConfig(format!(
                "connection.url must use postgres:// or postgresql:// scheme: {raw_url}"
            )));
        }

        if let Some(user) = self.username.as_deref().map(str::trim) {
            if user.is_empty() {
                return Err(ConfigError::InvalidDbConfig(
                    "connection.username cannot be empty".to_string(),
                ));
            }
            parsed.set_username(user).map_err(|_| {
                ConfigError::InvalidDbConfig("failed to set username on database URL".to_string())
            })?;
        }

        if let Some(pass) = self.password.as_deref().map(str::trim) {
            if pass.is_empty() {
                return Err(ConfigError::InvalidDbConfig(
                    "connection.password cannot be empty".to_string(),
                ));
            }
            parsed.set_password(Some(pass)).map_err(|_| {
                ConfigError::InvalidDbConfig("failed to set password on database URL".to_string())
            })?;
        }

        let mut opts = PgConnectOptions::from_str(parsed.as_str()).map_err(|e| {
            ConfigError::InvalidDbConfig(format!("invalid PostgreSQL connect options: {e}"))
        })?;

        if let Some(r) = role.map(str::trim).filter(|s| !s.is_empty()) {
            opts = opts.options([("role", r)]);
        }

        Ok(opts)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HamsConfig {
    pub url: Option<String>,
    pub port: u16,
    pub prefix: Option<String>,
}

impl HamsConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.port == 0 {
            return Err(ConfigError::InvalidHamsConfig(
                "hams.port must be greater than 0".to_string(),
            ));
        }
        Ok(())
    }
}

impl ServiceConfig {
    pub fn from_yaml_and_secrets(
        yaml_path: &Path,
        secrets_path: Option<&Path>,
    ) -> Result<Self, ConfigError> {
        let content = fs::read_to_string(yaml_path).map_err(|source| ConfigError::ReadFile {
            path: yaml_path.to_path_buf(),
            source,
        })?;
        let mut config: ServiceConfig =
            serde_yaml::from_str(&content).map_err(|source| ConfigError::ParseYaml {
                path: yaml_path.to_path_buf(),
                source,
            })?;

        // If secrets dir is specified, require it to exist and be a directory
        if let Some(sec_dir) = secrets_path {
            if !sec_dir.exists() || !sec_dir.is_dir() {
                return Err(ConfigError::InvalidSecretsDir {
                    path: sec_dir.to_path_buf(),
                });
            }
            config.load_secrets(sec_dir)?;
        }

        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.webservice.validate()?;
        if let Some(ref auth) = self.auth {
            auth.validate()?;
        }
        if let Some(ref persistence) = self.persistence {
            persistence.validate()?;
        }
        self.hams.validate()?;
        self.secrets_watcher.validate()?;
        Ok(())
    }

    fn load_secrets(&mut self, secrets_dir: &Path) -> Result<(), ConfigError> {
        // Look for persistence/db/connection/username and password
        let user_file = secrets_dir.join("persistence/db/connection/username");
        if user_file.exists() {
            let u = fs::read_to_string(&user_file).map_err(|source| ConfigError::ReadSecret {
                path: user_file,
                source,
            })?;
            let trimmed = u.trim().to_string();
            if trimmed.is_empty() {
                return Err(ConfigError::InvalidDbConfig(
                    "secret persistence/db/connection/username cannot be empty".to_string(),
                ));
            }
            if let Some(ref mut p) = self.persistence {
                if let Some(ref mut db) = p.db {
                    if let Some(ref mut conn) = db.connection {
                        conn.username = Some(trimmed);
                    }
                }
            }
        }

        let pass_file = secrets_dir.join("persistence/db/connection/password");
        if pass_file.exists() {
            let p_str =
                fs::read_to_string(&pass_file).map_err(|source| ConfigError::ReadSecret {
                    path: pass_file,
                    source,
                })?;
            let trimmed = p_str.trim().to_string();
            if trimmed.is_empty() {
                return Err(ConfigError::InvalidDbConfig(
                    "secret persistence/db/connection/password cannot be empty".to_string(),
                ));
            }
            if let Some(ref mut p) = self.persistence {
                if let Some(ref mut db) = p.db {
                    if let Some(ref mut conn) = db.connection {
                        conn.password = Some(trimmed);
                    }
                }
            }
        }

        let m2m_secret_file = secrets_dir.join("auth/m2m/client_secret");
        if m2m_secret_file.exists() {
            let s = fs::read_to_string(&m2m_secret_file).map_err(|source| {
                ConfigError::ReadSecret {
                    path: m2m_secret_file,
                    source,
                }
            })?;
            let trimmed = s.trim().to_string();
            if trimmed.is_empty() {
                return Err(ConfigError::InvalidAuthConfig(
                    "secret auth/m2m/client_secret cannot be empty".to_string(),
                ));
            }
            if let Some(ref mut auth) = self.auth {
                auth.m2m_client_secret = Some(trimmed);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use uuid::Uuid;

    fn temp_config_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("agentrs_be_test_{}_{}.yaml", name, Uuid::new_v4()))
    }

    fn base_secrets_watcher() -> SecretsWatcherSettings {
        SecretsWatcherSettings {
            name: "secrets".to_string(),
            debounce_ms: 250,
            poll_interval_seconds: 30,
            max_walk_depth: 16,
            transient_retry_delay_ms: 50,
            probe_timeout_seconds: 5,
            retry_initial_backoff_seconds: 2,
            retry_max_backoff_seconds: 60,
        }
    }

    fn base_db_config() -> DbConfig {
        DbConfig {
            pool_size: 10,
            min_connections: 1,
            automigrate: true,
            acquire_timeout: 5,
            idle_timeout_seconds: 300,
            max_lifetime_seconds: 1800,
            role: None,
            connection: Some(DbConnectionConfig {
                url: Some("postgresql://localhost:5432/agentdb".to_string()),
                username: None,
                password: None,
            }),
        }
    }

    fn base_service_config() -> ServiceConfig {
        ServiceConfig {
            webservice: WebServerConfig {
                url: Url::parse("http://0.0.0.0:8080/agent-be").unwrap(),
                prefix: "/api/angry-agent/v1".to_string(),
            },
            auth: None,
            persistence: None,
            hams: HamsConfig {
                url: Some("http://0.0.0.0:8079".to_string()),
                port: 8079,
                prefix: Some("hams".to_string()),
            },
            secrets_watcher: base_secrets_watcher(),
        }
    }

    #[test]
    fn webserver_port_parses_standard_and_path_suffixed_urls() {
        let cfg = WebServerConfig {
            url: Url::parse("http://0.0.0.0:8080").unwrap(),
            prefix: "/api".to_string(),
        };
        assert_eq!(cfg.port().unwrap(), 8080);

        let cfg_with_path = WebServerConfig {
            url: Url::parse("http://0.0.0.0:8080/agent-be").unwrap(),
            prefix: "/api/angry-agent/v1".to_string(),
        };
        assert_eq!(cfg_with_path.port().unwrap(), 8080);

        let cfg_https_with_query = WebServerConfig {
            url: Url::parse("https://api.example.com:8443/agent-be?debug=1#frag").unwrap(),
            prefix: "/api".to_string(),
        };
        assert_eq!(cfg_https_with_query.port().unwrap(), 8443);

        let cfg_ipv6 = WebServerConfig {
            url: Url::parse("http://[::]:9090/agent-be").unwrap(),
            prefix: "/api".to_string(),
        };
        assert_eq!(cfg_ipv6.port().unwrap(), 9090);

        let cfg_default_http = WebServerConfig {
            url: Url::parse("http://example.com/agent-be").unwrap(),
            prefix: "/api".to_string(),
        };
        assert_eq!(cfg_default_http.port().unwrap(), 80);

        let cfg_default_https = WebServerConfig {
            url: Url::parse("https://example.com/agent-be").unwrap(),
            prefix: "/api".to_string(),
        };
        assert_eq!(cfg_default_https.port().unwrap(), 443);
    }

    #[test]
    fn webserver_port_rejects_invalid_urls_and_ports() {
        let ftp_cfg = WebServerConfig {
            url: Url::parse("ftp://0.0.0.0:8080").unwrap(),
            prefix: "/api".to_string(),
        };
        assert!(matches!(
            ftp_cfg.port(),
            Err(ConfigError::InvalidWebServerUrl(_))
        ));

        let zero_port_cfg = WebServerConfig {
            url: Url::parse("http://0.0.0.0:0/agent-be").unwrap(),
            prefix: "/api".to_string(),
        };
        assert!(matches!(
            zero_port_cfg.port(),
            Err(ConfigError::InvalidWebServerPort(_))
        ));

        for unparseable_yaml in [
            "url: \"\"\nprefix: \"/api\"",
            "url: \"0.0.0.0:8080\"\nprefix: \"/api\"",
            "url: \"http://:8080/agent-be\"\nprefix: \"/api\"",
            "url: \"http://0.0.0.0:99999/agent-be\"\nprefix: \"/api\"",
            "url: \"http://0.0.0.0:notaport/agent-be\"\nprefix: \"/api\"",
            "prefix: \"/api\"",
            "url: \"http://0.0.0.0:8080\"",
        ] {
            assert!(
                serde_yaml::from_str::<WebServerConfig>(unparseable_yaml).is_err(),
                "expected YAML deserialization failure for {unparseable_yaml}"
            );
        }
    }

    #[test]
    fn validate_accepts_base_config() {
        let cfg = base_service_config();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn connect_options_safely_encodes_special_chars_and_applies_role() {
        let conn = DbConnectionConfig {
            url: Some("postgresql://db.internal:5432/angry_agent".to_string()),
            username: Some("db0_angry_agent_a\n".to_string()),
            password: Some("p@ss:w/rd#1%2?\n".to_string()),
        };

        let opts = conn
            .connect_options(Some("db0_angry_agent"))
            .expect("special characters in password must parse cleanly");

        assert_eq!(opts.get_host(), "db.internal");
        assert_eq!(opts.get_port(), 5432);
        assert_eq!(opts.get_database(), Some("angry_agent"));
        assert_eq!(opts.get_username(), "db0_angry_agent_a");
        let debug_repr = format!("{opts:?}");
        assert!(
            debug_repr.contains("db0_angry_agent"),
            "expected startup role option in connect options: {debug_repr}"
        );
    }

    #[test]
    fn validate_accepts_valid_jwks_auth_config() {
        let cfg = ServiceConfig {
            auth: Some(AuthConfig {
                issuer_url: Url::parse("http://keycloak.k8s/auth/realms/dev").unwrap(),
                jwks_url: Url::parse(
                    "http://keycloak.k8s/auth/realms/dev/protocol/openid-connect/certs",
                )
                .unwrap(),
                expected_audience: "angry-agent-api".to_string(),
                client_id: "angry-agent-api".to_string(),
                jwks_cache_ttl_seconds: 300,
                m2m_client_secret: None,
            }),
            ..base_service_config()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_rejects_invalid_auth_config() {
        let base_auth = AuthConfig {
            issuer_url: Url::parse("http://keycloak.k8s/auth/realms/dev").unwrap(),
            jwks_url: Url::parse(
                "http://keycloak.k8s/auth/realms/dev/protocol/openid-connect/certs",
            )
            .unwrap(),
            expected_audience: "angry-agent-api".to_string(),
            client_id: "angry-agent-api".to_string(),
            jwks_cache_ttl_seconds: 300,
            m2m_client_secret: None,
        };

        let cfg_bad_scheme = ServiceConfig {
            auth: Some(AuthConfig {
                issuer_url: Url::parse("ftp://keycloak.k8s/realm").unwrap(),
                ..base_auth.clone()
            }),
            ..base_service_config()
        };
        assert!(matches!(
            cfg_bad_scheme.validate(),
            Err(ConfigError::InvalidAuthConfig(_))
        ));

        let cfg_empty_aud = ServiceConfig {
            auth: Some(AuthConfig {
                expected_audience: " ".to_string(),
                ..base_auth.clone()
            }),
            ..base_service_config()
        };
        assert!(matches!(
            cfg_empty_aud.validate(),
            Err(ConfigError::InvalidAuthConfig(_))
        ));

        let cfg_zero_ttl = ServiceConfig {
            auth: Some(AuthConfig {
                jwks_cache_ttl_seconds: 0,
                ..base_auth
            }),
            ..base_service_config()
        };
        assert!(matches!(
            cfg_zero_ttl.validate(),
            Err(ConfigError::InvalidAuthConfig(_))
        ));
    }

    #[test]
    fn validate_rejects_invalid_db_hams_and_watcher_config() {
        let cfg_zero_pool = ServiceConfig {
            persistence: Some(PersistenceConfig {
                db: Some(DbConfig {
                    pool_size: 0,
                    ..base_db_config()
                }),
            }),
            ..base_service_config()
        };
        assert!(matches!(
            cfg_zero_pool.validate(),
            Err(ConfigError::InvalidDbConfig(_))
        ));

        let cfg_min_exceeds_max = ServiceConfig {
            persistence: Some(PersistenceConfig {
                db: Some(DbConfig {
                    pool_size: 2,
                    min_connections: 5,
                    ..base_db_config()
                }),
            }),
            ..base_service_config()
        };
        assert!(matches!(
            cfg_min_exceeds_max.validate(),
            Err(ConfigError::InvalidDbConfig(_))
        ));

        let cfg_zero_timeout = ServiceConfig {
            persistence: Some(PersistenceConfig {
                db: Some(DbConfig {
                    acquire_timeout: 0,
                    ..base_db_config()
                }),
            }),
            ..base_service_config()
        };
        assert!(matches!(
            cfg_zero_timeout.validate(),
            Err(ConfigError::InvalidDbConfig(_))
        ));

        let cfg_bad_role = ServiceConfig {
            persistence: Some(PersistenceConfig {
                db: Some(DbConfig {
                    role: Some("db0; DROP TABLE".to_string()),
                    ..base_db_config()
                }),
            }),
            ..base_service_config()
        };
        assert!(matches!(
            cfg_bad_role.validate(),
            Err(ConfigError::InvalidDbConfig(_))
        ));

        let cfg_empty_db_url = ServiceConfig {
            persistence: Some(PersistenceConfig {
                db: Some(DbConfig {
                    connection: Some(DbConnectionConfig {
                        url: Some("  ".to_string()),
                        ..Default::default()
                    }),
                    ..base_db_config()
                }),
            }),
            ..base_service_config()
        };
        assert!(matches!(
            cfg_empty_db_url.validate(),
            Err(ConfigError::InvalidDbConfig(_))
        ));

        let cfg_zero_hams_port = ServiceConfig {
            hams: HamsConfig {
                url: Some("http://0.0.0.0:8079".to_string()),
                port: 0,
                prefix: Some("hams".to_string()),
            },
            ..base_service_config()
        };
        assert!(matches!(
            cfg_zero_hams_port.validate(),
            Err(ConfigError::InvalidHamsConfig(_))
        ));

        let mut cfg_bad_watcher = base_service_config();
        cfg_bad_watcher.secrets_watcher.max_walk_depth = 0;
        assert!(matches!(
            cfg_bad_watcher.validate(),
            Err(ConfigError::InvalidSecretsWatcherConfig(_))
        ));
    }

    #[test]
    fn from_yaml_and_secrets_fails_fast_on_missing_or_invalid_yaml() {
        let missing = temp_config_path("missing");
        let err = ServiceConfig::from_yaml_and_secrets(&missing, None).unwrap_err();
        assert!(matches!(err, ConfigError::ReadFile { .. }));

        let invalid_yaml = temp_config_path("invalid");
        fs::write(&invalid_yaml, "webservice: [not: valid: yaml").unwrap();
        let err = ServiceConfig::from_yaml_and_secrets(&invalid_yaml, None).unwrap_err();
        let _ = fs::remove_file(&invalid_yaml);
        assert!(matches!(err, ConfigError::ParseYaml { .. }));
    }

    #[test]
    fn from_yaml_and_secrets_fails_fast_on_missing_or_non_directory_secrets_path() {
        let valid_yaml = temp_config_path("valid_for_secrets");
        fs::write(
            &valid_yaml,
            r#"
webservice:
  url: http://0.0.0.0:8080/agent-be
  prefix: "/api/angry-agent/v1"
hams:
  port: 8079
secrets_watcher:
  name: "secrets"
  debounce_ms: 250
  poll_interval_seconds: 30
  max_walk_depth: 16
  transient_retry_delay_ms: 50
  probe_timeout_seconds: 5
  retry_initial_backoff_seconds: 2
  retry_max_backoff_seconds: 60
"#,
        )
        .unwrap();

        let missing_dir =
            std::env::temp_dir().join(format!("nonexistent_secrets_{}", Uuid::new_v4()));
        let err =
            ServiceConfig::from_yaml_and_secrets(&valid_yaml, Some(&missing_dir)).unwrap_err();
        assert!(matches!(err, ConfigError::InvalidSecretsDir { .. }));

        // Passing a regular file instead of a directory must also fail fast
        let err_file =
            ServiceConfig::from_yaml_and_secrets(&valid_yaml, Some(&valid_yaml)).unwrap_err();
        let _ = fs::remove_file(&valid_yaml);
        assert!(matches!(err_file, ConfigError::InvalidSecretsDir { .. }));
    }

    #[test]
    fn from_yaml_and_secrets_loads_valid_yaml_and_trimmed_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let valid_yaml = tmp.path().join("config.yaml");
        let secrets_dir = tmp.path().join("secrets");
        fs::create_dir_all(secrets_dir.join("persistence/db/connection")).unwrap();
        fs::create_dir_all(secrets_dir.join("auth/m2m")).unwrap();
        fs::write(
            secrets_dir.join("persistence/db/connection/username"),
            "db0_angry_agent_a\n",
        )
        .unwrap();
        fs::write(
            secrets_dir.join("persistence/db/connection/password"),
            "p@ss:word#1\n",
        )
        .unwrap();
        fs::write(secrets_dir.join("auth/m2m/client_secret"), "m2m-s3cr3t\n").unwrap();

        fs::write(
            &valid_yaml,
            r#"
webservice:
  url: http://0.0.0.0:8080/agent-be
  prefix: "/api/angry-agent/v1"
auth:
  issuer_url: "http://keycloak.k8s/auth/realms/dev"
  jwks_url: "http://keycloak.k8s/auth/realms/dev/protocol/openid-connect/certs"
  expected_audience: "angry-agent-api"
  client_id: "angry-agent-api"
  jwks_cache_ttl_seconds: 300
persistence:
  db:
    pool_size: 10
    min_connections: 1
    automigrate: true
    acquire_timeout: 5
    idle_timeout_seconds: 300
    max_lifetime_seconds: 1800
    role: db0_angry_agent
    connection:
      url: postgresql://localhost:5432/agentdb
hams:
  url: http://0.0.0.0:8079
  port: 8079
  prefix: hams
secrets_watcher:
  name: "secrets"
  debounce_ms: 250
  poll_interval_seconds: 30
  max_walk_depth: 16
  transient_retry_delay_ms: 50
  probe_timeout_seconds: 5
  retry_initial_backoff_seconds: 2
  retry_max_backoff_seconds: 60
"#,
        )
        .unwrap();

        let cfg = ServiceConfig::from_yaml_and_secrets(&valid_yaml, Some(&secrets_dir))
            .expect("valid YAML and secrets should load and validate");
        assert_eq!(cfg.webservice.port().unwrap(), 8080);
        assert_eq!(cfg.webservice.prefix, "/api/angry-agent/v1");
        let db = cfg.persistence.unwrap().db.unwrap();
        assert_eq!(db.role.as_deref(), Some("db0_angry_agent"));
        let conn = db.connection.unwrap();
        assert_eq!(conn.username.as_deref(), Some("db0_angry_agent_a"));
        assert_eq!(conn.password.as_deref(), Some("p@ss:word#1"));
        assert_eq!(
            cfg.auth.unwrap().m2m_client_secret.as_deref(),
            Some("m2m-s3cr3t")
        );
    }

    #[test]
    fn chart_default_config_loads_and_validates() {
        let chart_cfg =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../charts/agent-be/configs/config.yaml");
        let cfg = ServiceConfig::from_yaml_and_secrets(&chart_cfg, None)
            .expect("charts/agent-be/configs/config.yaml must load and validate");
        assert_eq!(cfg.hams.port, 8079);
        assert_eq!(cfg.secrets_watcher.name, "secrets");
    }
}
