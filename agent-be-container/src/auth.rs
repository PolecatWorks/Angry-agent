use crate::config::AuthConfig;
use axum::{
    extract::Request,
    http::{header::AUTHORIZATION, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use jsonwebtoken::{
    decode, decode_header,
    jwk::{Jwk, JwkSet},
    Algorithm, DecodingKey, Validation,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::RwLock;
use url::Url;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("Bearer token required")]
    MissingBearerToken,
    #[error("Invalid or expired JWT token: {0}")]
    InvalidToken(String),
    #[error("Failed to fetch JWKS from identity provider: {0}")]
    JwksFetchFailed(String),
    #[error("Insufficient role: required '{required}'")]
    InsufficientRole { required: String },
    #[error("Failed to acquire M2M token: {0}")]
    M2mTokenFailed(String),
    #[error("Authentication is not configured")]
    NotConfigured,
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let status = match &self {
            AuthError::MissingBearerToken | AuthError::InvalidToken(_) => StatusCode::UNAUTHORIZED,
            AuthError::InsufficientRole { .. } => StatusCode::FORBIDDEN,
            AuthError::JwksFetchFailed(_)
            | AuthError::M2mTokenFailed(_)
            | AuthError::NotConfigured => StatusCode::SERVICE_UNAVAILABLE,
        };
        (status, Json(json!({ "error": self.to_string() }))).into_response()
    }
}

/// RFC 7519 `aud` claim can be either a single string or an array of strings.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Audience {
    Single(String),
    Multiple(Vec<String>),
}

