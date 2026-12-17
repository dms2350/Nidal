//! API REST de recursos (todo en el proyecto `default`).

pub mod images;
pub mod instances;
pub mod tasks;

use utoipa_axum::router::OpenApiRouter;

use crate::AppState;

pub fn routes() -> OpenApiRouter<AppState> {
    instances::routes()
        .merge(images::routes())
        .merge(tasks::routes())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use nidal_common::ObservedState;
    use serde_json::{Value, json};
    use uuid::Uuid;

    use crate::testutil::{TEST_KEY, TestApp};

    fn create_body(name: Option<&str>) -> Value {
        json!({"name": name, "image": "debian-13", "vcpus": 2, "memory_mb": 2048, "ssh_keys": [TEST_KEY]})
    }

    async fn post(app: &TestApp, action: &str, body: Option<Value>) -> (StatusCode, Value) {
        app.call("POST", &format!("/api/instances/web/{action}"), body)
            .await
    }

    #[tokio::test]
    async fn create_assigns_sequential_ips() {
        let app = TestApp::new().await;
        let (st, a) = app
            .call("POST", "/api/instances", Some(create_body(None)))
            .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(a["ip"], "10.77.0.2");
        assert_eq!(
            (a["observed_state"].as_str(), a["desired_state"].as_str()),
            (Some("running"), Some("running"))
        );
        assert!(a["name"].as_str().unwrap().starts_with("vm-"));
        let (_, b) = app
            .call("POST", "/api/instances", Some(create_body(Some("db"))))
            .await;
        assert_eq!(b["ip"], "10.77.0.3");
        let (st, _) = app
            .call("POST", "/api/instances", Some(create_body(Some("db"))))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (_, list) = app.call("GET", "/api/instances", None).await;
        assert_eq!(list.as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn invalid_requests_are_rejected() {
        let app = TestApp::new().await;
        let mut bad = create_body(None);
        bad["vcpus"] = json!(0);
        let (st, body) = app.call("POST", "/api/instances", Some(bad)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(body["fields"][0]["field"], "vcpus");

        // una imagen cloud sin claves SSH no tiene acceso posible
        let mut no_keys = create_body(None);
        no_keys["ssh_keys"] = json!([]);
        let (st, body) = app.call("POST", "/api/instances", Some(no_keys)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(body["fields"][0]["field"], "ssh_keys");

        let mut missing = create_body(None);
        missing["image"] = json!("no-existe");
        let (st, _) = app.call("POST", "/api/instances", Some(missing)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert!(app.node.calls().is_empty());
    }

    #[tokio::test]
    async fn failed_start_is_compensated() {
        let app = TestApp::new().await;
        app.node
            .fail_start
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let (st, _) = app
            .call("POST", "/api/instances", Some(create_body(None)))
            .await;
        assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR);
        let (_, list) = app.call("GET", "/api/instances", None).await;
        assert!(list.as_array().unwrap().is_empty());
        assert!(app.node.calls().contains(&"delete_instance".to_owned()));
        // La IP queda libre.
        app.node
            .fail_start
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let (_, ok) = app
            .call("POST", "/api/instances", Some(create_body(None)))
            .await;
        assert_eq!(ok["ip"], "10.77.0.2");
    }

    #[tokio::test]
    async fn lifecycle_changes_state_and_delete_frees_ip() {
        let app = TestApp::new().await;
        let (_, vm) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id = vm["id"].as_str().unwrap().to_owned();
        let state = |v: &Value| {
            (
                v["desired_state"].as_str().unwrap().to_owned(),
                v["observed_state"].as_str().unwrap().to_owned(),
            )
        };
        let (_, v) = post(&app, "pause", None).await;
        assert_eq!(state(&v), ("running".into(), "paused".into()));
        let (_, v) = post(&app, "resume", None).await;
        assert_eq!(state(&v), ("running".into(), "running".into()));
        let (st, v) = post(&app, "stop", None).await;
        assert_eq!(
            (st, state(&v)),
            (StatusCode::OK, ("stopped".into(), "stopped".into()))
        );
        let (st, _) = post(&app, "stop", Some(json!({"force": true}))).await;
        assert_eq!(st, StatusCode::OK);
        let (_, v) = post(&app, "start", None).await;
        assert_eq!(state(&v), ("running".into(), "running".into()));
        let (st, _) = post(&app, "start", None).await;
        assert_eq!(st, StatusCode::CONFLICT);

        // por UUID también
        let (st, _) = app.call("GET", &format!("/api/instances/{id}"), None).await;
        assert_eq!(st, StatusCode::OK);
        let (st, _) = app.call("DELETE", "/api/instances/web", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (_, again) = app
            .call("POST", "/api/instances", Some(create_body(None)))
            .await;
        assert_eq!(again["ip"], "10.77.0.2");
    }

    #[tokio::test]
    async fn stop_timeout_is_409_until_forced() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        app.node
            .shutdown_times_out
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let (st, _) = app.call("POST", "/api/instances/web/stop", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, v) = app
            .call(
                "POST",
                "/api/instances/web/stop",
                Some(json!({"force": true})),
            )
            .await;
        assert_eq!(
            (st, v["observed_state"].as_str()),
            (StatusCode::OK, Some("stopped"))
        );
        let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
        assert_eq!(app.node.observe_state(id), ObservedState::Stopped);
    }

    #[tokio::test]
    async fn every_operation_requires_auth_except_the_public_ones() {
        let app = TestApp::new().await;
        let (st, _, spec) = app.raw("GET", "/api/openapi.json", None, None).await;
        assert_eq!(st, StatusCode::OK);
        assert!(spec["paths"]["/api/instances"].is_object());

        let public = ["/api/health", "/api/auth/login"];
        let mut checked = 0;
        for (path, item) in spec["paths"].as_object().unwrap() {
            for method in item.as_object().unwrap().keys() {
                let uri = path.replace("{id}", "x");
                let (st, ..) = app.raw(&method.to_uppercase(), &uri, None, None).await;
                if public.contains(&path.as_str()) {
                    assert_ne!(
                        st,
                        StatusCode::UNAUTHORIZED,
                        "{method} {path} debería ser público"
                    );
                } else {
                    assert_eq!(
                        st,
                        StatusCode::UNAUTHORIZED,
                        "{method} {path} responde sin credenciales"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked >= 12, "pocas operaciones recorridas: {checked}");
    }

    #[tokio::test]
    async fn images_endpoint_lists_registered_images() {
        let app = TestApp::new().await;
        let (st, v) = app.call("GET", "/api/images", None).await;
        assert_eq!(
            (st, v[0]["name"].as_str()),
            (StatusCode::OK, Some("debian-13"))
        );
    }
}
