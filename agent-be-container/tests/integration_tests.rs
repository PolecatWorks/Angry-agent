use axum::http::StatusCode;
use axum_test::TestServer;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;

async fn try_test_db_pool() -> Option<sqlx::PgPool> {
    let url = std::env::var("DATABASE_URL").ok()?;
    PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(2))
        .connect(&url)
        .await
        .ok()
}

#[tokio::test]
async fn test_full_agentrs_form_workflow() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: None,
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    // 1. Check health
    let resp = server.get("/health").await;
    assert_eq!(resp.status_code(), StatusCode::OK);
    let health_json: serde_json::Value = resp.json();
    assert_eq!(health_json["container"], "agentrs-be-container");

    // Check catalog endpoints
    let forms_resp = server.get("/api/forms").await;
    assert_eq!(forms_resp.status_code(), StatusCode::OK);
    let forms_json: serde_json::Value = forms_resp.json();
    assert!(forms_json["forms"].as_array().unwrap().len() >= 2);

    let single_form = server.get("/api/forms/vendor_onboarding_v2").await;
    assert_eq!(single_form.status_code(), StatusCode::OK);

    // 2. Register Form
    let register_resp = server
        .post("/api/form/register")
        .add_header("X-User-ID", "test-user-1")
        .json(&json!({
            "thread_id": "thread-abc-123",
            "form_id": "vendor_onboarding_v2",
            "json_schema": {
                "type": "object",
                "properties": {
                    "companyName": { "type": "string" },
                    "vatNumber": { "type": "string" }
                }
            },
            "initial_data": {
                "companyName": "Acme Corp",
                "vatNumber": ""
            }
        }))
        .await;
    assert_eq!(register_resp.status_code(), StatusCode::OK);

    // 3. Sync Human Edits
    let sync_resp = server
        .post("/api/form/sync")
        .add_header("X-User-ID", "test-user-1")
        .json(&json!({
            "thread_id": "thread-abc-123",
            "patches": [
                { "op": "replace", "path": "/companyName", "value": "Acme Global Industries" }
            ],
            "validation_errors": {},
            "focused_field": "/companyName"
        }))
        .await;
    assert_eq!(sync_resp.status_code(), StatusCode::OK);

    // 4. Verify thread state
    let get_thread = server.get("/api/threads/thread-abc-123").await;
    assert_eq!(get_thread.status_code(), StatusCode::OK);
    let thread_json: serde_json::Value = get_thread.json();
    assert_eq!(
        thread_json["session"]["active_form"]["current_data"]["companyName"],
        "Acme Global Industries"
    );
    assert_eq!(
        thread_json["session"]["active_form"]["focused_field"],
        "/companyName"
    );
}

#[tokio::test]
async fn test_sample_vendor_onboarding_form_and_agent_run() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: None,
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    let vendor_form_str = include_str!("sample_forms/vendor_onboarding_v2.json");
    let vendor_form: Value = serde_json::from_str(vendor_form_str).unwrap();

    let thread_id = "thread-vendor-999";
    let user_id = "user-procurement";

    // Register vendor form
    let reg_resp = server
        .post("/api/form/register")
        .add_header("X-User-ID", user_id)
        .json(&json!({
            "thread_id": thread_id,
            "form_id": vendor_form["form_id"],
            "json_schema": vendor_form["json_schema"],
            "initial_data": vendor_form["initial_data"],
        }))
        .await;
    assert_eq!(reg_resp.status_code(), StatusCode::OK);

    // Run agent with instruction to populate UK VAT defaults
    let run_resp = server
        .post("/api/agent/run")
        .add_header("X-User-ID", user_id)
        .json(&json!({
            "thread_id": thread_id,
            "run_id": "run-001",
            "message": "Populate standard UK VAT defaults"
        }))
        .await;
    assert_eq!(run_resp.status_code(), StatusCode::OK);

    let sse_text = run_resp.text();
    // Validate that AG-UI events were emitted in the SSE response
    assert!(sse_text.contains("RUN_STARTED"));
    assert!(sse_text.contains("STATE_DELTA"));
    assert!(sse_text.contains("RUN_FINISHED"));
    assert!(sse_text.contains("GB987654321"));

    // Check that thread's active form received the state patch
    let thread_resp = server.get(&format!("/api/threads/{thread_id}")).await;
    let thread_json: Value = thread_resp.json();
    assert_eq!(
        thread_json["session"]["active_form"]["current_data"]["vatNumber"],
        "GB987654321"
    );
}