impl Audience {
    pub fn contains(&self, expected: &str) -> bool {
        match self {
            Audience::Single(s) => s == expected,
            Audience::Multiple(list) => list.iter().any(|item| item == expected),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ClientRoles {
    #[serde(default)]
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AuthClaims {
    pub sub: String,
    pub iss: String,
    pub aud: Audience,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub preferred_username: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub resource_access: HashMap<String, ClientRoles>,
}

impl AuthClaims {
    pub fn has_client_role(&self, client_id: &str, role: &str) -> bool {
        self.resource_access
            .get(client_id)
            .is_some_and(|cr| cr.roles.iter().any(|r| r == role))
    }

    pub fn require_any_client_role(
        &self,
        client_id: &str,
        roles: &[&str],
    ) -> Result<(), AuthError> {
        if roles
            .iter()
            .any(|role| self.has_client_role(client_id, role))
        {
            Ok(())
        } else {
            Err(AuthError::InsufficientRole {
                required: roles.join(" | "),
            })
        }
    }
}

#[derive(Clone, Debug)]
pub struct AuthenticatedUser {
    pub user_id: String,
    pub user_name: String,
}

#[derive(Debug)]
struct CachedJwks {
    keys: JwkSet,
    fetched_at: Instant,
    static_override: bool,
}

#[derive(Debug, Clone)]
pub struct JwksVerifier {
    config: AuthConfig,
    http: reqwest::Client,
    cache: Arc<RwLock<Option<CachedJwks>>>,
}

impl JwksVerifier {
    pub fn new(config: AuthConfig) -> Result<Self, AuthError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| AuthError::JwksFetchFailed(e.to_string()))?;

        Ok(Self {
            config,
            http,
            cache: Arc::new(RwLock::new(None)),
        })
    }

    /// Creates a verifier backed by a static in-memory JWKS (for deterministic tests).
    pub fn with_static_jwks(config: AuthConfig, keys: JwkSet) -> Self {
        Self {
            config,
            http: reqwest::Client::new(),
            cache: Arc::new(RwLock::new(Some(CachedJwks {
                keys,
                fetched_at: Instant::now(),
                static_override: true,
            }))),
        }
    }

    pub fn client_id(&self) -> &str {
        &self.config.client_id
    }

    pub async fn verify_token(&self, token: &str) -> Result<AuthClaims, AuthError> {
        let header = decode_header(token)
            .map_err(|e| AuthError::InvalidToken(format!("Invalid JWT header: {e}")))?;

        let alg = header.alg;
        if !matches!(
            alg,
            Algorithm::RS256
                | Algorithm::RS384
                | Algorithm::RS512
                | Algorithm::ES256
                | Algorithm::ES384
        ) {
            return Err(AuthError::InvalidToken(format!(
                "Unsupported JWT signing algorithm: {alg:?}"
            )));
        }

        let jwk = self.resolve_jwk(header.kid.as_deref()).await?;
        let decoding_key = DecodingKey::from_jwk(&jwk)
            .map_err(|e| AuthError::InvalidToken(format!("Invalid JWK key material: {e}")))?;

        let mut validation = Validation::new(alg);
        validation.set_issuer(&[self.config.issuer_url.as_str().trim_end_matches('/')]);
        validation.set_audience(&[self.config.expected_audience.as_str()]);
        validation.validate_exp = true;
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);

        let token_data = decode::<AuthClaims>(token, &decoding_key, &validation)
            .map_err(|e| AuthError::InvalidToken(e.to_string()))?;

        if token_data.claims.sub.trim().is_empty() {
            return Err(AuthError::InvalidToken(
                "Bearer token has empty subject claim".to_string(),
            ));
        }

        Ok(token_data.claims)
    }

    async fn resolve_jwk(&self, kid: Option<&str>) -> Result<Jwk, AuthError> {
        let ttl = Duration::from_secs(self.config.jwks_cache_ttl_seconds);

        {
            let guard = self.cache.read().await;
            if let Some(cached) = guard.as_ref() {
                let fresh = cached.static_override || cached.fetched_at.elapsed() < ttl;
                if fresh {
                    if let Some(jwk) = select_jwk(&cached.keys, kid) {
                        return Ok(jwk);
                    }
                    if cached.static_override {
                        return Err(AuthError::InvalidToken(
                            "No matching JWK key found for token kid".to_string(),
                        ));
                    }
                }
            }
        }

        let refreshed = self.fetch_jwks().await?;
        let selected = select_jwk(&refreshed, kid).ok_or_else(|| {
            AuthError::InvalidToken("No matching JWK key found after JWKS refresh".to_string())
        })?;

        let mut guard = self.cache.write().await;
        *guard = Some(CachedJwks {
            keys: refreshed,
            fetched_at: Instant::now(),
            static_override: false,
        });

        Ok(selected)
    }

    async fn fetch_jwks(&self) -> Result<JwkSet, AuthError> {
        let resp = self
            .http
            .get(self.config.jwks_url.clone())
            .send()
            .await
            .map_err(|e| AuthError::JwksFetchFailed(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(AuthError::JwksFetchFailed(format!(
                "JWKS endpoint returned HTTP {}",
                resp.status()
            )));
        }

        resp.json::<JwkSet>()
            .await
            .map_err(|e| AuthError::JwksFetchFailed(format!("Invalid JWKS JSON: {e}")))
    }
}

fn select_jwk(jwks: &JwkSet, kid: Option<&str>) -> Option<Jwk> {
    if let Some(kid_val) = kid {
        jwks.find(kid_val).cloned()
    } else if jwks.keys.len() == 1 {
        jwks.keys.first().cloned()
    } else {
        None
    }
}

fn required_roles_for_request(method: &Method, path: &str) -> &'static [&'static str] {
    if path.contains("/agents") && matches!(*method, Method::POST | Method::PUT | Method::DELETE) {
        &["agent:create", "agent:admin"]
    } else if path.contains("/threads") && *method == Method::DELETE {
        &["agent:admin"]
    } else {
        &["agent:execute", "agent:create", "agent:admin"]
    }
}

pub async fn auth_middleware(mut request: Request, next: Next) -> Response {
    let path = request.uri().path().to_string();

    // Health checks remain public without authentication
    if path == "/health" || path.ends_with("/health") {
        return next.run(request).await;
    }

    // CORS preflight requests bypass auth
    if request.method() == Method::OPTIONS {
        return next.run(request).await;
    }

    let verifier = match request.extensions().get::<Arc<JwksVerifier>>().cloned() {
        Some(v) => v,
        None => return AuthError::NotConfigured.into_response(),
    };

    let token = match request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| {
            h.strip_prefix("Bearer ")
                .or_else(|| h.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(t) => t.to_string(),
        None => return AuthError::MissingBearerToken.into_response(),
    };

    let claims = match verifier.verify_token(&token).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("JWT verification failed: {e}");
            return e.into_response();
        }
    };

    let required_roles = required_roles_for_request(request.method(), &path);
    if let Err(e) = claims.require_any_client_role(verifier.client_id(), required_roles) {
        return e.into_response();
    }

    let user_name = claims
        .name
        .clone()
        .or_else(|| claims.preferred_username.clone())
        .or_else(|| claims.email.clone())
        .unwrap_or_else(|| claims.sub.clone());

    request.extensions_mut().insert(AuthenticatedUser {
        user_id: claims.sub.clone(),
        user_name,
    });
    request.extensions_mut().insert(claims);

    next.run(request).await
}

/// Reusable OAuth2 `client_credentials` token client for M2M service account (`angry-agent-sa`).
#[derive(Debug, Clone)]
pub struct M2mTokenClient {
    token_url: Url,
    client_id: String,
    client_secret: Arc<arc_swap::ArcSwap<String>>,
    scope: Option<String>,
    http: reqwest::Client,
    cached: Arc<RwLock<Option<(String, Instant)>>>,
}

#[derive(Debug, Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    expires_in: u64,
}

impl M2mTokenClient {
    pub fn new(
        token_url: Url,
        client_id: String,
        client_secret: String,
        scope: Option<String>,
    ) -> Result<Self, AuthError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| AuthError::M2mTokenFailed(e.to_string()))?;

        Ok(Self {
            token_url,
            client_id,
            client_secret: Arc::new(arc_swap::ArcSwap::from_pointee(client_secret)),
            scope,
            http,
            cached: Arc::new(RwLock::new(None)),
        })
    }

    pub async fn update_client_secret(&self, new_secret: String) {
        self.client_secret.store(Arc::new(new_secret));
        let mut guard = self.cached.write().await;
        *guard = None;
    }

    pub async fn get_token(&self) -> Result<String, AuthError> {
        {
            let guard = self.cached.read().await;
            if let Some((token, expires_at)) = guard.as_ref() {
                if Instant::now() < *expires_at {
                    return Ok(token.clone());
                }
            }
        }

        let current_secret = (**self.client_secret.load()).clone();
        let mut form = vec![
            ("grant_type", "client_credentials".to_string()),
            ("client_id", self.client_id.clone()),
            ("client_secret", current_secret),
        ];
        if let Some(scope) = &self.scope {
            form.push(("scope", scope.clone()));
        }

        let resp = self
            .http
            .post(self.token_url.clone())
            .form(&form)
            .send()
            .await
            .map_err(|e| AuthError::M2mTokenFailed(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(AuthError::M2mTokenFailed(format!(
                "Token endpoint returned HTTP {}",
                resp.status()
            )));
        }

        let payload = resp
            .json::<TokenEndpointResponse>()
            .await
            .map_err(|e| AuthError::M2mTokenFailed(e.to_string()))?;

        let refresh_margin = payload.expires_in.saturating_sub(30).max(1);
        let expires_at = Instant::now() + Duration::from_secs(refresh_margin);

        let mut guard = self.cached.write().await;
        *guard = Some((payload.access_token.clone(), expires_at));

        Ok(payload.access_token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use jsonwebtoken::{encode, EncodingKey, Header};
    use rsa::pkcs8::EncodePrivateKey;
    use rsa::traits::PublicKeyParts;
    use rsa::{RsaPrivateKey, RsaPublicKey};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_auth_config() -> AuthConfig {
        AuthConfig {
            issuer_url: Url::parse("http://keycloak.k8s/auth/realms/dev").unwrap(),
            jwks_url: Url::parse(
                "http://keycloak.k8s/auth/realms/dev/protocol/openid-connect/certs",
            )
            .unwrap(),
            expected_audience: "angry-agent-api".to_string(),
            client_id: "angry-agent-api".to_string(),
            jwks_cache_ttl_seconds: 300,
            m2m_client_secret: None,
        }
    }

    fn generate_test_rsa_keypair(kid: &str) -> (EncodingKey, JwkSet) {
        let mut rng = rand::thread_rng();
        let priv_key = RsaPrivateKey::new(&mut rng, 2048).unwrap();
        let pub_key = RsaPublicKey::from(&priv_key);
        let pem = priv_key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap();
        let encoding_key = EncodingKey::from_rsa_pem(pem.as_bytes()).unwrap();

        let n = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pub_key.n().to_bytes_be());
        let e = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pub_key.e().to_bytes_be());

        let jwks: JwkSet = serde_json::from_value(json!({
            "keys": [{
                "kty": "RSA",
                "kid": kid,
                "use": "sig",
                "alg": "RS256",
                "n": n,
                "e": e
            }]
        }))
        .unwrap();
        (encoding_key, jwks)
    }

    fn sign_test_token(
        key: &EncodingKey,
        kid: &str,
        aud: &[&str],
        roles: &[&str],
        exp_offset_secs: i64,
    ) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let claims = json!({
            "sub": "user-123",
            "iss": "http://keycloak.k8s/auth/realms/dev",
            "aud": aud,
            "exp": now + exp_offset_secs,
            "preferred_username": "alice",
            "resource_access": {
                "angry-agent-api": { "roles": roles }
            }
        });
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(kid.to_string());
        encode(&header, &claims, key).unwrap()
    }

    #[tokio::test]
    async fn jwks_verifier_validates_signature_audience_expiry_and_roles() {
        let cfg = test_auth_config();
        let (key, jwks) = generate_test_rsa_keypair("angry-kid-1");
        let verifier = JwksVerifier::with_static_jwks(cfg, jwks);

        let valid_jwt = sign_test_token(
            &key,
            "angry-kid-1",
            &["angry-agent-api"],
            &["agent:execute"],
            300,
        );
        let claims = verifier.verify_token(&valid_jwt).await.unwrap();
        assert_eq!(claims.sub, "user-123");
        assert!(claims.has_client_role("angry-agent-api", "agent:execute"));
        assert!(!claims.has_client_role("angry-agent-api", "agent:admin"));

        let expired_jwt = sign_test_token(
            &key,
            "angry-kid-1",
            &["angry-agent-api"],
            &["agent:execute"],
            -120,
        );
        assert!(matches!(
            verifier.verify_token(&expired_jwt).await,
            Err(AuthError::InvalidToken(_))
        ));

        let wrong_aud_jwt =
            sign_test_token(&key, "angry-kid-1", &["other-api"], &["agent:execute"], 300);
        assert!(matches!(
            verifier.verify_token(&wrong_aud_jwt).await,
            Err(AuthError::InvalidToken(_))
        ));
    }

    #[tokio::test]
    async fn m2m_token_client_rotates_secret_and_invalidates_cache() {
        use axum::{routing::post, Form, Json, Router};
        use std::collections::HashMap;
        use tokio::net::TcpListener;

        async fn token_handler(
            Form(params): Form<HashMap<String, String>>,
        ) -> Json<serde_json::Value> {
            let secret = params.get("client_secret").cloned().unwrap_or_default();
            Json(json!({
                "access_token": format!("tok-{secret}"),
                "expires_in": 3600
            }))
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route("/token", post(token_handler));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let token_url = Url::parse(&format!("http://{addr}/token")).unwrap();
        let client = M2mTokenClient::new(
            token_url,
            "angry-agent-sa".to_string(),
            "secret-v1".to_string(),
            None,
        )
        .unwrap();

        let first = client.get_token().await.unwrap();
        assert_eq!(first, "tok-secret-v1");
        // Cached hit
        let cached = client.get_token().await.unwrap();
        assert_eq!(cached, "tok-secret-v1");

        // Rotate secret -> invalidates cache and uses secret-v2
        client.update_client_secret("secret-v2".to_string()).await;
        let rotated = client.get_token().await.unwrap();
        assert_eq!(rotated, "tok-secret-v2");

        server.abort();
    }
}