#[tokio::test]
async fn test_sample_expense_claim_form_switch_and_submission() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: None,
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    let expense_form_str = include_str!("sample_forms/expense_claim_v1.json");
    let expense_form: Value = serde_json::from_str(expense_form_str).unwrap();

    let thread_id = "thread-expense-555";
    let user_id = "user-finance";

    // 1. Register expense claim form
    let reg_resp = server
        .post("/api/form/register")
        .add_header("X-User-ID", user_id)
        .json(&json!({
            "thread_id": thread_id,
            "form_id": expense_form["form_id"],
            "json_schema": expense_form["json_schema"],
            "initial_data": expense_form["initial_data"],
        }))
        .await;
    assert_eq!(reg_resp.status_code(), StatusCode::OK);

    // 2. Instruct agent to switch form
    let switch_resp = server
        .post("/api/agent/run")
        .add_header("X-User-ID", user_id)
        .json(&json!({
            "thread_id": thread_id,
            "message": "Switch to vendor onboarding form"
        }))
        .await;
    assert_eq!(switch_resp.status_code(), StatusCode::OK);
    let switch_sse = switch_resp.text();
    assert!(switch_sse.contains("LOAD_MFE"));
    assert!(switch_sse.contains("vendor_onboarding_v2"));

    // 3. Request form submission (commit guardrail test)
    let submit_resp = server
        .post("/api/agent/run")
        .add_header("X-User-ID", user_id)
        .json(&json!({
            "thread_id": thread_id,
            "message": "Submit the form now"
        }))
        .await;
    assert_eq!(submit_resp.status_code(), StatusCode::OK);
    let submit_sse = submit_resp.text();
    assert!(submit_sse.contains("REQUEST_SUBMIT_APPROVAL"));
}

#[test]
fn test_hams_health_and_probes() {
    let mut hams = agentrs_be::hams::init_hams(
        8077,
        None,
        tokio_util::sync::CancellationToken::new(),
    )
    .expect("Failed to initialize HaMS");
    assert!(
        !hams.is_ready(),
        "HaMS ready probe must start false until boot completes"
    );
    hams.start().expect("Failed to start HaMS");
    hams.mark_ready();
    assert!(hams.is_ready(), "HaMS ready probe should flip to true");
    hams.mark_not_ready();
    assert!(
        !hams.is_ready(),
        "HaMS ready probe should flip back to false"
    );
    hams.stop().expect("Failed to stop HaMS");
}

#[tokio::test]
async fn test_user_settings_api() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let pool = try_test_db_pool().await;
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: pool.clone(),
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    // 1. Get user settings
    let resp = server
        .get("/api/user/settings")
        .add_header("X-User-ID", "test-settings-user")
        .await;
    assert_eq!(resp.status_code(), StatusCode::OK);
    let initial_json: serde_json::Value = resp.json();
    assert!(initial_json.get("learning_mode_enabled").is_some());

    // 2. Put user settings
    let put_resp = server
        .put("/api/user/settings")
        .add_header("X-User-ID", "test-settings-user")
        .json(&json!({
            "learning_mode_enabled": true
        }))
        .await;
    assert_eq!(put_resp.status_code(), StatusCode::OK);
    let put_json: serde_json::Value = put_resp.json();
    assert_eq!(put_json["status"], "updated");

    // 3. Verify get reflects update if db is connected
    if pool.is_some() {
        let resp_after = server
            .get("/api/user/settings")
            .add_header("X-User-ID", "test-settings-user")
            .await;
        assert_eq!(resp_after.status_code(), StatusCode::OK);
        let after_json: serde_json::Value = resp_after.json();
        assert_eq!(
            after_json.get("learning_mode_enabled").unwrap(),
            &json!(true)
        );
    }
}

#[tokio::test]
async fn test_thread_crud_lifecycle() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let pool = try_test_db_pool().await;
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: pool.clone(),
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    let user_id = "test-thread-crud-user";
    let thread_id = "test-thread-uuid-1";

    if let Some(ref p) = pool {
        // Seed a thread directly in db for test
        let _ = sqlx::query(
            "INSERT INTO threads (thread_id, user_id, title, color) VALUES ($1, $2, $3, $4) ON CONFLICT (thread_id) DO UPDATE SET title = EXCLUDED.title"
        )
        .bind(thread_id)
        .bind(user_id)
        .bind("Original Title")
        .bind("#123456")
        .execute(p)
        .await;

        // 1. List threads
        let list_resp = server
            .get("/api/threads")
            .add_header("X-User-ID", user_id)
            .await;
        assert_eq!(list_resp.status_code(), StatusCode::OK);
        let list_json: serde_json::Value = list_resp.json();
        assert!(list_json.get("threads").is_some());

        // 2. Update thread
        let update_resp = server
            .put(&format!("/api/threads/{thread_id}"))
            .add_header("X-User-ID", user_id)
            .json(&json!({
                "title": "Updated Thread Title",
                "color": "#abcdef"
            }))
            .await;
        assert_eq!(update_resp.status_code(), StatusCode::OK);
        let update_json: serde_json::Value = update_resp.json();
        assert_eq!(update_json["status"], "updated");

        // 3. Delete thread
        let delete_resp = server
            .delete(&format!("/api/threads/{thread_id}"))
            .add_header("X-User-ID", user_id)
            .await;
        assert_eq!(delete_resp.status_code(), StatusCode::OK);
        let delete_json: serde_json::Value = delete_resp.json();
        assert_eq!(delete_json["status"], "deleted");

        // 4. Delete again should return 404
        let delete_again = server
            .delete(&format!("/api/threads/{thread_id}"))
            .add_header("X-User-ID", user_id)
            .await;
        assert_eq!(delete_again.status_code(), StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn test_thread_history_and_visualizations_api() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let pool = try_test_db_pool().await;
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: pool.clone(),
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    let user_id = "test-vis-user";
    let thread_id = "test-thread-vis-1";

    if let Some(ref p) = pool {
        let _ = sqlx::query(
            "INSERT INTO threads (thread_id, user_id, title, color) VALUES ($1, $2, $3, $4) ON CONFLICT (thread_id) DO NOTHING"
        )
        .bind(thread_id)
        .bind(user_id)
        .bind("Vis Thread")
        .bind("#ff00ff")
        .execute(p)
        .await;

        let vis_id = uuid::Uuid::new_v4();
        let _ = sqlx::query(
            r#"
            INSERT INTO visualizations (id, thread_id, mfe, component, content, description, order_index, name, pin_to_pane)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            "#
        )
        .bind(vis_id)
        .bind(thread_id)
        .bind("mfe-form")
        .bind("FormComponent")
        .bind(json!({ "field": "value" }))
        .bind("Sample Description")
        .bind(0)
        .bind("Test Vis")
        .bind(true)
        .execute(p)
        .await;
    }

    // 1. Get visualizations
    let vis_resp = server
        .get(&format!("/api/threads/{thread_id}/visualizations"))
        .add_header("X-User-ID", user_id)
        .await;
    assert_eq!(vis_resp.status_code(), StatusCode::OK);
    let vis_json: serde_json::Value = vis_resp.json();
    assert!(vis_json.get("visualizations").is_some());

    // 2. Get history
    let hist_resp = server
        .get(&format!("/api/threads/{thread_id}/history"))
        .add_header("X-User-ID", user_id)
        .await;
    assert_eq!(hist_resp.status_code(), StatusCode::OK);
    let hist_json: serde_json::Value = hist_resp.json();
    assert!(hist_json.get("thread").is_some());
    assert!(hist_json.get("messages").is_some());
    assert!(hist_json.get("visualizations").is_some());
}

#[tokio::test]
async fn test_chat_endpoint_lifecycle() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let pool = try_test_db_pool().await;
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool,
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    let user_id = "test-chat-user";
    let thread_id = format!("test-chat-thread-{}", uuid::Uuid::new_v4());

    // 1. Send chat message
    let resp = server
        .post("/api/chat")
        .add_header("X-User-ID", user_id)
        .json(&json!({
            "thread_id": thread_id,
            "message": "Hello from integration test"
        }))
        .await;
    assert_eq!(resp.status_code(), StatusCode::ACCEPTED);
    let json_body: serde_json::Value = resp.json();
    assert_eq!(json_body["thread_id"], thread_id);
    assert_eq!(json_body["status"], "processing");
}

#[tokio::test]
async fn test_agent_definitions_crud() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let pool = try_test_db_pool().await;
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: pool.clone(),
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    // 1. Create agent
    let create_resp = server
        .post("/api/agents")
        .json(&json!({
            "name": "Integration Test Agent",
            "content": "You are a test agent definition."
        }))
        .await;
    assert_eq!(create_resp.status_code(), StatusCode::CREATED);
    let create_json: serde_json::Value = create_resp.json();
    let agent_id = create_json["id"].as_str().unwrap().to_string();
    assert_eq!(create_json["name"], "Integration Test Agent");

    // Only verify DB-dependent operations if database connection is available
    if pool.is_some() {
        // 2. List agents
        let list_resp = server.get("/api/agents").await;
        assert_eq!(list_resp.status_code(), StatusCode::OK);
        let list_json: serde_json::Value = list_resp.json();
        assert!(list_json
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == agent_id));

        // 3. Update agent
        let update_resp = server
            .put(&format!("/api/agents/{agent_id}"))
            .json(&json!({
                "name": "Updated Agent Name",
                "content": "Updated content"
            }))
            .await;
        assert_eq!(update_resp.status_code(), StatusCode::OK);
        let update_json: serde_json::Value = update_resp.json();
        assert_eq!(update_json["name"], "Updated Agent Name");

        // 4. Delete agent
        let delete_resp = server.delete(&format!("/api/agents/{agent_id}")).await;
        assert_eq!(delete_resp.status_code(), StatusCode::OK);
        let delete_json: serde_json::Value = delete_resp.json();
        assert_eq!(delete_json["status"], "deleted");

        // 5. Delete again should return 404
        let delete_again = server.delete(&format!("/api/agents/{agent_id}")).await;
        assert_eq!(delete_again.status_code(), StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn test_prefixed_routing_and_auth_middleware() {
    use agentrs_be::auth::{auth_middleware, JwksVerifier};
    use agentrs_be::config::AuthConfig;
    use base64::Engine;
    use jsonwebtoken::{encode, jwk::JwkSet, Algorithm, EncodingKey, Header};
    use rsa::pkcs8::EncodePrivateKey;
    use rsa::traits::PublicKeyParts;
    use rsa::{RsaPrivateKey, RsaPublicKey};
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    let mut rng = rand::thread_rng();
    let priv_key = RsaPrivateKey::new(&mut rng, 2048).unwrap();
    let pub_key = RsaPublicKey::from(&priv_key);
    let pem = priv_key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap();
    let enc_key = EncodingKey::from_rsa_pem(pem.as_bytes()).unwrap();
    let jwks: JwkSet = serde_json::from_value(json!({
        "keys": [{
            "kty": "RSA",
            "kid": "angry-int-kid",
            "use": "sig",
            "alg": "RS256",
            "n": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pub_key.n().to_bytes_be()),
            "e": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pub_key.e().to_bytes_be()),
        }]
    }))
    .unwrap();

    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: None,
    };

    let auth_config = AuthConfig {
        issuer_url: url::Url::parse("http://keycloak.k8s/auth/realms/dev").unwrap(),
        jwks_url: url::Url::parse(
            "http://keycloak.k8s/auth/realms/dev/protocol/openid-connect/certs",
        )
        .unwrap(),
        expected_audience: "angry-agent-api".to_string(),
        client_id: "angry-agent-api".to_string(),
        jwks_cache_ttl_seconds: 300,
        m2m_client_secret: None,
    };
    let verifier = Arc::new(JwksVerifier::with_static_jwks(auth_config, jwks));

    let app = agentrs_be::api::create_prefixed_router(state, "/api/angry-agent/v1")
        .layer(axum::middleware::from_fn(auth_middleware))
        .layer(axum::Extension(verifier));

    let server = TestServer::new(app).unwrap();

    let sign = |roles: &[&str]| {
        let exp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 300;
        let claims = json!({
            "sub": "user-123",
            "iss": "http://keycloak.k8s/auth/realms/dev",
            "aud": ["angry-agent-api"],
            "exp": exp,
            "preferred_username": "alice",
            "resource_access": {
                "angry-agent-api": { "roles": roles }
            }
        });
        let mut h = Header::new(Algorithm::RS256);
        h.kid = Some("angry-int-kid".to_string());
        encode(&h, &claims, &enc_key).unwrap()
    };

    // 1. Health check remains public under /health and /api/angry-agent/v1/health
    assert_eq!(server.get("/health").await.status_code(), StatusCode::OK);
    assert_eq!(
        server.get("/api/angry-agent/v1/health").await.status_code(),
        StatusCode::OK
    );

    // 2. Protected endpoint without token -> 401 Unauthorized
    let resp_no_auth = server.get("/api/angry-agent/v1/threads").await;
    assert_eq!(resp_no_auth.status_code(), StatusCode::UNAUTHORIZED);
    assert!(resp_no_auth.text().contains("Bearer token required"));

    // 3. Protected endpoint with invalid bearer token -> 401
    let resp_bad_token = server
        .get("/api/angry-agent/v1/threads")
        .add_header("Authorization", "Bearer invalid-jwt-token")
        .await;
    assert_eq!(resp_bad_token.status_code(), StatusCode::UNAUTHORIZED);

    // 4. Valid agent:execute token succeeds on GET /threads -> 200, but 403 on DELETE /threads/x
    let exec_token = sign(&["agent:execute"]);
    let resp_exec = server
        .get("/api/angry-agent/v1/threads")
        .add_header("Authorization", format!("Bearer {exec_token}"))
        .await;
    assert_eq!(resp_exec.status_code(), StatusCode::OK);

    let resp_del_forbidden = server
        .delete("/api/angry-agent/v1/threads/t-1")
        .add_header("Authorization", format!("Bearer {exec_token}"))
        .await;
    assert_eq!(resp_del_forbidden.status_code(), StatusCode::FORBIDDEN);

    // 5. Valid agent:execute token rejected on POST /agents -> 403, agent:create allowed
    let resp_create_forbidden = server
        .post("/api/angry-agent/v1/agents")
        .add_header("Authorization", format!("Bearer {exec_token}"))
        .json(&json!({ "name": "A", "content": "B" }))
        .await;
    assert_eq!(resp_create_forbidden.status_code(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_patch_visualization_endpoint() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: None,
    };

    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    let patch_resp = server
        .patch("/api/threads/thread-101/visualizations/00000000-0000-0000-0000-000000000001")
        .add_header("X-User-ID", "test-user")
        .json(&json!({
            "content": { "title": "Updated Canvas Content" }
        }))
        .await;

    assert_eq!(patch_resp.status_code(), StatusCode::OK);
    let patch_json: serde_json::Value = patch_resp.json();
    assert_eq!(patch_json["status"], "updated");
    assert_eq!(
        patch_json["visualization"]["id"],
        "00000000-0000-0000-0000-000000000001"
    );

    // Malformed RFC 6902 patch operation must return 400 Bad Request
    let malformed_patch_resp = server
        .patch("/api/threads/thread-101/visualizations/00000000-0000-0000-0000-000000000001")
        .add_header("X-User-ID", "test-user")
        .json(&json!({
            "patches": [
                { "op": "not_a_valid_op", "path": "/title", "value": "Broken" }
            ]
        }))
        .await;
    assert_eq!(malformed_patch_resp.status_code(), StatusCode::BAD_REQUEST);

    // Unapplicable RFC 6902 patch path must return 422 Unprocessable Entity
    let unapplicable_patch_resp = server
        .patch("/api/threads/thread-101/visualizations/00000000-0000-0000-0000-000000000001")
        .add_header("X-User-ID", "test-user")
        .json(&json!({
            "content": { "title": "Initial" },
            "patches": [
                { "op": "replace", "path": "/nonexistent_path", "value": "Broken" }
            ]
        }))
        .await;
    assert_eq!(
        unapplicable_patch_resp.status_code(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // Missing form, missing thread, and syncing without active form return typed 4xx errors
    let missing_form = server.get("/api/forms/nonexistent_form_id").await;
    assert_eq!(missing_form.status_code(), StatusCode::NOT_FOUND);

    let missing_thread = server.get("/api/threads/nonexistent_thread_id").await;
    assert_eq!(missing_thread.status_code(), StatusCode::NOT_FOUND);

    let sync_without_form = server
        .post("/api/form/sync")
        .add_header("X-User-ID", "test-user")
        .json(&json!({
            "thread_id": "thread-without-form",
            "patches": [
                { "op": "replace", "path": "/companyName", "value": "Acme" }
            ],
            "validation_errors": {},
            "focused_field": null
        }))
        .await;
    assert_eq!(sync_without_form.status_code(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_data_engine_visuals_and_topology_canvases_workflow() {
    let store = agentrs_be::session_store::SessionStore::new();
    let catalog = agentrs_be::catalog::FormCatalog::new();
    let state = agentrs_be::api::AppState {
        store,
        catalog,
        pool: None,
    };
    let app = agentrs_be::api::create_router(state);
    let server = TestServer::new(app).unwrap();

    // 1. Verify data-engine visual & topology canvases are registered in /api/forms
    let vis_form = server.get("/api/forms/data_visual_explorer_v1").await;
    assert_eq!(vis_form.status_code(), StatusCode::OK);
    let vis_body: Value = vis_form.json();
    let vis_json = &vis_body["form"];
    assert_eq!(vis_json["mfe"], "data-engine");
    assert_eq!(vis_json["component"], "./DataVisualExplorerWrapper");

    let topo_form = server.get("/api/forms/semantic_topology_v1").await;
    assert_eq!(topo_form.status_code(), StatusCode::OK);
    let topo_body: Value = topo_form.json();
    let topo_json = &topo_body["form"];
    assert_eq!(topo_json["mfe"], "data-engine");
    assert_eq!(topo_json["component"], "./SemanticTopologyWrapper");

    let stat_form = server.get("/api/forms/statistical_diagnostics_v1").await;
    assert_eq!(stat_form.status_code(), StatusCode::OK);
    let stat_body: Value = stat_form.json();
    let stat_json = &stat_body["form"];
    assert_eq!(stat_json["mfe"], "data-engine");
    assert_eq!(stat_json["component"], "./StatisticalDiagnosticsWrapper");

    // 2. Conversational LOAD_MFE switch to DataVisualExplorerWrapper & SemanticTopologyWrapper
    let thread_id = "thread-de-canvas-01";
    let switch_vis = server
        .post("/api/agent/run")
        .add_header("X-User-ID", "analyst-1")
        .json(&json!({
            "thread_id": thread_id,
            "message": "Open data explorer chart"
        }))
        .await;
    assert_eq!(switch_vis.status_code(), StatusCode::OK);
    let vis_sse = switch_vis.text();
    assert!(vis_sse.contains("LOAD_MFE"));
    assert!(vis_sse.contains("./DataVisualExplorerWrapper"));

    let switch_topo = server
        .post("/api/agent/run")
        .add_header("X-User-ID", "analyst-1")
        .json(&json!({
            "thread_id": thread_id,
            "message": "Show topology semantic graph"
        }))
        .await;
    assert_eq!(switch_topo.status_code(), StatusCode::OK);
    let topo_sse = switch_topo.text();
    assert!(topo_sse.contains("LOAD_MFE"));
    assert!(topo_sse.contains("./SemanticTopologyWrapper"));

    // 3. Register data_visual_explorer_v1 and patch Y-axis to log scale via STATE_DELTA
    let reg_vis = server
        .post("/api/form/register")
        .add_header("X-User-ID", "analyst-1")
        .json(&json!({
            "thread_id": thread_id,
            "form_id": vis_json["form_id"],
            "json_schema": vis_json["json_schema"],
            "initial_data": vis_json["initial_data"],
        }))
        .await;
    assert_eq!(reg_vis.status_code(), StatusCode::OK);

    let patch_vis = server
        .post("/api/agent/run")
        .add_header("X-User-ID", "analyst-1")
        .json(&json!({
            "thread_id": thread_id,
            "message": "Switch Y axis to log scale and use echarts"
        }))
        .await;
    assert_eq!(patch_vis.status_code(), StatusCode::OK);
    let patch_sse = patch_vis.text();
    assert!(patch_sse.contains("STATE_DELTA"));
    assert!(patch_sse.contains("/spec/encoding/y/scale/type"));
    assert!(patch_sse.contains("echarts"));

    // 4. Register semantic_topology_v1 and patch lens to field_anatomy via STATE_DELTA
    let reg_topo = server
        .post("/api/form/register")
        .add_header("X-User-ID", "analyst-1")
        .json(&json!({
            "thread_id": "thread-de-topo-02",
            "form_id": topo_json["form_id"],
            "json_schema": topo_json["json_schema"],
            "initial_data": topo_json["initial_data"],
        }))
        .await;
    assert_eq!(reg_topo.status_code(), StatusCode::OK);

    let patch_topo = server
        .post("/api/agent/run")
        .add_header("X-User-ID", "analyst-1")
        .json(&json!({
            "thread_id": "thread-de-topo-02",
            "message": "Switch lens to field anatomy"
        }))
        .await;
    assert_eq!(patch_topo.status_code(), StatusCode::OK);
    let patch_topo_sse = patch_topo.text();
    assert!(patch_topo_sse.contains("STATE_DELTA"));
    assert!(patch_topo_sse.contains("field_anatomy"));
}

#[tokio::test]
async fn test_chat_persists_user_and_assistant_without_duplicates_and_contract_fixes() {
    let state = agentrs_be::api::AppState {
        store: agentrs_be::session_store::SessionStore::new(),
        catalog: agentrs_be::catalog::FormCatalog::new(),
        pool: None,
    };
    let server = TestServer::new(agentrs_be::api::create_router(state)).unwrap();
    let thread_id = "thread-contract-repair-01";

    // 1. POST /api/chat with canvas_context
    let chat_resp = server
        .post("/api/chat")
        .add_header("X-User-ID", "user-contract")
        .json(&json!({
            "thread_id": thread_id,
            "message": "Hello agent!",
            "canvas_context": { "active_widget": "personal_data_form" }
        }))
        .await;
    assert_eq!(chat_resp.status_code(), StatusCode::ACCEPTED);

    // Give background task a moment to complete execute_turn
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    // 2. GET /api/threads/{id}/history returns exactly 1 user + 1 assistant message
    let hist_resp = server
        .get(&format!("/api/threads/{thread_id}/history"))
        .add_header("X-User-ID", "user-contract")
        .await;
    assert_eq!(hist_resp.status_code(), StatusCode::OK);
    let hist_json: serde_json::Value = hist_resp.json();
    let msgs = hist_json["messages"].as_array().expect("messages array");
    assert_eq!(
        msgs.len(),
        2,
        "Expected 1 user + 1 assistant message, got: {msgs:?}"
    );
    assert_eq!(msgs[0]["type"], "user");
    assert_eq!(msgs[0]["content"], "Hello agent!");
    assert_eq!(msgs[1]["type"], "assistant");
    assert!(
        !msgs[1]["content"].as_str().unwrap_or_default().is_empty(),
        "Assistant reply must not be empty"
    );

    // 3. Partial PUT /api/threads/{id} with only title succeeds (no 422)
    let update_resp = server
        .put(&format!("/api/threads/{thread_id}"))
        .add_header("X-User-ID", "user-contract")
        .json(&json!({ "title": "Renamed Thread" }))
        .await;
    assert_eq!(update_resp.status_code(), StatusCode::OK);

    // 4. PATCH visualization with empty patches: [] applies payload.content
    let viz_id = uuid::Uuid::new_v4().to_string();
    let patch_resp = server
        .patch(&format!("/api/threads/{thread_id}/visualizations/{viz_id}"))
        .add_header("X-User-ID", "user-contract")
        .json(&json!({
            "content": { "city": "London" },
            "patches": []
        }))
        .await;
    assert_eq!(patch_resp.status_code(), StatusCode::OK);
    let patch_json: serde_json::Value = patch_resp.json();
    assert_eq!(patch_json["visualization"]["content"]["city"], "London");
}
