//! API REST de recursos (todo en el proyecto `default`).

pub mod about;
pub mod acme;
pub mod backup_stores;
pub mod backups;
pub mod certificate;
pub mod console;
pub mod containers;
pub mod disks;
pub mod firewall;
pub mod folders;
pub mod groups;
pub mod ha_rules;
pub mod history;
pub mod host;
pub mod host_net;
pub mod images;
pub mod instances;
pub mod join;
pub mod metric_servers;
pub mod metrics;
pub mod nics;
pub mod node;
pub mod notes;
pub mod notify;
pub mod options;
pub mod proxy;
pub mod quota;
pub mod replicas;
pub mod snapshots;
pub mod ssh;
pub mod tasks;
pub mod totp;
pub mod users;

use utoipa_axum::router::OpenApiRouter;

use crate::AppState;

pub fn routes() -> OpenApiRouter<AppState> {
    instances::routes()
        .merge(about::routes())
        .merge(acme::routes())
        .merge(history::routes())
        .merge(snapshots::routes())
        .merge(backups::routes())
        .merge(backup_stores::routes())
        .merge(firewall::routes())
        .merge(nics::routes())
        .merge(disks::routes())
        .merge(folders::routes())
        .merge(images::routes())
        .merge(tasks::routes())
        .merge(metrics::routes())
        .merge(node::routes())
        .merge(host::routes())
        .merge(host_net::routes())
        .merge(notes::routes())
        .merge(notify::routes())
        .merge(ssh::routes())
        .merge(quota::routes())
        .merge(console::routes())
        .merge(containers::routes())
        .merge(options::routes())
        .merge(proxy::routes())
        .merge(join::routes())
        .merge(certificate::routes())
        .merge(metric_servers::routes())
        .merge(totp::routes())
        .merge(users::routes())
        .merge(groups::routes())
        .merge(ha_rules::routes())
        .merge(replicas::routes())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use nidal_common::ObservedState;
    use serde_json::{Value, json};
    use uuid::Uuid;

    use crate::testutil::{TEST_KEY, TestApp};

    fn disk_view(slot: u8, size_gb: u32) -> Value {
        json!({"slot": slot, "size_gb": size_gb, "options": nidal_common::DiskOptions::default()})
    }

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

        // sin claves no hay cloud-init que aplique una IP fija
        let mut no_keys = create_body(None);
        no_keys["ssh_keys"] = json!([]);
        no_keys["ip"] = json!("192.168.1.50/24");
        no_keys["gateway"] = json!("192.168.1.1");
        let (st, body) = app.call("POST", "/api/instances", Some(no_keys)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(body["fields"][0]["field"], "ip");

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
    async fn reboot_applies_pending_changes_and_reset_does_not_stop_the_vm() {
        use std::sync::atomic::Ordering::SeqCst;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let patch = json!({"vcpus": 1, "memory_mb": 1024});
        let (_, v) = app.call("PATCH", "/api/instances/web", Some(patch)).await;
        assert_eq!((&v["vcpus"], &v["booted_vcpus"]), (&json!(1), &json!(2)));

        let starts = || app.node.calls().iter().filter(|c| *c == "start").count();
        let (st, v) = post(&app, "reset", None).await;
        assert_eq!((st, &v["booted_vcpus"]), (StatusCode::OK, &json!(2)));
        assert_eq!(starts(), 1);

        // El invitado no se apaga: sigue en marcha, y con `force` se reinicia igualmente.
        app.node.shutdown_times_out.store(true, SeqCst);
        let (st, _) = post(&app, "reboot", None).await;
        assert_eq!((st, starts()), (StatusCode::CONFLICT, 1));
        let (st, v) = post(&app, "reboot", Some(json!({"force": true}))).await;
        assert_eq!((st, starts()), (StatusCode::OK, 2));
        assert_eq!(
            (&v["booted_vcpus"], &v["booted_memory_mb"]),
            (&json!(1), &json!(1024))
        );
        assert_eq!(v["desired_state"], "running");

        // Si no vuelve a arrancar, consta como apagada.
        app.node.shutdown_times_out.store(false, SeqCst);
        app.node.fail_start.store(true, SeqCst);
        let (st, _) = post(&app, "reboot", None).await;
        assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR);
        let (_, v) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(
            (&v["observed_state"], &v["desired_state"]),
            (&json!("stopped"), &json!("stopped"))
        );
        for action in ["reboot", "reset"] {
            let (st, _) = post(&app, action, None).await;
            assert_eq!(st, StatusCode::CONFLICT, "{action}");
        }
    }

    #[tokio::test]
    async fn a_hibernated_vm_only_wakes_up_or_loses_its_memory() {
        use std::sync::atomic::Ordering::SeqCst;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let states = async || {
            let (_, v) = app.call("GET", "/api/instances/web", None).await;
            let get = |k: &str| v[k].as_str().unwrap().to_owned();
            (get("observed_state"), get("desired_state"))
        };
        let is = |a: &str, b: &str| (a.to_owned(), b.to_owned());

        // Si falla, sigue en marcha.
        app.node.fail_migration.store(true, SeqCst);
        let (st, v) = post(&app, "hibernate", None).await;
        assert_eq!(st, StatusCode::ACCEPTED);
        let task = finish(&app, &v).await;
        assert_eq!(task["status"], "failed");
        assert_eq!(states().await, is("running", "running"));

        app.node.fail_migration.store(false, SeqCst);
        let hibernate = async || {
            let (st, v) = post(&app, "hibernate", None).await;
            assert_eq!(st, StatusCode::ACCEPTED, "{v}");
            let task = finish(&app, &v).await;
            assert_eq!(task["status"], "succeeded", "{task}");
        };
        hibernate().await;
        assert_eq!(states().await, is("hibernated", "stopped"));
        let (_, v) = app.call("GET", "/api/node", None).await;
        assert_eq!(v["instances"], json!({"hibernated": 1}));

        // Sus discos y su hardware no se tocan: la memoria guardada cuenta con ellos.
        for body in [
            json!({"tpm": true}),
            json!({"cpu": "Nehalem"}),
            json!({"template": true}),
            json!({"vcpus": 1}),
            json!({"disk_gb": 50}),
        ] {
            let (st, _) = app
                .call("PATCH", "/api/instances/web", Some(body.clone()))
                .await;
            assert_eq!(st, StatusCode::CONFLICT, "{body}");
        }
        for (method, path, body) in [
            ("POST", "disks", json!({"size_gb": 1})),
            ("PUT", "cdroms/0", json!({"iso": null})),
            ("POST", "save-image", json!({"name": "copia"})),
            ("POST", "hibernate", json!(null)),
            ("POST", "stop", json!({"force": false})),
        ] {
            let path = format!("/api/instances/web/{path}");
            let (st, v) = app.call(method, &path, Some(body)).await;
            assert_eq!(st, StatusCode::CONFLICT, "{path}: {v}");
        }

        let count = |call: &str| app.node.calls().iter().filter(|c| *c == call).count();
        let starts = count("start");
        let (st, v) = post(&app, "start", None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!((count("wake"), count("start")), (1, starts));
        assert_eq!(states().await, is("running", "running"));

        hibernate().await;
        let (st, _) = post(&app, "stop", Some(json!({"force": true}))).await;
        assert_eq!((st, count("discard_hibernation")), (StatusCode::OK, 1));
        assert_eq!(states().await, is("stopped", "stopped"));
        post(&app, "start", None).await;
        assert_eq!((count("wake"), count("start")), (1, starts + 1));
    }

    #[tokio::test]
    async fn a_reboot_that_would_not_fit_leaves_the_vm_running() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        app.node
            .full
            .store(true, std::sync::atomic::Ordering::SeqCst);
        sqlx::query("UPDATE instances SET memory_mb = 4096")
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, v) = post(&app, "reboot", None).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert_eq!(v["fields"][0]["field"], "memory_mb");
        assert!(!app.node.calls().contains(&"shutdown".to_owned()));
    }

    #[tokio::test]
    async fn vm_actions_go_to_the_node_it_lives_on() {
        let app = TestApp::new().await;
        let (_, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
        app.call(
            "POST",
            "/api/instances/web/stop",
            Some(json!({"force": true})),
        )
        .await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        sqlx::query("UPDATE instances SET node_id = 'n2' WHERE id = ?")
            .bind(id.to_string())
            .execute(&app.pool)
            .await
            .unwrap();
        let local_starts = app.node.calls().iter().filter(|c| *c == "start").count();
        let (st, _) = app.call("POST", "/api/instances/web/start", None).await;
        assert_eq!(st, StatusCode::OK);
        assert!(other.calls().contains(&"start".to_owned()));
        let now = app.node.calls().iter().filter(|c| *c == "start").count();
        assert_eq!(now, local_starts);
    }

    #[tokio::test]
    async fn each_node_gets_network_dhcp_and_firewall_of_its_own_vms() {
        let app = TestApp::new().await;
        let (_, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id = v["id"].as_str().unwrap().to_owned();
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        sqlx::query("UPDATE instances SET node_id = 'n2' WHERE id = ?")
            .bind(&id)
            .execute(&app.pool)
            .await
            .unwrap();
        crate::reconcile::reconcile(&app.state, false)
            .await
            .unwrap();
        assert_eq!(other.dhcp.lock().unwrap().len(), 1);
        assert!(app.node.dhcp.lock().unwrap().is_empty());
        let calls = other.calls();
        assert!(calls.contains(&"ensure_network".to_owned()));
        assert!(calls.contains(&"apply_firewall".to_owned()));
    }

    #[tokio::test]
    async fn a_remote_host_reboot_starts_its_autostart_vms_without_restarting_the_control() {
        let app = TestApp::new().await;
        let mut ids = vec![];
        for name in ["aqui", "alla"] {
            let (_, v) = app
                .call("POST", "/api/instances", Some(create_body(Some(name))))
                .await;
            ids.push(Uuid::parse_str(v["id"].as_str().unwrap()).unwrap());
        }
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        sqlx::query("UPDATE instances SET node_id = 'n2' WHERE name = 'alla'")
            .execute(&app.pool)
            .await
            .unwrap();
        app.node.set_state(ids[0], ObservedState::Stopped);
        other.set_state(ids[1], ObservedState::Stopped);
        app.node.started.lock().unwrap().clear();
        // Los dos dirían que arrancaron, pero el local solo cuenta si el control también.
        for n in [&app.node, &other] {
            n.host_booted
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        crate::reconcile::reconcile(&app.state, false)
            .await
            .unwrap();
        assert_eq!(*other.started.lock().unwrap(), ["alla"]);
        assert!(app.node.started.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn create_goes_to_the_requested_or_freest_node_with_the_image() {
        let app = TestApp::new().await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        let mut body = create_body(Some("a"));
        body["node"] = json!("nada");
        let (st, _) = app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        body["node"] = json!("n2");
        let (st, _) = app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(st, StatusCode::CONFLICT, "n2 no tiene la imagen");
        // Sin nodo pedido y sin la imagen en n2, se queda en el local.
        let (st, _) = app
            .call("POST", "/api/instances", Some(create_body(Some("b"))))
            .await;
        assert_eq!(st, StatusCode::CREATED);
        assert!(!other.calls().contains(&"create_instance".to_owned()));
        other.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED);
        let node: String = sqlx::query_scalar("SELECT node_id FROM instances WHERE id = ?")
            .bind(v["id"].as_str().unwrap())
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(node, "n2");
        assert_eq!(v["node"], "n2", "la API dice dónde vive");
        assert!(other.calls().contains(&"create_instance".to_owned()));
    }

    #[tokio::test]
    async fn migrate_copies_the_files_and_moves_the_vm_to_the_other_node() {
        let app = TestApp::new().await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        let (_, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
        let migrate = |node: &'static str| {
            app.call(
                "POST",
                "/api/instances/web/migrate",
                Some(json!({"node": node})),
            )
        };
        assert_eq!(migrate("nada").await.0, StatusCode::NOT_FOUND);
        assert_eq!(migrate("local").await.0, StatusCode::CONFLICT, "ya está");
        app.node.set_state(id, ObservedState::Running);
        assert_eq!(migrate("n2").await.0, StatusCode::CONFLICT, "en marcha");
        app.node.set_state(id, ObservedState::Stopped);
        assert_eq!(migrate("n2").await.0, StatusCode::CONFLICT, "sin la imagen");
        for usb in [json!(["1-2"]), json!([])] {
            let body = Some(json!({ "usb": usb }));
            let (st, v) = app.call("PATCH", "/api/instances/web", body).await;
            assert_eq!(st, StatusCode::OK, "{v}");
            let (_, v) = migrate("n2").await;
            let why = v["error"].as_str().unwrap();
            assert_eq!(why.contains("USB"), usb != json!([]), "{why}");
        }
        other.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        app.node
            .vm_files
            .lock()
            .unwrap()
            .insert((id, "disk0.qcow2".into()), b"raiz".to_vec());

        let (st, v) = migrate("n2").await;
        assert_eq!(st, StatusCode::ACCEPTED);
        let task_id = v["task_id"].as_str().unwrap();
        let mut task = Value::Null;
        for _ in 0..200 {
            (_, task) = app
                .call("GET", &format!("/api/tasks/{task_id}"), None)
                .await;
            if task["status"] != "running" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            (task["status"].as_str(), task["kind"].as_str()),
            (Some("succeeded"), Some("vm_migrate")),
            "{task}"
        );
        let copied = other
            .vm_files
            .lock()
            .unwrap()
            .get(&(id, "disk0.qcow2".into()))
            .cloned();
        assert_eq!(copied.as_deref(), Some(&b"raiz"[..]));
        assert!(other.calls().contains(&"create_instance".to_owned()));
        assert!(app.node.calls().contains(&"delete_instance".to_owned()));
        let (_, v) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(v["node"], "n2");
        // Las acciones van ya al nodo nuevo.
        post(&app, "start", None).await;
        assert!(other.calls().contains(&"start".to_owned()));
    }

    /// Dos migraciones pedidas a la vez: la segunda no puede volver a crear los discos en el destino
    /// (los borraría). Con la VM ocupada, las tareas sobre sus discos dan 409.
    #[tokio::test]
    async fn a_second_migration_does_not_touch_the_moved_disks() {
        let app = TestApp::new().await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        other.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        let (_, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
        app.node.set_state(id, ObservedState::Stopped);
        let to = |n: &str| Some(json!({"node": n}));
        let busy = app.state.locks.lock(id).await;
        let store = Some(json!({"store": "local"}));
        let (a, b) = tokio::join!(
            post(&app, "migrate", to("n2")),
            post(&app, "move-store", store)
        );
        assert_eq!((a.0, b.0), (StatusCode::CONFLICT, StatusCode::CONFLICT));
        assert!(a.1.to_string().contains("otra operación"), "{}", a.1);
        drop(busy);
        let (a, b) = tokio::join!(
            post(&app, "migrate", to("n2")),
            post(&app, "migrate", to("n2"))
        );
        let mut got = [a.0, b.0];
        got.sort();
        assert_eq!(got, [StatusCode::ACCEPTED, StatusCode::CONFLICT]);
        let first = if a.0 == StatusCode::ACCEPTED {
            a.1
        } else {
            b.1
        };
        assert_eq!(finish(&app, &first).await["status"], "succeeded");
        let created = other.calls();
        let created = created.iter().filter(|c| *c == "create_instance").count();
        assert_eq!(created, 1);
    }

    /// Con un plazo largo no hay que esperarlo entero: forzar el apagado corta la espera.
    #[tokio::test]
    async fn force_stop_cuts_a_pending_shutdown() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let body = json!({"shutdown_timeout": 300, "start_delay": 5});
        let (_, v) = app.call("PATCH", "/api/instances/web", Some(body)).await;
        assert_eq!(
            (&v["shutdown_timeout"], &v["start_delay"]),
            (&json!(300), &json!(5))
        );
        // El nodo lo sabe desde que se enciende, y cada vez que cambia.
        let plans = app.node.calls();
        let plans = plans.iter().filter(|c| c.starts_with("set_stop_plan"));
        assert!(plans.eq(["set_stop_plan 0 30", "set_stop_plan 0 300"]));
        let url = "/api/instances/web/stop";
        let force = async {
            while !app.node.calls().contains(&"shutdown".to_owned()) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            app.call("POST", url, Some(json!({"force": true}))).await
        };
        let both = async { tokio::join!(app.call("POST", url, None), force) };
        let ((a, _), (b, v)) = tokio::time::timeout(std::time::Duration::from_secs(10), both)
            .await
            .unwrap();
        assert_eq!((a, b), (StatusCode::OK, StatusCode::OK));
        assert_eq!(v["observed_state"], "stopped");
        assert!(app.state.stopping.lock().unwrap().is_empty());
    }

    /// El plazo se puede elegir al crear la VM, y el nodo lo sabe desde su primer encendido.
    #[tokio::test]
    async fn create_with_a_shutdown_timeout() {
        let app = TestApp::new().await;
        let mut body = create_body(Some("win"));
        body["shutdown_timeout"] = json!(180);
        let (_, v) = app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(v["shutdown_timeout"], 180, "{v}");
        let calls = app.node.calls();
        assert!(
            calls.contains(&"set_stop_plan 0 180".to_owned()),
            "{calls:?}"
        );
        body["name"] = json!("otra");
        body["shutdown_timeout"] = json!(301);
        let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert!(v.to_string().contains("shutdown_timeout"), "{v}");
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

        // `/api/nodes/join` y `/api/trial/confirm` los autoriza la clave de un solo uso del cuerpo, y el aviso se enseña antes de entrar.
        let public = [
            "/api/health",
            "/api/auth/login",
            "/api/login-notice",
            "/api/nodes/join",
            "/api/trial/confirm",
        ];
        let mut checked = 0;
        for (path, item) in spec["paths"].as_object().unwrap() {
            for method in item.as_object().unwrap().keys() {
                let uri = path
                    .replace("{id}", "x")
                    .replace("{name}", "x")
                    .replace("{slot}", "0")
                    .replace("{kind}", "serial");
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
        assert!(checked >= 25, "pocas operaciones recorridas: {checked}");
    }

    #[tokio::test]
    async fn iso_vms_need_no_keys_and_mount_their_cds() {
        let app = TestApp::new().await;
        app.add_iso("alpine.iso").await;
        app.add_iso("virtio.iso").await;
        let body = json!({"name": "win", "image": "alpine.iso", "vcpus": 2, "memory_mb": 1024, "extra_iso": "virtio.iso"});
        let (st, vm) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED, "{vm}");
        assert_eq!(vm["cdroms"], json!(["alpine.iso", "virtio.iso"]));
        assert_eq!(
            (vm["image_format"].as_str(), vm["ip"].as_str()),
            (Some("iso"), Some("10.77.0.2"))
        );
        // sin disco base y con 20 GB por defecto
        let (_, vols) = app.call("GET", "/api/volumes", None).await;
        assert_eq!(
            (
                vols[0]["base_image"].is_null(),
                vols[0]["size_bytes"].as_i64()
            ),
            (true, Some(20 << 30))
        );

        // (e) una ISO montada no se borra
        let (st, _) = app.call("DELETE", "/api/images/virtio.iso", None).await;
        assert_eq!(st, StatusCode::CONFLICT);

        // (c) extra_iso debe ser una ISO que exista
        let mut bad = create_body(Some("x"));
        bad["extra_iso"] = json!("debian-13");
        let (st, e) = app.call("POST", "/api/instances", Some(bad)).await;
        assert_eq!(
            (st, e["fields"][0]["field"].as_str()),
            (StatusCode::BAD_REQUEST, Some("extra_iso"))
        );
        let mut missing = create_body(Some("y"));
        missing["extra_iso"] = json!("no-existe.iso");
        let (st, _) = app.call("POST", "/api/instances", Some(missing)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (_, list) = app.call("GET", "/api/instances", None).await;
        assert_eq!(list.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn cdrom_changes_reach_the_node_only_while_the_vm_is_alive() {
        let app = TestApp::new().await;
        app.add_iso("a.iso").await;
        app.add_iso("b.iso").await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let changes = |app: &TestApp| {
            app.node
                .calls()
                .iter()
                .filter(|c| *c == "change_cdrom")
                .count()
        };

        // en marcha: llega al nodo
        let (st, v) = app
            .call(
                "PUT",
                "/api/instances/web/cdroms/1",
                Some(json!({"iso": "a.iso"})),
            )
            .await;
        assert_eq!(
            (st, v["cdroms"].clone()),
            (StatusCode::OK, json!([null, "a.iso"]))
        );
        assert_eq!(changes(&app), 1);

        // parada: solo la DB
        post(&app, "stop", None).await;
        let (st, v) = app
            .call(
                "PUT",
                "/api/instances/web/cdroms/0",
                Some(json!({"iso": "b.iso"})),
            )
            .await;
        assert_eq!(
            (st, v["cdroms"].clone()),
            (StatusCode::OK, json!(["b.iso", "a.iso"]))
        );
        let (_, v) = app
            .call(
                "PUT",
                "/api/instances/web/cdroms/1",
                Some(json!({"iso": null})),
            )
            .await;
        assert_eq!(v["cdroms"], json!(["b.iso", null]));
        assert_eq!(changes(&app), 1);

        // entradas no válidas
        for (slot, iso) in [
            (2, json!("a.iso")),
            (0, json!("debian-13")),
            (0, json!("../a.iso")),
        ] {
            let (st, _) = app
                .call(
                    "PUT",
                    &format!("/api/instances/web/cdroms/{slot}"),
                    Some(json!({"iso": iso})),
                )
                .await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{slot} {iso}");
        }
        let (st, _) = app
            .call(
                "PUT",
                "/api/instances/web/cdroms/0",
                Some(json!({"iso": "no.iso"})),
            )
            .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn save_image_needs_a_stopped_vm_and_runs_as_a_task() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let save = |name: &'static str| {
            app.call(
                "POST",
                "/api/instances/web/save-image",
                Some(json!({"name": name})),
            )
        };
        let (st, _) = save("tpl").await;
        assert_eq!(st, StatusCode::CONFLICT, "en marcha");
        post(&app, "stop", None).await;
        for bad in ["../x", "a.iso", ".h", ""] {
            assert_eq!(save(bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }
        assert_eq!(save("debian-13").await.0, StatusCode::CONFLICT, "ya existe");
        let (st, v) = save("tpl").await;
        assert_eq!(st, StatusCode::ACCEPTED);
        let id = v["task_id"].as_str().unwrap();
        let mut task = Value::Null;
        for _ in 0..200 {
            (_, task) = app.call("GET", &format!("/api/tasks/{id}"), None).await;
            if task["status"] != "running" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            (task["status"].as_str(), task["kind"].as_str()),
            (Some("succeeded"), Some("disk_clone"))
        );
        let (_, list) = app.call("GET", "/api/images", None).await;
        assert!(
            list.as_array()
                .unwrap()
                .iter()
                .any(|i| i["name"] == "tpl" && i["format"] == "qcow2")
        );
    }

    /// El nodo de pruebas tiene 8 GiB: caben tres VMs de 2 GiB más lo que se guarda para el host.
    #[tokio::test]
    async fn a_vm_that_does_not_fit_in_memory_is_not_started() {
        let app = TestApp::new().await;
        for name in ["a", "b", "c"] {
            let body = Some(create_body(Some(name)));
            let (st, _) = app.call("POST", "/api/instances", body).await;
            assert_eq!(st, StatusCode::CREATED);
        }
        let body = Some(create_body(Some("d")));
        let (st, v) = app.call("POST", "/api/instances", body.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v.to_string().contains("quedan 1,5 GB"), "{v}");
        // El asistente enseña lo mismo que se comprueba al encender.
        let url = "/api/capacity?image=debian-13&store=";
        let (st, c) = app.call("GET", url, None).await;
        assert_eq!((st, c[0]["auto"].as_bool()), (StatusCode::OK, Some(true)));
        assert_eq!(
            (&c[0]["node"], &c[0]["memory_vm_mb"]),
            (&json!("local"), &json!(1536))
        );
        assert_eq!(
            c[0]["swap_mb"], 0,
            "el nodo de pruebas no tiene intercambio"
        );
        let (_, t) = app.user_with_token("sin-permiso").await;
        let (st, _) = app.call_as(&t, "GET", url, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let grow = Some(json!({"memory_mb": 4096}));
        let (st, _) = app.call("PATCH", "/api/instances/c", grow).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(app.node.live_resize.lock().unwrap().is_none());

        app.call("POST", "/api/instances/a/stop", None).await;
        let (st, _) = app.call("POST", "/api/instances", body).await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _) = app.call("POST", "/api/instances/a/start", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn resources_grow_live_shrink_only_when_stopped_and_disk_only_grows() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let patch = |body: Value| app.call("PATCH", "/api/instances/web", Some(body));
        // En marcha: reducir, o la RAM fuera de bloques de 128 MiB, queda pendiente del reinicio.
        let (st, v) = patch(json!({"vcpus": 1, "memory_mb": 2100})).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            (v["vcpus"].as_u64(), v["booted_vcpus"].as_u64()),
            (Some(1), Some(2))
        );
        assert_eq!(v["booted_memory_mb"].as_u64(), Some(2048));
        assert!(app.node.live_resize.lock().unwrap().is_none());
        // Lo que aumenta sobre lo que tiene la VM en marcha va al nodo en caliente.
        let (st, v) = patch(json!({"vcpus": 3, "memory_mb": 2304, "disk_gb": 20})).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            (v["vcpus"].as_u64(), v["memory_mb"].as_u64()),
            (Some(3), Some(2304))
        );
        assert_eq!(
            (v["booted_vcpus"].as_u64(), v["booted_memory_mb"].as_u64()),
            (Some(3), Some(2304))
        );
        assert_eq!(
            app.node.live_resize.lock().unwrap().clone(),
            Some(nidal_common::LiveResize {
                vcpus: Some(3),
                memory_mb: Some(2304),
                disk_gb: Some(20),
                swap_mb: None
            })
        );
        assert!(!app.node.calls().contains(&"resize_disk".to_string()));
        post(&app, "stop", None).await;
        for bad in [
            json!({"vcpus": 0}),
            json!({"memory_mb": 100}),
            json!({"disk_gb": 5}),
        ] {
            assert_eq!(patch(bad.clone()).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }
        let (st, v) = patch(json!({"vcpus": 4, "disk_gb": 30})).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            (
                v["vcpus"].as_u64(),
                v["memory_mb"].as_u64(),
                v["disk_gb"].as_u64()
            ),
            (Some(4), Some(2304), Some(30))
        );
        assert!(app.node.calls().contains(&"resize_disk".to_string()));
        // El próximo arranque usa los valores nuevos.
        post(&app, "start", None).await;
        let spec = super::instances::load_spec(
            &app.state,
            Uuid::parse_str(v["id"].as_str().unwrap()).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!((spec.vcpus, spec.disk_gb), (4, 30));
    }

    #[tokio::test]
    async fn nat_vms_get_dhcp_reservations_and_bridged_vms_get_no_ip() {
        let app = TestApp::new().await;
        let (_, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        assert_eq!(
            (v["ip"].as_str(), v["network"].as_str()),
            (Some("10.77.0.2"), Some("default"))
        );
        let dhcp = app.node.dhcp.lock().unwrap().clone();
        assert_eq!(
            (dhcp.len(), dhcp[0].ip.as_str(), dhcp[0].name.as_str()),
            (1, "10.77.0.2", "web")
        );

        // Sin bridge en el host no hay red lan.
        let mut lan = create_body(Some("lan1"));
        lan["network"] = json!("lan");
        assert_eq!(
            app.call("POST", "/api/instances", Some(lan.clone()))
                .await
                .0,
            StatusCode::NOT_FOUND
        );

        app.node
            .lan_bridge
            .store(true, std::sync::atomic::Ordering::SeqCst);
        crate::reconcile::reconcile(&app.state, false)
            .await
            .unwrap();
        let (_, nets) = app.call("GET", "/api/networks", None).await;
        let l = nets
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == "lan")
            .unwrap()
            .clone();
        assert_eq!(
            (l["kind"].as_str(), l["available"].as_bool()),
            (Some("bridge"), Some(true))
        );

        let (st, v) = app.call("POST", "/api/instances", Some(lan)).await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(
            (v["ip"].clone(), v["network"].as_str()),
            (Value::Null, Some("lan"))
        );
        let spec = super::instances::load_spec(
            &app.state,
            Uuid::parse_str(v["id"].as_str().unwrap()).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!((spec.nic.ip_cidr, spec.nic.bridge.as_str()), (None, "br0"));
        // La VM en puente no entra en el DHCP de Nidal.
        assert_eq!(app.node.dhcp.lock().unwrap().len(), 1);

        // En cuanto el host ve su tráfico, la IP aparece como observada.
        assert_eq!(v["ip_source"], Value::Null);
        let mac = v["mac"].as_str().unwrap().to_string();
        app.node
            .seen_ips
            .lock()
            .unwrap()
            .insert(mac, "192.168.1.77".into());
        let (_, v) = app.call("GET", "/api/instances/lan1", None).await;
        assert_eq!(
            (v["ip"].as_str(), v["ip_source"].as_str()),
            (Some("192.168.1.77"), Some("observed"))
        );
        let (_, v) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(
            (v["ip_source"].as_str(), v["ip_prefix"].as_u64()),
            (Some("assigned"), Some(24))
        );

        // IP fija en lan: llega a cloud-init, no entra en el DHCP y no se puede repetir.
        let mut fixed = create_body(Some("lan2"));
        fixed["network"] = json!("lan");
        fixed["ip"] = json!("192.168.1.50/24");
        fixed["gateway"] = json!("192.168.1.1");
        let (st, v) = app
            .call("POST", "/api/instances", Some(fixed.clone()))
            .await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(
            (v["ip"].as_str(), v["ip_source"].as_str()),
            (Some("192.168.1.50"), Some("static"))
        );
        assert_eq!(
            (v["ip_prefix"].as_u64(), v["gateway"].as_str()),
            (Some(24), Some("192.168.1.1"))
        );
        let spec = super::instances::load_spec(
            &app.state,
            Uuid::parse_str(v["id"].as_str().unwrap()).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            (spec.nic.ip_cidr.as_deref(), spec.nic.gateway.as_deref()),
            (Some("192.168.1.50/24"), Some("192.168.1.1"))
        );
        assert_eq!(app.node.dhcp.lock().unwrap().len(), 1);
        fixed["name"] = json!("lan3");
        assert_eq!(
            app.call("POST", "/api/instances", Some(fixed.clone()))
                .await
                .0,
            StatusCode::CONFLICT
        );
        // En la red interna la IP la pone Nidal.
        fixed["network"] = json!("default");
        assert_eq!(
            app.call("POST", "/api/instances", Some(fixed)).await.0,
            StatusCode::BAD_REQUEST
        );

        app.call("DELETE", "/api/instances/web", None).await;
        assert!(app.node.dhcp.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn about_marks_a_newer_release() {
        let app = TestApp::new().await;
        // Sin consulta (desactivada en los tests): solo la versión instalada.
        let (st, v) = app.call("GET", "/api/about", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["version"], nidal_common::VERSION);
        assert_eq!(
            (v["latest"].clone(), v["update_available"].as_bool()),
            (Value::Null, Some(false))
        );
        let release = |tag: &str| super::about::Release {
            tag_name: tag.into(),
            html_url: format!("https://github.com/dms2350/Nidal/releases/tag/{tag}"),
        };
        app.state
            .update_check
            .set_cached(Some(release("v99.0.0")))
            .await;
        let (_, v) = app.call("GET", "/api/about", None).await;
        assert_eq!(
            (v["latest"].as_str(), v["update_available"].as_bool()),
            (Some("99.0.0"), Some(true))
        );
        assert!(v["release_url"].as_str().unwrap().ends_with("/v99.0.0"));
        app.state
            .update_check
            .set_cached(Some(release(&format!("v{}", nidal_common::VERSION))))
            .await;
        let (_, v) = app.call("GET", "/api/about", None).await;
        assert_eq!(v["update_available"], false);
    }

    #[tokio::test]
    async fn upgrade_only_starts_when_a_newer_release_exists() {
        let app = TestApp::new().await;
        // Sin versión conocida o con la misma: 409 y el agente no se entera.
        let (st, _) = app.call("POST", "/api/about/upgrade", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let release = |tag: String| super::about::Release {
            tag_name: tag,
            html_url: String::new(),
        };
        app.state
            .update_check
            .set_cached(Some(release(format!("v{}", nidal_common::VERSION))))
            .await;
        let (st, _) = app.call("POST", "/api/about/upgrade", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(!app.node.calls().contains(&"start_upgrade".to_string()));

        app.state
            .update_check
            .set_cached(Some(release("v99.0.0".into())))
            .await;
        let (st, v) = app.call("POST", "/api/about/upgrade", None).await;
        assert_eq!(st, StatusCode::ACCEPTED);
        assert_eq!(v["version"], "99.0.0");
        assert!(app.node.calls().contains(&"start_upgrade".to_string()));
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

    #[tokio::test]
    async fn settings_history_and_runtime() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        // Encendida: notas y etiquetas sí; no toca recursos.
        let (st, v) = app
            .call(
                "PATCH",
                "/api/instances/web",
                Some(json!({"notes": "base de datos", "tags": ["prod", "db"], "autostart": false, "start_order": 3})),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(
            (&v["notes"], &v["tags"], &v["autostart"], &v["start_order"]),
            (
                &json!("base de datos"),
                &json!(["prod", "db"]),
                &json!(false),
                &json!(3)
            )
        );
        let (st, v) = app
            .call(
                "PATCH",
                "/api/instances/web",
                Some(json!({"tags": ["Mal"]})),
            )
            .await;
        assert_eq!(
            (st, v["fields"][0]["field"].as_str()),
            (StatusCode::BAD_REQUEST, Some("tags"))
        );
        // Una acción fallida también queda en el historial, con su motivo.
        let (st, _) = post(&app, "start", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (_, ev) = app.call("GET", "/api/instances/web/events", None).await;
        let actions: Vec<&str> = ev
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["action"].as_str().unwrap())
            .collect();
        assert_eq!(actions, ["start", "settings", "create"]);
        assert_eq!(ev[0]["error"], "la instancia ya está en ejecución");
        let (_, all) = app.call("GET", "/api/events", None).await;
        assert_eq!(all.as_array().unwrap().len(), 3);
        assert_eq!(all[0]["instance_name"], "web");
        assert_eq!(all[0]["node"], "local");
        assert_eq!(all[0]["error"], ev[0]["error"]);
        // Quien no puede ver la VM no ve sus acciones.
        let (_, token) = app.user_with_token("nadie").await;
        let (st, none) = app.call_as(&token, "GET", "/api/events", None).await;
        assert_eq!((st, none), (StatusCode::OK, json!([])));
        assert_eq!(ev[1]["user"], "admin");
        assert_eq!(ev[1]["error"], Value::Null);

        let (_, rt) = app.call("GET", "/api/instances/web/runtime", None).await;
        assert_eq!(
            (&rt["started_at"], &rt["guest_agent"]),
            (&json!(1000), &json!(false))
        );
        *app.node.guest_ips.lock().unwrap() = Some(vec!["10.77.0.2".into()]);
        let (_, rt) = app.call("GET", "/api/instances/web/runtime", None).await;
        assert_eq!(rt["guest_ips"], json!(["10.77.0.2"]));
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (_, rt) = app.call("GET", "/api/instances/web/runtime", None).await;
        assert_eq!(rt["started_at"], Value::Null);
    }

    #[tokio::test]
    async fn snapshots_lifecycle() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let snap = |name: &str| json!({"name": name, "description": "antes de actualizar"});
        let (st, v) = app
            .call("POST", "/api/instances/web/snapshots", Some(snap("antes")))
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert_eq!(v["vm_running"], true);
        let (st, _) = app
            .call("POST", "/api/instances/web/snapshots", Some(snap("antes")))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, _) = app
            .call("POST", "/api/instances/web/snapshots", Some(snap("-mal")))
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        for (name, text, expected) in [
            ("antes", "nueva".to_owned(), StatusCode::NO_CONTENT),
            ("antes", "x".repeat(501), StatusCode::BAD_REQUEST),
            ("otra", "nueva".to_owned(), StatusCode::NOT_FOUND),
        ] {
            let path = format!("/api/instances/web/snapshots/{name}");
            let body = Some(json!({"description": text}));
            assert_eq!(app.call("PATCH", &path, body).await.0, expected);
        }
        // Con instantáneas el disco no crece; volver exige la VM apagada.
        let (st, _) = app
            .call("PATCH", "/api/instances/web", Some(json!({"disk_gb": 30})))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, _) = post(&app, "snapshots/antes/revert", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, _) = post(&app, "snapshots/antes/revert", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = post(&app, "snapshots/otra/revert", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (_, list) = app.call("GET", "/api/instances/web/snapshots", None).await;
        assert_eq!(list[0]["name"], "antes");
        assert_eq!(list[0]["description"], "nueva");
        let (st, _) = app
            .call("DELETE", "/api/instances/web/snapshots/antes", None)
            .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (_, list) = app.call("GET", "/api/instances/web/snapshots", None).await;
        assert_eq!(list, json!([]));
        assert!(
            app.node
                .calls()
                .contains(&"snapshot Revert antes".to_owned())
        );
        let (_, ev) = app.call("GET", "/api/instances/web/events", None).await;
        assert_eq!(ev[0]["action"], "snapshot_delete");
    }

    #[tokio::test]
    async fn a_snapshot_with_memory_leaves_the_vm_hibernated_when_reverted() {
        use std::sync::atomic::Ordering::SeqCst;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let body = |name: &str| Some(json!({"name": name, "ram": true}));
        let list = async || {
            app.call("GET", "/api/instances/web/snapshots", None)
                .await
                .1
        };

        // Si falla no se apunta, y la VM sigue en marcha.
        app.node.fail_migration.store(true, SeqCst);
        let (st, v) = post(&app, "snapshots", body("viva")).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        assert_eq!(finish(&app, &v).await["status"], "failed");
        assert_eq!(list().await, json!([]));

        app.node.fail_migration.store(false, SeqCst);
        let (_, v) = post(&app, "snapshots", body("viva")).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert_eq!(list().await[0]["ram"], true);
        let (st, _) = post(&app, "snapshots", body("viva")).await;
        assert_eq!(st, StatusCode::CONFLICT, "nombre repetido");

        let state = async || {
            let (_, v) = app.call("GET", "/api/instances/web", None).await;
            v["observed_state"].as_str().unwrap().to_owned()
        };
        let revert =
            async |query: &str| post(&app, &format!("snapshots/viva/revert{query}"), None).await;
        assert_eq!(state().await, "running");
        assert_eq!(revert("").await.0, StatusCode::CONFLICT);
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, _) = post(&app, "snapshots", body("apagada")).await;
        assert_eq!(
            st,
            StatusCode::CONFLICT,
            "apagada no hay memoria que guardar"
        );

        assert_eq!(revert("?ram=false").await.0, StatusCode::NO_CONTENT);
        assert_eq!(state().await, "stopped");
        assert_eq!(revert("").await.0, StatusCode::NO_CONTENT);
        assert_eq!(state().await, "hibernated");
        post(&app, "start", None).await;
        assert!(app.node.calls().contains(&"wake".to_owned()));

        post(&app, "stop", Some(json!({"force": true}))).await;
        sqlx::query("UPDATE instances SET memory_mb = 4096")
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, v) = revert("").await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v["error"].as_str().unwrap().contains("hardware"), "{v}");
    }

    #[tokio::test]
    async fn the_history_can_be_filtered_and_links_to_the_task() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let (_, task) = post(&app, "hibernate", None).await;
        finish(&app, &task).await;
        post(&app, "start", None).await;
        // Hibernada ya no está: volver a una instantánea que no existe falla.
        post(&app, "snapshots/nada/revert", None).await;
        sqlx::query("UPDATE instance_events SET at = 1000, user_id = NULL WHERE action = 'create'")
            .execute(&app.pool)
            .await
            .unwrap();
        let events = async |query: &str| -> Vec<Value> {
            let path = format!("/api/instances/web/events{query}");
            let (st, v) = app.call("GET", &path, None).await;
            assert_eq!(st, StatusCode::OK, "{v}");
            v.as_array().unwrap().clone()
        };
        let actions = async |query: &str| -> Vec<String> {
            let name = |e: &Value| e["action"].as_str().unwrap().to_owned();
            events(query).await.iter().map(name).collect()
        };
        let all = ["snapshot_revert", "start", "hibernate", "create"];
        assert_eq!(actions("").await, all);
        assert_eq!(actions("?failed=true").await, all[..1]);
        assert_eq!(actions("?failed=false").await, all[1..]);
        assert_eq!(actions("?action=start").await, all[1..2]);
        assert_eq!(actions("?since=1001").await, all[..3]);
        assert_eq!(actions("?until=1000").await, all[3..]);
        assert_eq!(actions("?user=ADM").await, all[..3]);
        assert_eq!(actions("?user=nidal").await, all[3..]);

        let list = events("").await;
        assert_eq!(list[2]["task_id"], task["task_id"]);
        assert_eq!(list[1]["task_id"], Value::Null);
        assert!(list.iter().all(|e| e["ms"].is_i64()), "{list:?}");
    }

    /// Discos, tarjetas y ajustes en el alta, sin encender; si algo falla no queda nada a medias.
    #[tokio::test]
    async fn create_with_disks_nics_and_settings() {
        let app = TestApp::new().await;
        let mut body = create_body(Some("web"));
        body["start"] = json!(false);
        body["tags"] = json!(["prod"]);
        body["start_order"] = json!(3);
        body["data_disks"] = json!([{"size_gb": 5}, {"size_gb": 7}]);
        body["extra_nics"] = json!([{"network": "nada"}]);
        let (st, _) = app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (_, list) = app.call("GET", "/api/instances", None).await;
        assert_eq!(list, json!([]));

        body["extra_nics"] = json!([{"network": "default", "model": "e1000"}]);
        let (st, vm) = app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(st, StatusCode::CREATED, "{vm}");
        assert_eq!(vm["observed_state"], "stopped");
        assert_eq!(
            (&vm["tags"], &vm["start_order"]),
            (&json!(["prod"]), &json!(3))
        );
        assert_eq!(vm["data_disks"], json!([disk_view(1, 5), disk_view(2, 7)]));
        assert_eq!(vm["extra_nics"][0]["model"], "e1000");
        assert_ne!(vm["extra_nics"][0]["ip"], vm["ip"]);
        assert!(!app.node.calls().contains(&"start".to_owned()));
        let (st, _) = post(&app, "start", None).await;
        assert_eq!(st, StatusCode::OK);

        // La cuota cuenta todos los discos: 10 + 12 que ya hay, y otros tantos no caben en 40.
        app.call("PUT", "/api/quota", Some(json!({"disk_gb": 40})))
            .await;
        body["name"] = json!("otra");
        let (st, _) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CONFLICT);
    }

    async fn finish(app: &TestApp, v: &Value) -> Value {
        let task = v["task_id"].as_str().expect("task_id").to_owned();
        for _ in 0..100 {
            let (_, t) = app.call("GET", &format!("/api/tasks/{task}"), None).await;
            if t["status"] != "running" {
                return t;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("la tarea {task} no acaba");
    }

    /// Copias: a mano, restaurar (solo apagada), a imagen y programadas con poda.
    #[tokio::test]
    async fn backups_manual_restore_image_and_jobs() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let (st, v) = post(&app, "backup", None).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        let t = finish(&app, &v).await;
        assert_eq!(
            (&t["status"], &t["target_name"]),
            (&json!("succeeded"), &json!("web"))
        );
        let (_, list) = app.call("GET", "/api/backups?instance=web", None).await;
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
        assert_eq!(list[0]["instance_name"], "web");
        assert_eq!(list[0]["job"], Value::Null);
        let bid = list[0]["id"].as_str().unwrap().to_owned();
        let restore = format!("/api/backups/{bid}/restore");
        let (st, _) = app.call("POST", &restore, None).await;
        assert_eq!(st, StatusCode::CONFLICT, "con la VM encendida no");
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, v) = app.call("POST", &restore, None).await;
        assert_eq!(st, StatusCode::ACCEPTED);
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, ev) = app.call("GET", "/api/instances/web/events", None).await;
        assert_eq!(ev[0]["action"], "restore");

        let img = format!("/api/backups/{bid}/image");
        let (st, _) = app.call("POST", &img, Some(json!({"name": "x.iso"}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, v) = app
            .call("POST", &img, Some(json!({"name": "web-copia"})))
            .await;
        assert_eq!(st, StatusCode::ACCEPTED);
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (st, _) = app
            .call("POST", &img, Some(json!({"name": "web-copia"})))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Programada: valida, guarda 2 por VM y borra las viejas.
        let bad = json!({"name": "noche", "days": [7], "time": "3:00", "keep_last": 0});
        let (st, v) = app.call("POST", "/api/backup-jobs", Some(bad)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(v["fields"].as_array().unwrap().len(), 3, "{v}");
        let job =
            json!({"name": "noche", "days": [1, 2, 3, 4, 5], "time": "03:00", "keep_last": 2});
        let (st, j) = app
            .call("POST", "/api/backup-jobs", Some(job.clone()))
            .await;
        assert_eq!(st, StatusCode::CREATED, "{j}");
        assert_eq!(j["days"], json!([1, 2, 3, 4, 5]));
        let (st, _) = app.call("POST", "/api/backup-jobs", Some(job)).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let run = format!("/api/backup-jobs/{}/run", j["id"].as_str().unwrap());
        for _ in 0..3 {
            let (st, v) = app.call("POST", &run, None).await;
            assert_eq!(st, StatusCode::ACCEPTED);
            assert_eq!(finish(&app, &v).await["status"], "succeeded");
        }
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let by_job = list
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["job"] == "noche")
            .count();
        assert_eq!(by_job, 2, "{list}");
        assert_eq!(list.as_array().unwrap().len(), 3, "la manual se queda");
        assert_eq!(
            app.node
                .calls()
                .iter()
                .filter(|c| c.starts_with("delete_backup"))
                .count(),
            1
        );
        // Borrar la VM no borra sus copias; restaurar ya no puede.
        app.call("DELETE", "/api/instances/web", None).await;
        let (_, list) = app.call("GET", "/api/backups", None).await;
        assert_eq!(list.as_array().unwrap().len(), 3);
        assert_eq!(list[0]["instance_id"], Value::Null);
        let (st, _) = app.call("POST", &restore, None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, _) = app
            .call("DELETE", &format!("/api/backups/{bid}"), None)
            .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
    }

    /// Una copia protegida no se borra ni cuenta para las que guarda su tarea; las notas se cambian
    /// con VM.Backup y la protección, solo con Datastore.Allocate.
    #[tokio::test]
    async fn protected_backups_stay() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let first = json!({"notes": "antes de actualizar", "protected": true});
        let (_, v) = post(&app, "backup", Some(first.clone())).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let list = async || app.call("GET", "/api/backups", None).await.1;
        let manual = list().await[0].clone();
        assert_eq!(manual["notes"], "antes de actualizar");
        assert_eq!(manual["protected"], true);
        let url = |b: &Value| format!("/api/backups/{}", b["id"].as_str().unwrap());

        let job = json!({"name": "n", "days": [1], "time": "03:00", "keep_last": 1});
        let (_, j) = app.call("POST", "/api/backup-jobs", Some(job)).await;
        assert_eq!(j["last_run_at"], Value::Null, "aún no se ha ejecutado");
        let run = format!("/api/backup-jobs/{}/run", j["id"].as_str().unwrap());
        let run = async || {
            let (_, v) = app.call("POST", &run, None).await;
            assert_eq!(finish(&app, &v).await["status"], "succeeded");
        };
        run().await;
        let all = list().await;
        let kept = all.as_array().unwrap().iter().find(|b| b["job"] == "n");
        let kept = kept.unwrap().clone();
        let patch = async |b: &Value, body: Value| app.call("PATCH", &url(b), Some(body)).await.0;
        assert_eq!(
            patch(&kept, json!({"protected": true})).await,
            StatusCode::NO_CONTENT
        );
        run().await;
        run().await;
        let all = list().await;
        assert_eq!(all.as_array().unwrap().len(), 3, "{all}");
        assert!(
            all.as_array()
                .unwrap()
                .iter()
                .any(|b| b["id"] == kept["id"])
        );

        for b in [&manual, &kept] {
            let (st, _) = app.call("DELETE", &url(b), None).await;
            assert_eq!(st, StatusCode::CONFLICT);
        }
        assert_eq!(
            patch(&kept, json!({"notes": "x".repeat(1001)})).await,
            StatusCode::BAD_REQUEST
        );

        let (uid, token) = app.user_with_token("ana").await;
        let notes = Some(json!({"notes": "de ana"}));
        let as_ana = async |method: &str, uri: &str, body: Option<Value>| {
            app.call_as(&token, method, uri, body).await.0
        };
        assert_eq!(
            as_ana("PATCH", &url(&manual), notes.clone()).await,
            StatusCode::NOT_FOUND
        );
        app.call(
            "POST",
            &format!("/api/users/{uid}/grants"),
            Some(json!({"role": "VMUser", "vm": "web"})),
        )
        .await;
        assert_eq!(
            as_ana("PATCH", &url(&manual), notes).await,
            StatusCode::NO_CONTENT
        );
        let off = Some(json!({"protected": false}));
        assert_eq!(
            as_ana("PATCH", &url(&manual), off).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            as_ana("POST", "/api/instances/web/backup", Some(first)).await,
            StatusCode::FORBIDDEN
        );

        // Cambiar una cosa no toca la otra; sin protección, ya se borra.
        assert_eq!(
            patch(&manual, json!({"protected": false})).await,
            StatusCode::NO_CONTENT
        );
        let all = list().await;
        let now = all.as_array().unwrap().iter();
        let now = now.clone().find(|b| b["id"] == manual["id"]).unwrap();
        assert_eq!(
            (&now["notes"], &now["protected"]),
            (&json!("de ana"), &json!(false))
        );
        let (st, _) = app.call("DELETE", &url(&manual), None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
    }

    /// La tarea guarda también una copia por periodo, y borra las demás.
    #[tokio::test]
    async fn jobs_keep_one_backup_per_period() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let job = |daily: u32| {
            Some(
                json!({"name": "n", "days": [1], "time": "03:00", "keep_last": 1, "keep_daily": daily, "keep_monthly": 2}),
            )
        };
        let (st, v) = app.call("POST", "/api/backup-jobs", job(366)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(v["fields"][0]["field"], "keep_daily");
        let (_, j) = app.call("POST", "/api/backup-jobs", job(9)).await;
        let url = format!("/api/backup-jobs/{}", j["id"].as_str().unwrap());
        let (_, j) = app.call("PUT", &url, job(2)).await;
        assert_eq!(
            [&j["keep_daily"], &j["keep_weekly"], &j["keep_monthly"]],
            [2, 0, 2]
        );
        let run = async || {
            let (_, v) = app.call("POST", &format!("{url}/run"), None).await;
            assert_eq!(finish(&app, &v).await["status"], "succeeded");
        };
        // Una copia cada 40 días hacia atrás: siempre en días y meses distintos.
        for age in (0..6).rev() {
            run().await;
            sqlx::query("UPDATE backups SET created_at = created_at - ? WHERE created_at > unixepoch() - 3600")
                .bind(age * 40 * 86400)
                .execute(&app.pool)
                .await
                .unwrap();
        }
        // La última, dos de otros días y dos de otros meses.
        let (_, list) = app.call("GET", "/api/backups", None).await;
        assert_eq!(list.as_array().unwrap().len(), 5, "{list}");
        run().await;
        let (_, list) = app.call("GET", "/api/backups", None).await;
        assert_eq!(list.as_array().unwrap().len(), 5, "{list}");
    }

    /// Una copia vuelve como VM nueva, con la configuración de entonces, aunque la original ya no
    /// exista; si algo falla no queda nada a medias.
    #[tokio::test]
    async fn backup_becomes_a_new_vm() {
        let app = TestApp::new().await;
        let mut body = create_body(Some("web"));
        body["firmware"] = json!("uefi");
        body["tpm"] = json!(true);
        body["secure_boot"] = json!(true);
        app.call("POST", "/api/instances", Some(body)).await;
        post(&app, "stop", Some(json!({"force": true}))).await;
        app.call(
            "POST",
            "/api/instances/web/disks",
            Some(json!({"size_gb": 5})),
        )
        .await;
        let nic = Some(json!({"network": "default", "model": "e1000e"}));
        app.call("POST", "/api/instances/web/nics", nic).await;
        let options = json!({"network": "default", "link_down": true, "rate_mbit": 20});
        app.call("PATCH", "/api/instances/web/nics/1", Some(options))
            .await;
        let notes = Some(json!({"notes": "la \"buena\"", "tags": ["prod"]}));
        app.call("PATCH", "/api/instances/web", notes).await;
        let rules = r#"{"enabled":true,"rules":[]}"#;
        sqlx::query("UPDATE instances SET firewall = ?")
            .bind(rules)
            .execute(&app.pool)
            .await
            .unwrap();
        let (_, v) = post(&app, "backup", None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, old) = app.call("GET", "/api/instances/web", None).await;
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let url = format!("/api/backups/{}/instance", list[0]["id"].as_str().unwrap());
        let named = |name: &str| Some(json!({ "name": name }));

        for (body, want) in [
            (json!({"name": "no válido"}), StatusCode::BAD_REQUEST),
            (json!({"name": "web"}), StatusCode::CONFLICT),
            (json!({"name": "x", "node": "n9"}), StatusCode::NOT_FOUND),
            (json!({"name": "x", "store": "nas"}), StatusCode::NOT_FOUND),
        ] {
            let (st, v) = app.call("POST", &url, Some(body.clone())).await;
            assert_eq!(st, want, "{body}: {v}");
        }
        // Cuenta para la cuota.
        app.call("PUT", "/api/quota", Some(json!({"disk_gb": 16})))
            .await;
        let (st, _) = app.call("POST", &url, named("x")).await;
        assert_eq!(st, StatusCode::CONFLICT);
        app.call("PUT", "/api/quota", Some(json!({}))).await;

        app.call("DELETE", "/api/instances/web", None).await;
        let (st, v) = app.call("POST", &url, named("web")).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, new) = app.call("GET", "/api/instances/web", None).await;
        for key in [
            "vcpus",
            "memory_mb",
            "disk_gb",
            "firmware",
            "tpm",
            "secure_boot",
            "image",
            "cdroms",
            "disk_bus",
            "nic_model",
            "cpu",
            "notes",
            "tags",
            "autostart",
            "start_order",
            "start_delay",
            "shutdown_timeout",
            "network",
            "data_disks",
        ] {
            assert_eq!(new[key], old[key], "{key}");
        }
        assert_eq!(new["observed_state"], "stopped");
        assert_eq!(new["extra_nics"][0]["model"], "e1000e");
        assert_eq!(new["extra_nics"][0]["link_down"], true);
        assert_eq!(new["extra_nics"][0]["rate_mbit"], 20);
        assert_eq!(new["nic_link_down"], false);
        assert_ne!(new["id"], old["id"]);
        assert_ne!(new["mac"], old["mac"]);
        let firewall: String = sqlx::query_scalar("SELECT firewall FROM instances")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        assert_eq!(firewall, rules);
        assert!(app.node.calls().contains(&"restore discos [1]".to_owned()));

        // Falta la imagen de la VM.
        let images = std::mem::take(&mut *app.node.images.lock().unwrap());
        let (st, v) = app.call("POST", &url, named("otra")).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v.to_string().contains("debian-13"), "{v}");
        *app.node.images.lock().unwrap() = images;

        // Copia anterior a la v0.27: vale la configuración de la VM solo mientras exista.
        sqlx::query("UPDATE backups SET config = NULL, instance_id = ?")
            .bind(new["id"].as_str())
            .execute(&app.pool)
            .await
            .unwrap();
        let (_, v) = app.call("POST", &url, named("antigua")).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        app.call("DELETE", "/api/instances/web", None).await;
        let (st, _) = app.call("POST", &url, named("web")).await;
        assert_eq!(st, StatusCode::CONFLICT);
    }

    /// Copias con discos de datos: restaurar devuelve el que se quitó, con su tamaño y contando
    /// para la cuota; una copia antigua no los toca.
    #[tokio::test]
    async fn backups_carry_the_data_disks() {
        let app = TestApp::new().await;
        // El fichero de cada disco no puede pasar de 64 caracteres.
        let name = "a".repeat(63);
        let vm = format!("/api/instances/{name}");
        app.call("POST", "/api/instances", Some(create_body(Some(&name))))
            .await;
        app.call("POST", &format!("{vm}/stop"), Some(json!({"force": true})))
            .await;
        let add = |gb: u32| Some(json!({ "size_gb": gb }));
        let disks = format!("{vm}/disks");
        app.call("POST", &disks, add(5)).await;
        app.call("POST", &disks, add(7)).await;
        let (_, v) = app.call("POST", &format!("{vm}/backup"), None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let saved = json!([disk_view(1, 5), disk_view(2, 7)]);
        assert_eq!(list[0]["data_disks"], saved);
        let file: String = sqlx::query_scalar("SELECT file FROM backups")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert!(nidal_common::is_image_name(
            &nidal_common::backup_disk_file(&file, 3)
        ));

        // Con instantáneas no se quita un disco.
        let snaps = format!("{vm}/snapshots");
        app.call("POST", &snaps, Some(json!({"name": "s"}))).await;
        let (st, _) = app.call("DELETE", &format!("{disks}/1"), None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        app.call("DELETE", &format!("{snaps}/s"), None).await;
        for slot in [1, 2] {
            let (st, _) = app.call("DELETE", &format!("{disks}/{slot}"), None).await;
            assert_eq!(st, StatusCode::NO_CONTENT);
        }
        app.call("POST", &disks, add(3)).await;

        // Crecen 2 + 7 GiB: no caben en la cuota si solo quedan 8.
        let (_, q) = app.call("GET", "/api/quota", None).await;
        let used = q["used"]["disk_gb"].as_u64().unwrap();
        let quota = |gb: u64| Some(json!({ "disk_gb": gb }));
        let bid = list[0]["id"].as_str().unwrap();
        let restore = format!("/api/backups/{bid}/restore");
        app.call("PUT", "/api/quota", quota(used + 8)).await;
        let (st, _) = app.call("POST", &restore, None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        app.call("PUT", "/api/quota", quota(used + 9)).await;
        let (_, v) = app.call("POST", &restore, None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(
            app.node
                .calls()
                .contains(&"restore discos [1, 2]".to_owned())
        );
        let (_, now) = app.call("GET", &vm, None).await;
        assert_eq!(now["data_disks"], saved);

        // A imagen, el disco que se pida.
        let img = format!("/api/backups/{bid}/image");
        let body = |disk: u8| Some(json!({"name": "datos", "disk": disk}));
        let (st, _) = app.call("POST", &img, body(3)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (_, v) = app.call("POST", &img, body(2)).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let calls = app.node.calls();
        assert!(
            calls
                .iter()
                .any(|c| c.starts_with("backup_to_image") && c.contains(".disk2.qcow2"))
        );

        sqlx::query("UPDATE backups SET data_disks = '[]'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let (_, v) = app.call("POST", &restore, None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(app.node.calls().contains(&"restore discos []".to_owned()));
        let (_, now) = app.call("GET", &vm, None).await;
        assert_eq!(now["data_disks"], saved);
    }

    /// Una lista de reservas leída antes de crear una VM no puede llegar al nodo después que la suya.
    #[tokio::test]
    async fn an_older_dhcp_list_does_not_overwrite_a_newer_one() {
        use std::sync::atomic::Ordering;
        use std::time::Duration;
        let app = TestApp::new().await;
        app.node.slow_dhcp.store(true, Ordering::SeqCst);
        let state = app.state.clone();
        let old = tokio::spawn(async move { crate::reconcile::sync_dhcp(&state).await.unwrap() });
        while app.node.slow_dhcp.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let release = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            app.node.release.notify_one();
        };
        let create = app.call("POST", "/api/instances", Some(create_body(Some("web"))));
        let ((st, v), ()) = tokio::join!(create, release);
        assert_eq!(st, StatusCode::CREATED, "{v}");
        old.await.unwrap();
        assert_eq!(app.node.dhcp.lock().unwrap().len(), 1);
    }

    /// Cerrar la pestaña mientras se crea una VM no la deja a medias.
    #[tokio::test]
    async fn a_create_finishes_even_if_the_client_hangs_up() {
        use std::sync::atomic::Ordering;
        use std::time::Duration;
        let app = TestApp::new().await;
        app.node.slow_dhcp.store(true, Ordering::SeqCst);
        let create = app.call("POST", "/api/instances", Some(create_body(Some("web"))));
        let cut = tokio::time::timeout(Duration::from_millis(500), create).await;
        assert!(cut.is_err() && !app.node.slow_dhcp.load(Ordering::SeqCst));
        app.node.release.notify_one();
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let (_, v) = app.call("GET", "/api/instances/web", None).await;
            if v["desired_state"] == "running" {
                return;
            }
        }
        panic!("la VM se quedó a medio crear");
    }

    /// La copia espera a la operación en curso y apunta el tamaño que deja; el disco del sistema
    /// también cuenta para la cuota al restaurar.
    #[tokio::test]
    async fn a_backup_records_the_size_after_waiting() {
        use std::time::Duration;
        let app = TestApp::new().await;
        let (_, vm) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        post(&app, "stop", Some(json!({"force": true}))).await;
        let id = Uuid::parse_str(vm["id"].as_str().unwrap()).unwrap();
        let old = vm["disk_gb"].as_i64().unwrap();
        let resize = async |gb: i64| {
            sqlx::query("UPDATE instances SET disk_gb = ?")
                .bind(gb)
                .execute(&app.state.pool)
                .await
                .unwrap()
        };
        let guard = app.state.locks.lock(id).await;
        let (_, v) = post(&app, "backup", None).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        resize(old + 5).await;
        drop(guard);
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, list) = app.call("GET", "/api/backups", None).await;
        assert_eq!(list[0]["disk_gb"], json!(old + 5));

        resize(old).await;
        let (_, q) = app.call("GET", "/api/quota", None).await;
        let used = q["used"]["disk_gb"].as_i64().unwrap();
        let restore = format!("/api/backups/{}/restore", list[0]["id"].as_str().unwrap());
        for (free, want) in [(4, StatusCode::CONFLICT), (5, StatusCode::ACCEPTED)] {
            let quota = json!({ "disk_gb": used + free });
            app.call("PUT", "/api/quota", Some(quota)).await;
            assert_eq!(app.call("POST", &restore, None).await.0, want);
        }
    }

    /// Copias incrementales: cadena, vuelta a una completa, retención y borrado.
    #[tokio::test]
    async fn incremental_jobs_chain_their_backups() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let body = |incremental: bool| {
            Some(
                json!({"name": "n", "days": [1], "time": "03:00", "keep_last": 3, "incremental": incremental}),
            )
        };
        let (_, j) = app.call("POST", "/api/backup-jobs", body(false)).await;
        assert_eq!(j["incremental"], false);
        let url = format!("/api/backup-jobs/{}", j["id"].as_str().unwrap());
        let (_, j) = app.call("PUT", &url, body(true)).await;
        assert_eq!(j["incremental"], true);
        // Ids de las copias, de la más vieja a la más nueva, y la base de cada una.
        let backups = async || -> Vec<(String, Option<String>)> {
            sqlx::query_as("SELECT id, base_id FROM backups ORDER BY rowid")
                .fetch_all(&app.pool)
                .await
                .unwrap()
        };
        let run = async || {
            let (_, v) = app.call("POST", &format!("{url}/run"), None).await;
            assert_eq!(finish(&app, &v).await["status"], "succeeded");
            backups().await
        };
        // Sin mapa de cambios (VM recién encendida), completa aunque haya una anterior.
        run().await;
        let b = run().await;
        assert!(b.iter().all(|(_, base)| base.is_none()), "{b:?}");
        app.node.backup_base.store(true, Ordering::SeqCst);
        run().await;
        let b = run().await;
        // La primera ya sobra (keep_last = 3): quedan completa ← incremental ← incremental.
        assert_eq!(b.len(), 3);
        assert_eq!(b[1].1.as_ref(), Some(&b[0].0));
        assert_eq!(b[2].1.as_ref(), Some(&b[1].0));
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let shown = list.as_array().unwrap().iter();
        assert_eq!(shown.filter(|b| b["base"].is_string()).count(), 2);

        // Una copia a mano ni parte de la cadena ni la alarga.
        let (_, v) = post(&app, "backup", None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let incremental = app.node.calls();
        let incremental = incremental.iter().filter(|c| c.starts_with("incremental"));
        assert_eq!(incremental.count(), 4);
        sqlx::query("DELETE FROM backups WHERE job_id IS NULL")
            .execute(&app.pool)
            .await
            .unwrap();

        // De una copia parten otras: no se borra. La última sí, salvo con la VM ocupada.
        let del = async |id: &str| {
            let url = format!("/api/backups/{id}");
            app.call("DELETE", &url, None).await.0
        };
        assert_eq!(del(&b[0].0).await, StatusCode::CONFLICT);
        let vm: String = sqlx::query_scalar("SELECT id FROM instances")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        let busy = app.state.locks.lock(vm.parse().unwrap()).await;
        assert_eq!(del(&b[2].0).await, StatusCode::CONFLICT);
        drop(busy);

        // La cadena llegó a keep_last: la siguiente es completa, y las viejas se quedan mientras
        // las necesite alguna de las que se guardan.
        let b = run().await;
        assert_eq!((b.len(), &b[3].1), (4, &None));
        run().await;
        let b = run().await;
        assert_eq!(b.len(), 3, "la cadena vieja se fue entera: {b:?}");
        assert_eq!(b[2].1.as_ref(), Some(&b[1].0));
        assert_eq!(del(&b[2].0).await, StatusCode::NO_CONTENT);
        assert_eq!(del(&b[1].0).await, StatusCode::NO_CONTENT);
    }

    /// Migración en vivo (docs/fase8-plan.md, S5): exige VM encendida y compartida; si el envío
    /// falla, la VM sigue en el origen y el destino la suelta sin borrar discos.
    #[tokio::test]
    async fn live_migration_of_a_shared_vm() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        let store = json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(store)).await;
        let (_, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let local: uuid::Uuid = v["id"].as_str().unwrap().parse().unwrap();
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        other.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        sqlx::query(
            "INSERT INTO nodes (id, name, url, cert_fingerprint, created_at)
             VALUES ('n2', 'n2', 'https://192.0.2.7:8007', 'x', 0)",
        )
        .execute(&app.state.pool)
        .await
        .unwrap();
        let live = json!({"node": "n2", "online": true});
        app.node.set_state(local, ObservedState::Running);
        let (st, _) = post(&app, "migrate", Some(live.clone())).await;
        assert_eq!(st, StatusCode::CONFLICT, "disco local");

        let mut body = create_body(Some("db"));
        body["store"] = json!("nas");
        body["tpm"] = json!(true);
        let (_, v) = app.call("POST", "/api/instances", Some(body)).await;
        let id: uuid::Uuid = v["id"].as_str().unwrap().parse().unwrap();
        let url = "/api/instances/db/migrate";
        app.node.set_state(id, ObservedState::Stopped);
        let (st, _) = app.call("POST", url, Some(live.clone())).await;
        assert_eq!(st, StatusCode::CONFLICT, "parada");

        app.node.set_state(id, ObservedState::Running);
        app.node.fail_migration.store(true, Ordering::SeqCst);
        let (_, v) = app.call("POST", url, Some(live.clone())).await;
        assert_eq!(finish(&app, &v).await["status"], "failed");
        assert!(other.calls().contains(&"release_instance".to_owned()));
        assert_eq!(app.node.observe_state(id), ObservedState::Running);
        let (_, v) = app.call("GET", "/api/instances/db", None).await;
        assert_ne!(v["node"], "n2");

        app.node.fail_migration.store(false, Ordering::SeqCst);
        // El origen lo envió todo, pero el destino no lo pudo cargar.
        other.fail_migration.store(true, Ordering::SeqCst);
        let (_, v) = app.call("POST", url, Some(live.clone())).await;
        assert_eq!(finish(&app, &v).await["status"], "failed");
        assert!(!app.node.calls().contains(&"release_instance".to_owned()));
        let (_, v) = app.call("GET", "/api/instances/db", None).await;
        assert_ne!(v["node"], "n2");

        other.fail_migration.store(false, Ordering::SeqCst);
        let fw = json!({"enabled": true, "rules": []});
        app.call("PUT", "/api/instances/db/firewall", Some(fw))
            .await;
        assert!(other.firewall.lock().unwrap().is_empty());
        let (st, v) = app.call("POST", url, Some(live)).await;
        assert_eq!(st, StatusCode::ACCEPTED);
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let calls = app.node.calls();
        assert!(
            calls.contains(&"migrate_to 192.0.2.7:4444".to_owned()),
            "{calls:?}"
        );
        assert!(calls.contains(&"release_instance".to_owned()));
        assert!(!calls.contains(&"delete_instance".to_owned()));
        assert_eq!(other.observe_state(id), ObservedState::Running);
        let (_, v) = app.call("GET", "/api/instances/db", None).await;
        assert_eq!(v["node"], "n2");
        // El destino ya la filtraba al reanudarla, sin esperar a la vuelta periódica.
        assert_eq!(*other.firewall.lock().unwrap(), [(id, 0)]);
        let calls = other.calls();
        let last = |c: &str| calls.iter().rposition(|x| x == c).unwrap();
        assert!(last("apply_firewall") < last("resume"), "{calls:?}");
    }

    /// Una VM que llega a un nodo con el cortafuegos ya activo (clon, copia, migración, HA) no se
    /// enciende sin él.
    #[tokio::test]
    async fn the_firewall_is_applied_before_starting_a_vm() {
        let app = TestApp::new().await;
        let (_, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
        app.node.set_state(id, ObservedState::Stopped);
        sqlx::query("UPDATE instances SET firewall = ?")
            .bind(json!({"enabled": true, "rules": []}).to_string())
            .execute(&app.pool)
            .await
            .unwrap();
        app.node.firewall.lock().unwrap().clear();
        let (st, _) = app.call("POST", "/api/instances/web/start", None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(*app.node.firewall.lock().unwrap(), [(id, 0)]);
        let calls = app.node.calls();
        let last = |c: &str| calls.iter().rposition(|x| x == c).unwrap();
        assert!(last("apply_firewall") < last("start"), "{calls:?}");
    }

    /// Discos en un almacén NFS: el agente lo recibe, el almacén no se puede borrar y, de momento,
    /// la VM no se migra (docs/fase8-plan.md, S1).
    #[tokio::test]
    async fn vm_disks_in_a_thin_pool() {
        let app = TestApp::new().await;
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        other.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        let nodes = || app.state.nodes.write().unwrap();
        nodes().insert("n2".into(), other.clone());
        let pool = nidal_common::ThinPool {
            name: "vg0/vms".into(),
            size: 100,
            free: 60,
            ..Default::default()
        };
        let mut body = create_body(Some("web"));
        body["store"] = json!("vg0/vms");
        let create = async || app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(create().await.0, StatusCode::NOT_FOUND, "nadie lo tiene");
        *other.thin_pools.lock().unwrap() = vec![pool];
        let (_, v) = app.call("GET", "/api/thin-pools", None).await;
        assert_eq!(
            v,
            json!([{"node": "n2", "name": "vg0/vms", "size": 100, "free": 60, "used": 0, "meta_size": 0, "meta_used": 0, "volumes": 0}])
        );
        let (st, v) = create().await;
        assert_eq!(st, StatusCode::CREATED);
        assert_eq!(
            (v["node"].as_str(), v["store"].as_str()),
            (Some("n2"), Some("vg0/vms")),
            "elige el nodo que lo tiene"
        );
        assert!(
            other
                .calls()
                .contains(&"create_instance en vg0/vms".to_owned())
        );
        // Un pool no guarda copias ni es compartido.
        let copy = Some(json!({"store": "vg0/vms"}));
        assert_eq!(post(&app, "backup", copy).await.0, StatusCode::NOT_FOUND);
        post(&app, "stop", Some(json!({"force": true}))).await;
        let ha = Some(json!({"ha": true}));
        let (st, _) = app.call("PATCH", "/api/instances/web", ha).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let clone = Some(json!({"name": "otra", "node": "local"}));
        assert_eq!(post(&app, "clone", clone).await.0, StatusCode::CONFLICT);
        // Al migrar se copian los discos, y llegan al local del destino.
        let (_, v) = post(&app, "migrate", Some(json!({"node": "local"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let calls = app.node.calls();
        assert!(calls.contains(&"create_instance".to_owned()), "{calls:?}");
        assert!(other.calls().contains(&"delete_instance".to_owned()));
        let (_, v) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(
            (v["node"].as_str(), v["store"].as_str()),
            (Some("local"), Some("local"))
        );
        let to_pool = Some(json!({"store": "vg0/vms"}));
        let (st, _) = post(&app, "move-store", to_pool).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "el pool es de otro nodo");
    }

    #[tokio::test]
    async fn vm_disks_in_a_shared_store() {
        let app = TestApp::new().await;
        let mut body = create_body(Some("web"));
        body["store"] = json!("nas");
        let (st, _) = app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "almacén desconocido");
        let store = json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(store)).await;
        let (st, _) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED);
        assert!(
            app.node
                .calls()
                .contains(&"create_instance en nas".to_owned())
        );
        let (st, _) = app.call("DELETE", "/api/backup-stores/nas", None).await;
        assert_eq!(st, StatusCode::CONFLICT, "tiene discos de VMs");
        let ha = Some(json!({"ha": true}));
        let (st, _) = app.call("PATCH", "/api/instances/web", ha.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "HA solo con la VM apagada");
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, v) = app.call("PATCH", "/api/instances/web", ha.clone()).await;
        assert_eq!((st, &v["ha"]), (StatusCode::OK, &json!(true)));
        app.call("POST", "/api/instances", Some(create_body(Some("loc"))))
            .await;
        let force = Some(json!({"force": true}));
        app.call("POST", "/api/instances/loc/stop", force).await;
        let (st, _) = app.call("PATCH", "/api/instances/loc", ha).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "HA con disco local");
        // Mover discos: almacén que exista, distinto del actual y sin dejar una VM HA en local.
        let mv = |store: &str| Some(json!({ "store": store }));
        let (st, _) = app
            .call("POST", "/api/instances/loc/move-store", mv("x"))
            .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _) = app
            .call("POST", "/api/instances/loc/move-store", mv("local"))
            .await;
        assert_eq!(st, StatusCode::CONFLICT, "ya en local");
        let (st, _) = app
            .call("POST", "/api/instances/web/move-store", mv("local"))
            .await;
        assert_eq!(st, StatusCode::CONFLICT, "VM con HA");
        let (st, v) = app
            .call("POST", "/api/instances/loc/move-store", mv("nas"))
            .await;
        assert_eq!(st, StatusCode::ACCEPTED);
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(app.node.calls().contains(&"move_disks a nas".to_owned()));
        let (_, v) = app.call("GET", "/api/instances/loc", None).await;
        assert_eq!(v["store"], "nas");
        // De un NFS a un pool se pasa por el disco local: si el pool no puede, ahí se quedan.
        let pool = nidal_common::ThinPool {
            name: "vg0/vms".into(),
            size: 100,
            free: 60,
            ..Default::default()
        };
        *app.node.thin_pools.lock().unwrap() = vec![pool];
        *app.node.full_store.lock().unwrap() = Some("vg0/vms".into());
        for (to, status, store) in [("vg0/vms", "failed", "local"), ("nas", "succeeded", "nas")] {
            let (_, v) = app
                .call("POST", "/api/instances/loc/move-store", mv(to))
                .await;
            assert_eq!(finish(&app, &v).await["status"], status);
            let (_, v) = app.call("GET", "/api/instances/loc", None).await;
            assert_eq!(v["store"], store);
        }
        let (_, v) = app
            .call("POST", "/api/instances/loc/move-store", mv("local"))
            .await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, v) = app.call("GET", "/api/instances/loc", None).await;
        assert_eq!(v["store"], "local");
        // Migrar no copia discos: el origen la suelta y el destino la adopta.
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        other.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        let (_, v) = post(&app, "migrate", Some(json!({"node": "n2"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(other.calls().contains(&"adopt_instance".to_owned()));
        let calls = app.node.calls();
        assert!(calls.contains(&"release_instance".to_owned()), "{calls:?}");
        assert!(!calls.contains(&"delete_instance".to_owned()), "{calls:?}");
        let (_, v) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(
            (v["node"].as_str(), v["store"].as_str()),
            (Some("n2"), Some("nas"))
        );
        // Clonar en otro nodo: copia el de la origen y el pedido adopta la copia.
        let clone = |name: &str, node: &str| Some(json!({"name": name, "node": node}));
        let (st, _) = post(&app, "clone", clone("c", "n3")).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _) = app
            .call("POST", "/api/instances/loc/clone", clone("c", "n2"))
            .await;
        assert_eq!(st, StatusCode::CONFLICT, "disco local");
        let empty = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state.nodes.write().unwrap().insert("n4".into(), empty);
        let (st, _) = post(&app, "clone", clone("c", "n4")).await;
        assert_eq!(st, StatusCode::CONFLICT, "sin la imagen");
        let (st, v) = post(&app, "clone", clone("c", "local")).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(app.node.calls().contains(&"adopt_instance".to_owned()));
        let calls = other.calls();
        assert!(calls.iter().any(|c| c.starts_with("clone_vm_files de ")));
        assert!(calls.contains(&"release_instance".to_owned()), "{calls:?}");
        assert!(!calls.contains(&"delete_instance".to_owned()), "{calls:?}");
        let (_, v) = app.call("GET", "/api/instances/c", None).await;
        assert_eq!(
            (v["node"].as_str(), v["store"].as_str()),
            (Some("local"), Some("nas"))
        );
        app.call("DELETE", "/api/instances/c", None).await;
        app.call("DELETE", "/api/instances/web", None).await;
        let (st, _) = app.call("DELETE", "/api/backup-stores/nas", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
    }

    /// El modelo de CPU se elige al crear, llega al agente y solo cambia con la VM apagada.
    #[tokio::test]
    async fn cpu_model_per_vm() {
        let app = TestApp::new().await;
        let mut body = create_body(Some("web"));
        body["cpu"] = json!("pentium");
        let (st, _) = app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        body["cpu"] = json!("EPYC");
        let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!((st, &v["cpu"]), (StatusCode::CREATED, &json!("EPYC")));
        let calls = app.node.calls();
        assert!(
            calls.contains(&"start con cpu EPYC".to_owned()),
            "{calls:?}"
        );
        let host = Some(json!({"cpu": "host"}));
        let (st, _) = app.call("PATCH", "/api/instances/web", host.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "solo con la VM apagada");
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, v) = app.call("PATCH", "/api/instances/web", host).await;
        assert_eq!((st, &v["cpu"]), (StatusCode::OK, &json!("host")));
    }

    /// El TPM se elige al crear, llega al agente, pasa al clon y solo cambia con la VM apagada.
    #[tokio::test]
    async fn tpm_per_vm() {
        let app = TestApp::new().await;
        let mut body = create_body(Some("web"));
        body["tpm"] = json!(true);
        let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!((st, &v["tpm"]), (StatusCode::CREATED, &json!(true)));
        let calls = app.node.calls();
        assert!(calls.contains(&"start con tpm".to_owned()), "{calls:?}");
        let off = Some(json!({"tpm": false}));
        let (st, _) = app.call("PATCH", "/api/instances/web", off.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "solo con la VM apagada");
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (_, v) = post(&app, "clone", Some(json!({"name": "c"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, v) = app.call("GET", "/api/instances/c", None).await;
        assert_eq!(v["tpm"], true);
        let (st, v) = app.call("PATCH", "/api/instances/web", off).await;
        assert_eq!((st, &v["tpm"]), (StatusCode::OK, &json!(false)));
    }

    /// Gráfica y balón, con la VM apagada; el límite de CPU, también en marcha. Pasan al clon y a la VM
    /// nueva hecha desde una copia.
    #[tokio::test]
    async fn display_balloon_and_cpu_limit() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        let patch = async |b: Value| app.call("PATCH", "/api/instances/web", Some(b)).await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        for body in [json!({"display": "virtio"}), json!({"balloon": true})] {
            let (st, v) = patch(body).await;
            assert_eq!(st, StatusCode::CONFLICT, "solo con la VM apagada: {v}");
        }
        assert_eq!(
            patch(json!({"cpu_limit": 9})).await.0,
            StatusCode::BAD_REQUEST
        );
        app.node.fail_plug.store(true, Ordering::SeqCst);
        assert_eq!(
            patch(json!({"cpu_limit": 70})).await.0,
            StatusCode::CONFLICT
        );
        let (_, v) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(v["cpu_limit"], Value::Null, "el nodo lo rechazó");
        app.node.fail_plug.store(false, Ordering::SeqCst);
        let (st, v) = patch(json!({"cpu_limit": 150})).await;
        assert_eq!((st, &v["cpu_limit"]), (StatusCode::OK, &json!(150)));
        assert!(
            app.node
                .calls()
                .contains(&"set_cpu_limit Some(150)".to_owned())
        );

        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, v) = patch(json!({"display": "none", "balloon": true})).await;
        assert_eq!((st, &v["display"]), (StatusCode::OK, &json!("none")), "{v}");
        let (st, _) = post(&app, "start", None).await;
        assert!(st.is_success());
        let calls = app.node.calls();
        assert!(
            calls.contains(&"start con None true Some(150)".to_owned()),
            "{calls:?}"
        );
        post(&app, "stop", Some(json!({"force": true}))).await;

        let (_, v) = post(&app, "clone", Some(json!({"name": "c"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, v) = post(&app, "backup", None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, all) = app.call("GET", "/api/backups", None).await;
        let url = format!("/api/backups/{}/instance", all[0]["id"].as_str().unwrap());
        let (_, v) = app.call("POST", &url, Some(json!({"name": "r"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded", "{v}");
        for name in ["c", "r"] {
            let (_, v) = app
                .call("GET", &format!("/api/instances/{name}"), None)
                .await;
            assert_eq!(
                (&v["display"], &v["balloon"], &v["cpu_limit"]),
                (&json!("none"), &json!(true), &json!(150)),
                "{name}"
            );
        }
        let (_, v) = patch(json!({"cpu_limit": 0})).await;
        assert_eq!(v["cpu_limit"], Value::Null);
    }

    /// El nombre cambia en cualquier estado; el reloj y el orden de arranque, con la VM apagada, y pasan
    /// al clon y a la VM hecha desde una copia.
    #[tokio::test]
    async fn rename_clock_and_boot_order() {
        let app = TestApp::new().await;
        let mut body = create_body(Some("web"));
        body["rtc_local"] = json!(true);
        let (_, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(v["rtc_local"], json!(true), "{v}");
        app.call("POST", "/api/instances", Some(create_body(Some("otra"))))
            .await;
        let patch = async |vm: &str, b: Value| {
            app.call("PATCH", &format!("/api/instances/{vm}"), Some(b))
                .await
        };
        assert_eq!(
            patch("web", json!({"name": "otra"})).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            patch("web", json!({"name": "Web"})).await.0,
            StatusCode::BAD_REQUEST
        );
        let (st, v) = patch("web", json!({"name": "tienda"})).await;
        assert_eq!((st, &v["name"]), (StatusCode::OK, &json!("tienda")));
        assert_eq!(
            app.call("GET", "/api/instances/web", None).await.0,
            StatusCode::NOT_FOUND
        );
        for b in [json!({"rtc_local": false}), json!({"boot_order": ["cd0"]})] {
            assert_eq!(
                patch("tienda", b).await.0,
                StatusCode::CONFLICT,
                "en marcha"
            );
        }
        let act = async |what: &str, b: Option<Value>| {
            app.call("POST", &format!("/api/instances/tienda/{what}"), b)
                .await
                .1
        };
        act("stop", Some(json!({"force": true}))).await;
        patch("tienda", json!({"shutdown_timeout": 20, "start_delay": 9})).await;
        let (st, v) = patch("tienda", json!({"boot_order": ["cd0", "disk0"]})).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        act("start", None).await;
        let want = "start con reloj local true y orden cd0 disk0".to_owned();
        assert!(app.node.calls().contains(&want), "{:?}", app.node.calls());
        act("stop", Some(json!({"force": true}))).await;

        let v = act("clone", Some(json!({"name": "c"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let v = act("backup", None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, all) = app.call("GET", "/api/backups", None).await;
        let url = format!("/api/backups/{}/instance", all[0]["id"].as_str().unwrap());
        let (_, v) = app.call("POST", &url, Some(json!({"name": "r"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded", "{v}");
        for name in ["c", "r"] {
            let (_, v) = app
                .call("GET", &format!("/api/instances/{name}"), None)
                .await;
            assert_eq!(
                (&v["rtc_local"], &v["boot_order"]),
                (&json!(true), &json!(["cd0", "disk0"])),
                "{name}"
            );
            assert_eq!(
                (&v["shutdown_timeout"], &v["start_delay"]),
                (&json!(20), &json!(9)),
                "{name}"
            );
        }
    }

    /// Usuario y claves después de crear: el nodo rehace el disco cloud-init, también en marcha.
    #[tokio::test]
    async fn cloud_init_after_create() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let url = "/api/instances/web/cloud-init";
        let (st, v) = app.call("GET", url, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v, json!({"user": "nidal", "ssh_keys": [TEST_KEY]}));
        for (user, keys) in [
            ("root", json!([TEST_KEY])),
            ("ana", json!([])),
            ("ana", json!(["clave"])),
        ] {
            let b = json!({"user": user, "ssh_keys": keys});
            let (st, v) = app.call("PUT", url, Some(b)).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        }
        let new = json!({"user": "ana", "ssh_keys": [TEST_KEY, "ssh-ed25519 BBBB otra"]});
        app.node.fail_plug.store(true, Ordering::SeqCst);
        let (st, _) = app.call("PUT", url, Some(new.clone())).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(app.call("GET", url, None).await.1["user"], "nidal");
        app.node.fail_plug.store(false, Ordering::SeqCst);
        let (st, v) = app.call("PUT", url, Some(new.clone())).await;
        assert_eq!((st, &v), (StatusCode::OK, &new));
        assert_eq!(app.call("GET", url, None).await.1, new);
        let wrote = |app: &TestApp| {
            let calls = app.node.calls();
            calls
                .iter()
                .filter(|c| *c == "write_cloud_init ana 2")
                .count()
        };
        let before = wrote(&app);
        app.call("PUT", url, Some(new.clone())).await;
        assert_eq!(wrote(&app), before, "sin cambios no hay nada que escribir");

        // Un disco importado sin claves no tiene quien las aplique.
        sqlx::query("UPDATE instances SET ssh_keys = '[]'")
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, _) = app.call("PUT", url, Some(new)).await;
        assert_eq!(st, StatusCode::CONFLICT);
    }

    /// Los USB del nodo: cambian en marcha, los da quien puede cambiar el nodo, y atan la VM a él.
    #[tokio::test]
    async fn usb_devices() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        let patch = async |vm: &str, usb: Value| {
            let url = format!("/api/instances/{vm}");
            app.call("PATCH", &url, Some(json!({ "usb": usb }))).await
        };
        for name in ["web", "otra"] {
            app.call("POST", "/api/instances", Some(create_body(Some(name))))
                .await;
        }
        let (st, v) = app.call("GET", "/api/nodes/local/usb", None).await;
        assert_eq!((st, &v[1]["in_use"]), (StatusCode::OK, &json!(true)), "{v}");
        let (st, _) = app.call("GET", "/api/nodes/nadie/usb", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, v) = app.call("GET", "/api/nodes/local/disks", None).await;
        assert_eq!((st, &v[0]["path"]), (StatusCode::OK, &json!("/dev/sda")));
        let (st, _) = app.call("GET", "/api/nodes/nadie/disks", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        assert_eq!(patch("web", json!(["x"])).await.0, StatusCode::BAD_REQUEST);
        for used in ["1-3", "0781:5581"] {
            let (st, v) = patch("web", json!([used])).await;
            assert_eq!(st, StatusCode::CONFLICT, "lo usa el nodo: {v}");
        }
        app.node.fail_plug.store(true, Ordering::SeqCst);
        assert_eq!(patch("web", json!(["1-2"])).await.0, StatusCode::CONFLICT);
        app.node.fail_plug.store(false, Ordering::SeqCst);
        let (_, v) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(v["usb"], json!([]), "el nodo lo rechazó");
        assert_eq!(app.node.calls().last().unwrap(), "set_usb ", "vuelve atrás");

        let (st, v) = patch("web", json!(["1-2", "1-9"])).await;
        assert_eq!((st, &v["usb"]), (StatusCode::OK, &json!(["1-2", "1-9"])));
        assert!(app.node.calls().contains(&"set_usb 1-2 1-9".to_owned()));
        let (st, v) = patch("otra", json!(["1-2"])).await;
        assert_eq!(st, StatusCode::CONFLICT, "es de otra VM: {v}");

        let (st, v) = post(&app, "hibernate", None).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        post(&app, "stop", Some(json!({"force": true}))).await;
        post(&app, "start", None).await;
        let calls = app.node.calls();
        assert!(
            calls.contains(&"start con usb 1-2 1-9".to_owned()),
            "{calls:?}"
        );
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (_, v) = post(&app, "clone", Some(json!({"name": "c"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, v) = app.call("GET", "/api/instances/c", None).await;
        assert_eq!(v["usb"], json!([]), "el clon no se lleva los USB");
    }

    /// Un disco vacío pasa a ser un almacén; lo que diga el nodo, si no lo está, llega a quien lo pidió.
    #[tokio::test]
    async fn a_disk_becomes_a_thin_pool() {
        let app = TestApp::new().await;
        let url = "/api/nodes/local/thin-pools";
        let body = |disk: &str, name: &str| Some(json!({ "disk": disk, "name": name }));
        for bad in ["", "-y", "Datos", "a/b"] {
            let (st, _) = app.call("POST", url, body("/dev/sda", bad)).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
        }
        let made = |c: &String| c.starts_with("create_thin_pool");
        assert!(!app.node.calls().iter().any(made), "no llega al nodo");
        let (st, _) = app.call("POST", url, body("/dev/sda", "datos")).await;
        assert_eq!(st, StatusCode::CREATED);
        let calls = app.node.calls();
        assert!(calls.contains(&"create_thin_pool /dev/sda datos".to_owned()));
        let (st, v) = app.call("POST", url, body("/dev/sdb", "datos")).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v.to_string().contains("no está vacío"), "{v}");
        let other = "/api/nodes/nadie/thin-pools";
        let (st, _) = app.call("POST", other, body("/dev/sda", "datos")).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    /// Reiniciar un servicio espera a que no haya tareas, y el registro es solo de quien cambia el nodo.
    #[tokio::test]
    async fn node_services_and_log() {
        let app = TestApp::new().await;
        let (st, v) = app.call("GET", "/api/nodes/local/services", None).await;
        assert_eq!((st, &v[0]["restartable"]), (StatusCode::OK, &json!(true)));
        let restart = "/api/nodes/local/services/nidal-server.service/restart";
        sqlx::query(
            "INSERT INTO tasks (id, project_id, kind, status, created_at)
             VALUES ('t', ?, 'backup', 'running', 0)",
        )
        .bind(nidal_common::DEFAULT_PROJECT_ID.to_string())
        .execute(&app.pool)
        .await
        .unwrap();
        let (st, _) = app.call("POST", restart, None).await;
        assert_eq!(st, StatusCode::CONFLICT, "cortaría la copia");
        let power = "/api/nodes/local/power";
        let off = |name: &str| Some(json!({ "action": "shutdown", "hostname": name }));
        let (st, _) = app.call("POST", power, off("fake")).await;
        assert_eq!(st, StatusCode::CONFLICT, "cortaría la copia");
        sqlx::query("UPDATE tasks SET status = 'succeeded'")
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, _) = app.call("POST", restart, None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let calls = app.node.calls();
        assert_eq!(
            calls.last().unwrap(),
            "restart_service nidal-server.service"
        );
        let (st, _) = app.call("POST", power, off("otro")).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(app.node.calls().len(), calls.len(), "no llega al nodo");
        let (st, _) = app.call("POST", power, off("fake")).await;
        assert_eq!(st, StatusCode::ACCEPTED);
        assert_eq!(app.node.calls().last().unwrap(), "power Shutdown");

        let settings = "/api/nodes/local/settings";
        let (st, v) = app.call("GET", settings, None).await;
        assert_eq!(
            (st, &v["timezone"]),
            (StatusCode::OK, &json!("Europe/Madrid"))
        );
        let before = app.node.calls().len();
        for bad in [
            json!({ "timezone": "Marte/Base" }),
            json!({ "timezone": "America/Bogota", "dns": { "servers": ["x"] } }),
        ] {
            let (st, v) = app.call("PUT", settings, Some(bad)).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        }
        assert_eq!(app.node.calls().len(), before, "no llega al nodo");
        let good = json!({ "timezone": "America/Bogota" });
        let (st, v) = app.call("PUT", settings, Some(good)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert!(app.node.calls().last().unwrap().contains("America/Bogota"));

        let updates = "/api/nodes/local/updates";
        let (st, v) = app.call("GET", updates, None).await;
        assert_eq!((st, &v["state"]), (StatusCode::OK, &json!("idle")));
        let install = json!({ "action": "install" });
        let (st, _) = app.call("POST", updates, Some(install.clone())).await;
        assert_eq!(st, StatusCode::ACCEPTED);
        assert_eq!(app.node.calls().last().unwrap(), "start_updates Install");

        let log = "/api/nodes/local/log?unit=nidal-*&warnings=true&since=5";
        let (st, v) = app.call("GET", log, None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let line = v[0]["message"].as_str().unwrap();
        assert!(line.contains("nidal-*") && line.contains("true"), "{line}");
        let (st, _) = app.call("GET", "/api/nodes/nadie/log", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);

        let (id, token) = app.user_with_token("ana").await;
        let grants = format!("/api/users/{id}/grants");
        let auditor = json!({ "role": "Auditor", "vm": null });
        let (st, v) = app.call("POST", &grants, Some(auditor)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        let (st, _) = app
            .call_as(&token, "GET", "/api/nodes/local/services", None)
            .await;
        assert_eq!(st, StatusCode::OK);
        for (method, url) in [
            ("GET", log),
            ("POST", restart),
            ("POST", power),
            ("PUT", settings),
            ("POST", updates),
        ] {
            let body = match url {
                _ if url == power => off("fake"),
                _ if url == settings => Some(json!({})),
                _ if url == updates => Some(install.clone()),
                _ => None,
            };
            let (st, _) = app.call_as(&token, method, url, body).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{method}");
        }
    }

    /// Instalar el agente invitado: por defecto sí, se puede quitar y pasa al clon y a la VM nueva
    /// desde una copia; una copia anterior a la v0.40 no lo pide.
    #[tokio::test]
    async fn guest_agent_per_vm() {
        let app = TestApp::new().await;
        let asks = async |name: &str| -> bool {
            sqlx::query_scalar("SELECT guest_agent FROM instances WHERE name = ?")
                .bind(name)
                .fetch_one(&app.pool)
                .await
                .unwrap()
        };
        let mut body = create_body(Some("sin"));
        body["guest_agent"] = json!(false);
        app.call("POST", "/api/instances", Some(body)).await;
        assert!(!asks("sin").await);
        let body = create_body(Some("web"));
        app.call("POST", "/api/instances", Some(body)).await;
        assert!(asks("web").await);
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (_, v) = post(&app, "clone", Some(json!({"name": "c"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(asks("c").await);

        let (_, v) = post(&app, "backup", None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let url = format!("/api/backups/{}/instance", list[0]["id"].as_str().unwrap());
        let (_, v) = app.call("POST", &url, Some(json!({"name": "n"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(asks("n").await);
        sqlx::query("UPDATE backups SET config = json_remove(config, '$.guest_agent')")
            .execute(&app.pool)
            .await
            .unwrap();
        let (_, v) = app.call("POST", &url, Some(json!({"name": "v"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(!asks("v").await);
    }

    /// Secure Boot exige UEFI, llega al agente, pasa al clon y solo cambia con la VM apagada.
    #[tokio::test]
    async fn secure_boot_per_vm() {
        let app = TestApp::new().await;
        let mut body = create_body(Some("web"));
        body["secure_boot"] = json!(true);
        let (st, _) = app.call("POST", "/api/instances", Some(body.clone())).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "con BIOS");
        body["firmware"] = json!("uefi");
        let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!((st, &v["secure_boot"]), (StatusCode::CREATED, &json!(true)));
        let calls = app.node.calls();
        let started = "start con secure boot".to_owned();
        assert!(calls.contains(&started), "{calls:?}");
        let off = Some(json!({"secure_boot": false}));
        let (st, _) = app.call("PATCH", "/api/instances/web", off.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "solo con la VM apagada");
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (_, v) = post(&app, "clone", Some(json!({"name": "c"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, v) = app.call("GET", "/api/instances/c", None).await;
        assert_eq!(v["secure_boot"], true);
        let (st, v) = app.call("PATCH", "/api/instances/web", off).await;
        assert_eq!((st, &v["secure_boot"]), (StatusCode::OK, &json!(false)));

        let bios = Some(create_body(Some("bios")));
        app.call("POST", "/api/instances", bios).await;
        let stop = Some(json!({"force": true}));
        app.call("POST", "/api/instances/bios/stop", stop).await;
        let on = Some(json!({"secure_boot": true}));
        let (st, _) = app.call("PATCH", "/api/instances/bios", on).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "la VM es BIOS");
    }

    /// Una plantilla se marca con la VM apagada, no arranca ni sola ni a mano y vuelve a ser VM.
    #[tokio::test]
    async fn template_flag() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let on = Some(json!({"template": true}));
        let (st, _) = app.call("PATCH", "/api/instances/web", on.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "solo con la VM apagada");
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, v) = app.call("PATCH", "/api/instances/web", on).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            (&v["template"], &v["autostart"]),
            (&json!(true), &json!(false))
        );
        let (st, _) = post(&app, "start", None).await;
        assert_eq!(st, StatusCode::CONFLICT, "una plantilla no arranca");
        let off = Some(json!({"template": false}));
        let (st, v) = app.call("PATCH", "/api/instances/web", off).await;
        assert_eq!((st, &v["template"]), (StatusCode::OK, &json!(false)));
        let (st, _) = post(&app, "start", None).await;
        assert_eq!(st, StatusCode::OK);
    }

    /// Clonar, con la origen encendida o apagada: la copia nace apagada y lleva sus discos, tarjetas con MAC e IP nuevas.
    #[tokio::test]
    async fn clone_copies_disks_and_renews_nics() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let body = Some(json!({"name": "web2"}));
        let hot = Some(json!({"name": "en-marcha"}));
        let (st, v) = post(&app, "clone", hot).await;
        assert_eq!(st, StatusCode::ACCEPTED, "la origen está encendida: {v}");
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        for (vm, state) in [("web", "running"), ("en-marcha", "stopped")] {
            let (_, v) = app.call("GET", &format!("/api/instances/{vm}"), None).await;
            assert_eq!(v["observed_state"], state, "{vm}");
        }
        post(&app, "stop", Some(json!({"force": true}))).await;
        app.call(
            "POST",
            "/api/instances/web/disks",
            Some(json!({"size_gb": 5})),
        )
        .await;
        app.call(
            "POST",
            "/api/instances/web/nics",
            Some(json!({"network": "default"})),
        )
        .await;
        let (st, _) = post(&app, "clone", Some(json!({"name": "web"}))).await;
        assert_eq!(st, StatusCode::CONFLICT, "nombre en uso");
        let (st, _) = post(&app, "clone", Some(json!({"name": "no válido"}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, v) = post(&app, "clone", body).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, a) = app.call("GET", "/api/instances/web", None).await;
        let (_, b) = app.call("GET", "/api/instances/web2", None).await;
        assert_eq!(b["vcpus"], a["vcpus"]);
        assert_eq!(b["data_disks"].as_array().map(Vec::len), Some(1), "{b}");
        assert_eq!(b["extra_nics"].as_array().map(Vec::len), Some(1), "{b}");
        assert_ne!(b["mac"], a["mac"]);
        assert_ne!(b["ip"], a["ip"]);
        let calls = app.node.calls();
        let copy = format!("clone_vm_files de {}", a["id"].as_str().unwrap());
        assert!(calls.contains(&copy), "{calls:?}");
    }

    /// Un clon enlazado sale de una plantilla, que no se toca mientras tenga clones; al mover los
    /// discos del clon a otro almacén se independiza.
    #[tokio::test]
    async fn linked_clones_lock_their_template() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        post(&app, "stop", Some(json!({"force": true}))).await;
        let disk = Some(json!({"size_gb": 5}));
        app.call("POST", "/api/instances/web/disks", disk).await;
        post(&app, "snapshots", Some(json!({"name": "antes"}))).await;
        post(&app, "backup", Some(json!({}))).await;
        let linked = |name: &str| Some(json!({"name": name, "linked": true}));
        let (st, _) = post(&app, "clone", linked("c1")).await;
        assert_eq!(st, StatusCode::CONFLICT, "no es una plantilla");
        let template = |on: bool| Some(json!({ "template": on }));
        app.call("PATCH", "/api/instances/web", template(true))
            .await;
        let (st, v) = post(&app, "clone", linked("c1")).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, web) = app.call("GET", "/api/instances/web", None).await;
        let (_, c1) = app.call("GET", "/api/instances/c1", None).await;
        assert_eq!(c1["linked_to"], web["id"]);
        assert_eq!(web["linked_to"], json!(null));
        let copy = format!("clone_vm_files de {} enlazado", web["id"].as_str().unwrap());
        assert!(app.node.calls().contains(&copy));
        // El clonado completo de un clon enlazado hereda la plantilla.
        let body = Some(json!({"name": "c2"}));
        let (_, v) = app.call("POST", "/api/instances/c1/clone", body).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, c2) = app.call("GET", "/api/instances/c2", None).await;
        assert_eq!(c2["linked_to"], web["id"]);

        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        other.add_image("debian-13", nidal_common::ImageFormat::Qcow2, 1);
        app.state.nodes.write().unwrap().insert("n2".into(), other);
        let store = json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(store)).await;
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let restore = format!("/api/backups/{}/restore", list[0]["id"].as_str().unwrap());
        let nas = Some(json!({"store": "nas"}));
        for (method, path, body) in [
            ("DELETE", "/api/instances/web", None),
            ("PATCH", "/api/instances/web", template(false)),
            ("PATCH", "/api/instances/web", Some(json!({"disk_gb": 50}))),
            ("POST", "/api/instances/web/move-store", nas.clone()),
            (
                "POST",
                "/api/instances/web/snapshots",
                Some(json!({"name": "otra"})),
            ),
            ("POST", "/api/instances/web/snapshots/antes/revert", None),
            ("DELETE", "/api/instances/web/snapshots/antes", None),
            ("DELETE", "/api/instances/web/disks/1", None),
            (
                "PATCH",
                "/api/instances/web/disks/1",
                Some(json!({"size_gb": 9})),
            ),
            ("POST", restore.as_str(), None),
        ] {
            let (st, v) = app.call(method, path, body).await;
            assert_eq!(st, StatusCode::CONFLICT, "{method} {path}: {v}");
            assert!(v.to_string().contains("clones enlazados"), "{path}: {v}");
        }

        // Mover el clon lo aplana: con instantáneas se perderían.
        let snap = Some(json!({"name": "s"}));
        app.call("POST", "/api/instances/c1/snapshots", snap).await;
        let mv = "/api/instances/c1/move-store";
        let (st, _) = app.call("POST", mv, nas.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "clon con instantáneas");
        app.call("DELETE", "/api/instances/c1/snapshots/s", None)
            .await;
        let (_, v) = app.call("POST", mv, nas).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, c1) = app.call("GET", "/api/instances/c1", None).await;
        assert_eq!(c1["linked_to"], json!(null));
        // Migrar en frío con disco local también lo aplana.
        let to = Some(json!({"node": "n2"}));
        let (_, v) = app.call("POST", "/api/instances/c2/migrate", to).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, c2) = app.call("GET", "/api/instances/c2", None).await;
        assert_eq!(c2["linked_to"], json!(null));
        let (st, _) = app.call("DELETE", "/api/instances/web", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT, "ya sin clones enlazados");
    }

    /// Restaurar, convertir y borrar usan el almacén donde está la copia.
    #[tokio::test]
    async fn backups_use_their_own_store() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let nas = Some(json!({"store": "nas"}));
        let (st, _) = post(&app, "backup", nas.clone()).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "almacén desconocido");
        let store = json!({"name": "nas", "server": "nas.lan", "export": "/srv"});
        app.call("POST", "/api/backup-stores", Some(store)).await;
        let (_, v) = post(&app, "backup", nas).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let bid = list[0]["id"].as_str().unwrap().to_owned();
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (_, v) = app
            .call("POST", &format!("/api/backups/{bid}/restore"), None)
            .await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, v) = app
            .call(
                "POST",
                &format!("/api/backups/{bid}/image"),
                Some(json!({"name": "de-nas"})),
            )
            .await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        // En otro nodo, que también monta el almacén.
        let other = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), other.clone());
        let img = format!("/api/backups/{bid}/image");
        let (st, _) = app
            .call("POST", &img, Some(json!({"name": "x", "node": "n3"})))
            .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (_, v) = app
            .call("POST", &img, Some(json!({"name": "en-n2", "node": "n2"})))
            .await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(
            other
                .calls()
                .iter()
                .any(|c| c.starts_with("backup_to_image nas/web-"))
        );
        app.call("DELETE", &format!("/api/backups/{bid}"), None)
            .await;
        let calls = app.node.calls();
        for op in ["backup", "restore", "backup_to_image", "delete_backup"] {
            assert!(
                calls
                    .iter()
                    .any(|c| c.starts_with(&format!("{op} nas/web-"))),
                "{op}: {calls:?}"
            );
        }

        // Las tareas programadas guardan en su almacén, que ya no se puede borrar.
        let job =
            json!({"name": "n", "days": [1], "time": "03:00", "keep_last": 1, "store": "otro"});
        let (st, _) = app.call("POST", "/api/backup-jobs", Some(job)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let job =
            json!({"name": "n", "days": [1], "time": "03:00", "keep_last": 1, "store": "nas"});
        let (st, j) = app.call("POST", "/api/backup-jobs", Some(job)).await;
        assert_eq!((st, &j["store"]), (StatusCode::CREATED, &json!("nas")));
        let run = format!("/api/backup-jobs/{}/run", j["id"].as_str().unwrap());
        let (_, v) = app.call("POST", &run, None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let n = app
            .node
            .calls()
            .iter()
            .filter(|c| c.starts_with("backup nas/"))
            .count();
        assert_eq!(n, 2);
        sqlx::query("DELETE FROM backups")
            .execute(&app.pool)
            .await
            .unwrap();
        let (st, _) = app.call("DELETE", "/api/backup-stores/nas", None).await;
        assert_eq!(st, StatusCode::CONFLICT, "la usa una tarea programada");
    }

    /// Comprobar una copia mira toda su cadena; una dañada estropea las que parten de ella, y la
    /// siguiente de la tarea es completa. Si no se puede comprobar, no cambia nada.
    #[tokio::test]
    async fn verifying_a_backup_checks_its_chain() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        app.node.backup_base.store(true, Ordering::SeqCst);
        let job =
            json!({"name": "n", "days": [1], "time": "03:00", "keep_last": 9, "incremental": true});
        let (_, j) = app.call("POST", "/api/backup-jobs", Some(job)).await;
        let run = format!("/api/backup-jobs/{}/run", j["id"].as_str().unwrap());
        for _ in 0..3 {
            let (_, v) = app.call("POST", &run, None).await;
            assert_eq!(finish(&app, &v).await["status"], "succeeded");
        }
        type Row = (String, String, Option<String>, Option<i64>, Option<String>);
        let rows = async || -> Vec<Row> {
            sqlx::query_as(
                "SELECT id, file, base_id, verified_at, verify_error FROM backups ORDER BY rowid",
            )
            .fetch_all(&app.pool)
            .await
            .unwrap()
        };
        let verify = async |id: &str| {
            let (st, v) = app
                .call("POST", &format!("/api/backups/{id}/verify"), None)
                .await;
            assert_eq!(st, StatusCode::ACCEPTED, "{v}");
            finish(&app, &v).await["status"].clone()
        };
        // La del medio: se comprueban ella y su base, en orden, y no la que viene después.
        let b = rows().await;
        assert_eq!(verify(&b[1].0).await, "succeeded");
        let calls = app.node.calls();
        let calls: Vec<_> = calls
            .iter()
            .filter(|c| c.starts_with("verify_backup"))
            .collect();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[0].contains(&b[0].1) && calls[1].contains(&b[1].1));
        let seen: Vec<_> = rows().await.iter().map(|b| b.3.is_some()).collect();
        assert_eq!(seen, [true, true, false]);

        // Sin respuesta del nodo no se sabe: ninguna queda como dañada.
        app.node.down.store(true, Ordering::SeqCst);
        assert_eq!(verify(&b[2].0).await, "failed");
        app.node.down.store(false, Ordering::SeqCst);
        assert!(rows().await.iter().all(|b| b.4.is_none()));

        *app.node.bad_backup.lock().unwrap() = Some(b[1].1.clone());
        assert_eq!(verify(&b[1].0).await, "failed");
        let bad: Vec<_> = rows().await.iter().map(|b| b.4.is_some()).collect();
        assert_eq!(bad, [false, true, true], "también la que parte de ella");
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let shown = list.as_array().unwrap().iter();
        assert_eq!(shown.filter(|b| b["verify_error"].is_string()).count(), 2);

        let (_, v) = app.call("POST", &run, None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert_eq!(rows().await[3].2, None, "no parte de una dañada");

        // Si el fichero vuelve a estar bien, comprobarla otra vez lo dice.
        *app.node.bad_backup.lock().unwrap() = None;
        assert_eq!(verify(&b[2].0).await, "succeeded");
        assert!(rows().await.iter().all(|b| b.4.is_none()));
        let (st, _) = app
            .call(
                "POST",
                &format!("/api/backups/{}/verify", Uuid::nil()),
                None,
            )
            .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    /// Una tarea con `verify` comprueba al acabar sus copias nuevas y las comprobadas hace casi una
    /// semana, cada una una vez; si hay una dañada, falla, y no lee las que parten de ella.
    #[tokio::test]
    async fn jobs_verify_their_due_backups() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        app.node.backup_base.store(true, Ordering::SeqCst);
        let body = |verify: bool| {
            Some(
                json!({"name": "n", "days": [1], "time": "03:00", "keep_last": 9, "incremental": true, "verify": verify}),
            )
        };
        let (_, j) = app.call("POST", "/api/backup-jobs", body(false)).await;
        assert_eq!(j["verify"], false);
        let path = format!("/api/backup-jobs/{}", j["id"].as_str().unwrap());
        // Cuántas copias se leyeron en cada ejecución.
        let run = async || {
            let read = || {
                let calls = app.node.calls();
                calls
                    .iter()
                    .filter(|c| c.starts_with("verify_backup"))
                    .count()
            };
            let before = read();
            let (_, v) = app.call("POST", &format!("{path}/run"), None).await;
            let status = finish(&app, &v).await["status"].clone();
            (status, read() - before)
        };
        assert_eq!(run().await, (json!("succeeded"), 0));
        let (_, j) = app.call("PUT", &path, body(true)).await;
        assert_eq!(j["verify"], true);
        assert_eq!(
            run().await,
            (json!("succeeded"), 2),
            "las dos sin comprobar"
        );
        assert_eq!(run().await, (json!("succeeded"), 1), "solo la nueva");

        // Pasada una semana se repiten; la primera está dañada y de ella parten las demás.
        sqlx::query("UPDATE backups SET verified_at = verified_at - 7 * 86400")
            .execute(&app.pool)
            .await
            .unwrap();
        let first: String = sqlx::query_scalar("SELECT file FROM backups ORDER BY rowid LIMIT 1")
            .fetch_one(&app.pool)
            .await
            .unwrap();
        *app.node.bad_backup.lock().unwrap() = Some(first);
        assert_eq!(run().await, (json!("failed"), 1));
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let list = list.as_array().unwrap();
        assert_eq!(list.len(), 4, "la copia de hoy se hizo");
        assert!(list.iter().all(|b| b["verify_error"].is_string()));
        // La siguiente es completa, y es la única que toca comprobar.
        assert_eq!(run().await, (json!("succeeded"), 1));
    }

    /// Una copia del almacén `local` se queda en el nodo que la hizo, aunque la VM se mueva.
    #[tokio::test]
    async fn local_backups_stay_on_the_node_that_made_them() {
        let app = TestApp::new().await;
        let (_, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id = v["id"].as_str().unwrap().to_owned();
        let n2 = std::sync::Arc::new(crate::testutil::FakeNode::default());
        app.state
            .nodes
            .write()
            .unwrap()
            .insert("n2".into(), n2.clone());
        let move_to = |node: &'static str| {
            sqlx::query("UPDATE instances SET node_id = ? WHERE id = ?")
                .bind(node)
                .bind(id.clone())
                .execute(&app.pool)
        };
        move_to("n2").await.unwrap();
        let (_, v) = post(&app, "backup", None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (_, list) = app.call("GET", "/api/backups", None).await;
        let bid = list[0]["id"].as_str().unwrap().to_owned();
        let img = format!("/api/backups/{bid}/image");

        // Sin nodo, la imagen se hace en el nodo de la copia; en otro, 409.
        let (st, _) = app
            .call("POST", &img, Some(json!({"name": "x", "node": "local"})))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (_, v) = app.call("POST", &img, Some(json!({"name": "y"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");

        // La VM vuelve al nodo local: restaurar esa copia ya no se puede.
        post(&app, "stop", Some(json!({"force": true}))).await;
        move_to("local").await.unwrap();
        let (st, _) = app
            .call("POST", &format!("/api/backups/{bid}/restore"), None)
            .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let (st, _) = app
            .call("DELETE", &format!("/api/backups/{bid}"), None)
            .await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let calls = n2.calls();
        for op in ["backup", "backup_to_image", "delete_backup"] {
            assert!(
                calls.iter().any(|c| c.starts_with(&format!("{op} web-"))),
                "{op}: {calls:?}"
            );
        }
        assert!(!app.node.calls().iter().any(|c| c.contains("backup")));
    }

    /// Cortafuegos: valida, guarda limpio, aplica solo los activos y queda en el historial.
    #[tokio::test]
    async fn firewall_saved_validated_and_applied() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let (_, fw) = app.call("GET", "/api/instances/web/firewall", None).await;
        assert_eq!(fw, json!({"enabled": false, "rules": [], "groups": []}));
        let bad = json!({"enabled": true, "rules": [{"action": "accept", "proto": "icmp", "port": "22"}]});
        let (st, v) = app
            .call("PUT", "/api/instances/web/firewall", Some(bad))
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        let good = json!({"enabled": true, "rules": [
            {"action": "accept", "proto": "tcp", "port": " 22 ", "source": "192.168.1.0/24", "comment": " ssh "},
            {"action": "accept", "proto": "icmp", "port": ""}
        ]});
        let (st, v) = app
            .call("PUT", "/api/instances/web/firewall", Some(good))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["rules"][0]["port"], "22");
        assert_eq!(v["rules"][0]["comment"], "ssh");
        assert_eq!(v["rules"][1]["port"], Value::Null);
        let (_, fw) = app.call("GET", "/api/instances/web/firewall", None).await;
        assert_eq!(fw, v);
        let id: Uuid = app.call("GET", "/api/instances/web", None).await.1["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(*app.node.firewall.lock().unwrap(), [(id, 2)]);
        let (_, ev) = app.call("GET", "/api/instances/web/events", None).await;
        assert_eq!(ev[0]["action"], "firewall");
        // Una de salida se guarda con su destino; con `source` no vale.
        let rule = |field: &str| {
            json!({"enabled": true, "rules": [
                {"direction": "out", "action": "drop", "proto": "tcp", "port": "25", field: " 10.0.0.0/8 "}
            ]})
        };
        let url = "/api/instances/web/firewall";
        let (st, _) = app.call("PUT", url, Some(rule("source"))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, o) = app.call("PUT", url, Some(rule("dest"))).await;
        assert_eq!(st, StatusCode::OK, "{o}");
        assert_eq!(o["rules"][0]["dest"], "10.0.0.0/8");
        assert_eq!(v["rules"][0]["direction"], "in", "por defecto, entrada");
        // Desactivado: el host deja de filtrar la VM pero las reglas se guardan.
        let off = json!({"enabled": false, "rules": v["rules"]});
        app.call("PUT", "/api/instances/web/firewall", Some(off))
            .await;
        assert!(app.node.firewall.lock().unwrap().is_empty());
        let (_, fw) = app.call("GET", "/api/instances/web/firewall", None).await;
        assert_eq!(fw["rules"].as_array().unwrap().len(), 2);
    }

    /// Cortafuegos del centro de datos: sus reglas van delante de las de cada VM con el
    /// cortafuegos activo, y no encienden el de las VMs que lo tienen apagado.
    #[tokio::test]
    async fn datacenter_firewall_rules_go_before_each_active_vm() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        app.call("POST", "/api/instances", Some(create_body(Some("db"))))
            .await;
        let (_, fw) = app.call("GET", "/api/firewall", None).await;
        assert_eq!(fw, json!({"enabled": false, "rules": [], "groups": []}));
        let bad = json!({"enabled": true, "rules": [{"action": "accept", "proto": "icmp", "port": "22"}]});
        let (st, _) = app.call("PUT", "/api/firewall", Some(bad)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let vm =
            json!({"enabled": true, "rules": [{"action": "accept", "proto": "tcp", "port": "80"}]});
        app.call("PUT", "/api/instances/web/firewall", Some(vm))
            .await;
        let dc = json!({"enabled": true, "rules": [
            {"action": "drop", "proto": "tcp", "port": " 22 ", "source": "10.0.0.0/8"},
            {"action": "accept", "proto": "icmp"}
        ]});
        let (st, v) = app.call("PUT", "/api/firewall", Some(dc)).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["rules"][0]["port"], "22");
        let id: Uuid = app.call("GET", "/api/instances/web", None).await.1["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        // Solo web (db tiene el cortafuegos apagado), con 2 + 1 reglas.
        assert_eq!(*app.node.firewall.lock().unwrap(), [(id, 3)]);
        let (_, fw) = app.call("GET", "/api/firewall", None).await;
        assert_eq!(fw, v);
        let off = json!({"enabled": false, "rules": v["rules"]});
        app.call("PUT", "/api/firewall", Some(off)).await;
        assert_eq!(*app.node.firewall.lock().unwrap(), [(id, 1)]);

        let (_, token) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&token, "GET", "/api/firewall", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }

    /// Cuota: frena altas y crecimientos que la pasarían; bajar y borrar siempre se puede.
    #[tokio::test]
    async fn quota_refuses_what_would_grow_past_it() {
        let app = TestApp::new().await;
        let (_, v) = app.call("GET", "/api/quota", None).await;
        assert_eq!(v["used"], json!({"vcpus": 0, "memory_mb": 0, "disk_gb": 0}));
        let (st, _) = app
            .call("PUT", "/api/quota", Some(json!({"vcpus": 0})))
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, _) = app
            .call(
                "PUT",
                "/api/quota",
                Some(json!({"vcpus": 4, "disk_gb": 25})),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
        for name in ["web", "db"] {
            let (st, v) = app
                .call("POST", "/api/instances", Some(create_body(Some(name))))
                .await;
            assert_eq!(st, StatusCode::CREATED, "{v}");
        }
        let (st, v) = app
            .call("POST", "/api/instances", Some(create_body(Some("x"))))
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v.to_string().contains("vCPU"), "{v}");
        let (_, v) = app.call("GET", "/api/quota", None).await;
        assert_eq!(
            v["used"],
            json!({"vcpus": 4, "memory_mb": 4096, "disk_gb": 20})
        );
        let (st, v) = app
            .call("PATCH", "/api/instances/web", Some(json!({"vcpus": 1})))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
        app.call("DELETE", "/api/instances/db", None).await;
        let (st, v) = app
            .call("PATCH", "/api/instances/web", Some(json!({"disk_gb": 30})))
            .await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        assert!(v.to_string().contains("disco"), "{v}");
        let (_, v) = app.call("GET", "/api/quota", None).await;
        assert_eq!(v["used"]["vcpus"], 1);

        let (_, token) = app.user_with_token("ana").await;
        let (st, _) = app.call_as(&token, "GET", "/api/quota", None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }

    /// Tarjetas extra: IP de la red NAT reservada en el DHCP, y el agente
    /// las recibe en la especificación.
    #[tokio::test]
    async fn extra_nics_added_and_removed() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let nic = json!({"network": "default", "model": "vmxnet3"});
        post(&app, "stop", None).await;
        let (st, v) = app
            .call("POST", "/api/instances/web/nics", Some(nic.clone()))
            .await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert_eq!(
            (v["slot"].as_u64(), v["model"].as_str()),
            (Some(1), Some("vmxnet3"))
        );
        let ip = v["ip"].as_str().unwrap().to_owned();
        assert!(app.node.dhcp.lock().unwrap().iter().any(|h| h.ip == ip));
        let (_, vm) = app.call("GET", "/api/instances/web", None).await;
        assert_ne!(vm["ip"], ip);
        assert_eq!(vm["extra_nics"][0]["mac"], v["mac"]);
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        assert_eq!(spec.extra_nics.len(), 1);
        assert_eq!(spec.extra_nics[0].slot, 1);
        let (st, _) = app
            .call(
                "POST",
                "/api/instances/web/nics",
                Some(json!({"network": "nope"})),
            )
            .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _) = app.call("DELETE", "/api/instances/web/nics/0", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, _) = app.call("DELETE", "/api/instances/web/nics/1", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert!(!app.node.dhcp.lock().unwrap().iter().any(|h| h.ip == ip));
        let (st, _) = app.call("DELETE", "/api/instances/web/nics/1", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    /// Con la VM encendida la tarjeta se conecta en el nodo; si falla, no queda ni en la DB ni en el
    /// DHCP. Las de antes de la v0.21 no tienen puerto propio.
    #[tokio::test]
    async fn extra_nics_hot_plug_rules() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        let nics = "/api/instances/web/nics";
        let nic = Some(json!({"network": "default"}));
        let (_, vm) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        let extra = async || {
            let (_, vm) = app.call("GET", "/api/instances/web", None).await;
            vm["extra_nics"].as_array().unwrap().len()
        };
        for _ in 0..2 {
            let (st, v) = app.call("POST", nics, nic.clone()).await;
            assert_eq!(st, StatusCode::CREATED, "{v}");
        }
        assert_eq!(app.node.dhcp.lock().unwrap().len(), 3);
        let calls = app.node.calls.lock().unwrap().clone();
        assert!(
            calls.contains(&"plug_nic 2 en nidalbr0".to_owned()),
            "{calls:?}"
        );

        app.node.fail_plug.store(true, Ordering::SeqCst);
        let (st, v) = app.call("POST", nics, nic.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        assert!(v.to_string().contains("fallo programado"), "{v}");
        let (st, _) = app.call("DELETE", &format!("{nics}/1"), None).await;
        assert_eq!(st, StatusCode::CONFLICT, "el invitado no la suelta");
        assert_eq!(extra().await, 2);
        assert_eq!(app.node.dhcp.lock().unwrap().len(), 3);
        app.node.fail_plug.store(false, Ordering::SeqCst);

        sqlx::query("UPDATE nics SET fixed_pci = 1 WHERE slot = 2")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        let ports: Vec<_> = spec.extra_nics.iter().map(|n| (n.slot, n.port)).collect();
        assert_eq!(ports, [(1, true), (2, false)]);
        let (st, v) = app.call("DELETE", &format!("{nics}/2"), None).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        let (st, _) = app.call("DELETE", &format!("{nics}/1"), None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _) = app.call("DELETE", &format!("{nics}/1"), None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        app.node.set_state(id, ObservedState::Paused);
        let (st, _) = app.call("POST", nics, nic).await;
        assert_eq!(st, StatusCode::CONFLICT, "en pausa");
        app.node.set_state(id, ObservedState::Stopped);
        let (st, _) = app.call("DELETE", &format!("{nics}/2"), None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert_eq!(extra().await, 0);
    }

    /// Cambiar de red: IP nueva reservada, la misma MAC, y todo como estaba si el nodo falla.
    #[tokio::test]
    async fn nics_change_network() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        app.node.lan_bridge.store(true, Ordering::SeqCst);
        crate::reconcile::reconcile(&app.state, false)
            .await
            .unwrap();
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let nics = "/api/instances/web/nics";
        app.call("POST", nics, Some(json!({"network": "default"})))
            .await;
        let (_, before) = app.call("GET", "/api/instances/web", None).await;
        let id: Uuid = before["id"].as_str().unwrap().parse().unwrap();
        let to = async |slot: u8, net: &str| {
            let body = Some(json!({ "network": net }));
            app.call("PATCH", &format!("{nics}/{slot}"), body).await
        };
        let reserved = || app.node.dhcp.lock().unwrap().len();

        let (st, vm) = to(0, "lan").await;
        assert_eq!(st, StatusCode::OK, "{vm}");
        assert_eq!(
            (&vm["network"], &vm["mac"]),
            (&json!("lan"), &before["mac"])
        );
        assert!(vm["ip"].is_null() && vm["gateway"].is_null(), "{vm}");
        assert_eq!(reserved(), 1);
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        assert_eq!((spec.nic.bridge.as_str(), spec.nic.ip_cidr), ("br0", None));
        let (_, vm) = to(1, "lan").await;
        assert_eq!(vm["extra_nics"][0]["network"], "lan");
        assert_eq!(reserved(), 0);
        let calls = app.node.calls.lock().unwrap().clone();
        for want in ["move_nic 0 a br0", "move_nic 1 a br0"] {
            assert!(calls.contains(&want.to_owned()), "{calls:?}");
        }

        // El nodo falla: sigue en la red de antes, sin IP reservada.
        app.node.fail_plug.store(true, Ordering::SeqCst);
        let (st, v) = to(0, "default").await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        let (_, vm) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!((&vm["network"], reserved()), (&json!("lan"), 0));
        // La misma red no toca el nodo.
        let (st, _) = to(0, "lan").await;
        assert_eq!(st, StatusCode::OK);
        app.node.fail_plug.store(false, Ordering::SeqCst);

        app.node.set_state(id, ObservedState::Stopped);
        let (st, vm) = to(0, "default").await;
        assert_eq!(st, StatusCode::OK, "{vm}");
        assert_eq!((vm["ip"].is_string(), reserved()), (true, 1));
        let (st, _) = to(2, "lan").await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _) = to(0, "nope").await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        app.node.set_state(id, ObservedState::Paused);
        let (st, _) = to(0, "lan").await;
        assert_eq!(st, StatusCode::CONFLICT, "en pausa");
    }

    /// Cable, límite y MAC de una tarjeta: se guardan, llegan al nodo y vuelven atrás si falla.
    #[tokio::test]
    async fn nic_options() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let nics = "/api/instances/web/nics";
        app.call("POST", nics, Some(json!({"network": "default"})))
            .await;
        let (_, before) = app.call("GET", "/api/instances/web", None).await;
        let id: Uuid = before["id"].as_str().unwrap().parse().unwrap();
        let patch = async |slot: u8, mut body: Value| {
            body["network"] = json!("default");
            app.call("PATCH", &format!("{nics}/{slot}"), Some(body))
                .await
        };
        let calls = || app.node.calls.lock().unwrap().clone();

        // En marcha, sin cambiar de IP ni de red.
        let (st, vm) = patch(0, json!({"link_down": true, "rate_mbit": 100})).await;
        assert_eq!(st, StatusCode::OK, "{vm}");
        assert_eq!(
            (&vm["nic_link_down"], &vm["nic_rate_mbit"], &vm["ip"]),
            (&json!(true), &json!(100), &before["ip"])
        );
        assert_eq!(vm["extra_nics"], before["extra_nics"]);
        assert_eq!(calls().last().unwrap(), "set_nic_options 0: fuera, 100");
        assert!(!calls().iter().any(|c| c.starts_with("move_nic")));
        let (_, vm) = patch(1, json!({"rate_mbit": 50})).await;
        assert_eq!(vm["extra_nics"][0]["rate_mbit"], 50);
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        assert!(spec.nic.options.link_down);
        assert_eq!(spec.extra_nics[0].options.rate_mbit, Some(50));
        // Lo que no se manda no cambia; 0 quita el límite.
        let (_, vm) = patch(0, json!({"rate_mbit": 0})).await;
        assert_eq!(
            (&vm["nic_link_down"], &vm["nic_rate_mbit"]),
            (&json!(true), &Value::Null)
        );
        // El nodo falla (o es de una versión anterior): todo como estaba.
        app.node.fail_plug.store(true, Ordering::SeqCst);
        let (st, _) = patch(0, json!({"link_down": false})).await;
        assert_eq!(st, StatusCode::CONFLICT);
        app.node.fail_plug.store(false, Ordering::SeqCst);
        let (_, vm) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(vm["nic_link_down"], true);

        let mac = json!({"mac": "52:54:00:AB:CD:EF"});
        for bad in [
            json!({"mac": "53:54:00:ab:cd:ef"}),
            json!({"rate_mbit": 100_001}),
        ] {
            let (st, _) = patch(0, bad).await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
        }
        let (st, _) = patch(0, mac.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "encendida");
        app.node.set_state(id, ObservedState::Stopped);
        let (st, vm) = patch(0, mac.clone()).await;
        assert_eq!(st, StatusCode::OK, "{vm}");
        assert_eq!(
            (&vm["mac"], &vm["ip"]),
            (&json!("52:54:00:ab:cd:ef"), &before["ip"])
        );
        let reserved = app.node.dhcp.lock().unwrap().clone();
        assert!(reserved.iter().any(|h| h.mac == "52:54:00:ab:cd:ef"));
        let (st, _) = patch(1, mac).await;
        assert_eq!(st, StatusCode::CONFLICT, "MAC repetida");

        // El clon se lleva las opciones, no la MAC.
        let (st, v) = app
            .call(
                "POST",
                "/api/instances/web/clone",
                Some(json!({"name": "copia"})),
            )
            .await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        let (_, copy) = app.call("GET", "/api/instances/copia", None).await;
        assert_eq!(
            (&copy["nic_link_down"], &copy["extra_nics"][0]["rate_mbit"]),
            (&json!(true), &json!(50))
        );
        assert_ne!(copy["mac"], vm["mac"]);
    }

    /// IP fija después de crear la VM: ponerla, cambiarla y quitarla, con las reglas del alta.
    #[tokio::test]
    async fn fixed_ip_changes_after_create() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        app.node.lan_bridge.store(true, Ordering::SeqCst);
        crate::reconcile::reconcile(&app.state, false)
            .await
            .unwrap();
        for name in ["web", "otra"] {
            app.call("POST", "/api/instances", Some(create_body(Some(name))))
                .await;
        }
        let patch = async |vm: &str, slot: u8, body: Value| {
            app.call(
                "PATCH",
                &format!("/api/instances/{vm}/nics/{slot}"),
                Some(body),
            )
            .await
        };
        let lan = |ip: &str| json!({"network": "lan", "ip": ip, "gateway": "192.168.1.1"});
        let moves = || {
            let calls = app.node.calls.lock().unwrap();
            calls.iter().filter(|c| c.starts_with("move_nic")).count()
        };
        let cidr = async |vm: &Value| {
            let id = vm["id"].as_str().unwrap().parse().unwrap();
            let spec = crate::api::instances::load_spec(&app.state, id).await;
            spec.unwrap().nic.ip_cidr
        };

        // Red e IP a la vez; luego, otra IP en la misma red.
        for (ip, want) in [
            ("192.168.1.50/24", "192.168.1.50"),
            ("192.168.1.51/24", "192.168.1.51"),
        ] {
            let (st, vm) = patch("web", 0, lan(ip)).await;
            assert_eq!(st, StatusCode::OK, "{vm}");
            assert_eq!(
                (
                    &vm["ip"],
                    &vm["ip_prefix"],
                    &vm["gateway"],
                    &vm["ip_source"]
                ),
                (
                    &json!(want),
                    &json!(24),
                    &json!("192.168.1.1"),
                    &json!("static")
                )
            );
            assert_eq!(cidr(&vm).await.as_deref(), Some(ip));
        }
        assert_eq!(moves(), 2);
        // Lo mismo otra vez no toca el nodo.
        assert_eq!(
            patch("web", 0, lan("192.168.1.51/24")).await.0,
            StatusCode::OK
        );
        assert_eq!(moves(), 2);

        // La IP de otra VM, la red NAT, una tarjeta adicional y una IP sin puerta de enlace.
        let (st, v) = patch("otra", 0, lan("192.168.1.51/24")).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        let nat = json!({"network": "default", "ip": "10.77.0.9/24", "gateway": "10.77.0.1"});
        let no_gw = json!({"network": "lan", "ip": "192.168.1.60/24"});
        app.call(
            "POST",
            "/api/instances/web/nics",
            Some(json!({"network": "lan"})),
        )
        .await;
        for (slot, body) in [(0, nat), (0, no_gw), (1, lan("192.168.1.60/24"))] {
            let (st, v) = patch("web", slot, body).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        }

        // Si el nodo falla, vuelve la IP anterior.
        app.node.fail_plug.store(true, Ordering::SeqCst);
        let (st, _) = patch("web", 0, lan("192.168.1.60/24")).await;
        assert_eq!(st, StatusCode::CONFLICT);
        app.node.fail_plug.store(false, Ordering::SeqCst);
        let (_, vm) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(
            (&vm["ip"], &vm["ip_prefix"]),
            (&json!("192.168.1.51"), &json!(24))
        );

        // Sin IP: por DHCP.
        let (st, vm) = patch("web", 0, json!({"network": "lan"})).await;
        assert_eq!(st, StatusCode::OK, "{vm}");
        assert!(vm["ip"].is_null() && vm["gateway"].is_null(), "{vm}");
        assert_eq!(cidr(&vm).await, None);

        // Un disco importado sin claves no tiene cloud-init: se rechaza.
        sqlx::query("UPDATE instances SET ssh_keys = '[]' WHERE name = 'web'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let (st, v) = patch("web", 0, lan("192.168.1.50/24")).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        // Instalada desde ISO: se apunta, sin tocar el nodo.
        sqlx::query("UPDATE images SET format = 'iso'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let before = moves();
        let (st, vm) = patch("web", 0, lan("192.168.1.50/24")).await;
        assert_eq!((st, &vm["ip"]), (StatusCode::OK, &json!("192.168.1.50")));
        assert_eq!(moves(), before);
    }

    /// Discos de datos: hasta 3, y el agente los recibe en la especificación.
    #[tokio::test]
    async fn data_disks_added_and_removed() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let disk = json!({"size_gb": 20});
        post(&app, "stop", None).await;
        let (st, _) = app
            .call(
                "POST",
                "/api/instances/web/disks",
                Some(json!({"size_gb": 0})),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        for slot in 1..=3 {
            let (st, v) = app
                .call("POST", "/api/instances/web/disks", Some(disk.clone()))
                .await;
            assert_eq!(
                (st, v["slot"].as_u64()),
                (StatusCode::CREATED, Some(slot)),
                "{v}"
            );
        }
        let (st, _) = app
            .call("POST", "/api/instances/web/disks", Some(disk.clone()))
            .await;
        assert_eq!(st, StatusCode::CONFLICT, "solo 3");
        let (_, vm) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(vm["data_disks"][1], disk_view(2, 20));
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        assert_eq!(spec.data_disks, [1, 2, 3]);
        // Agrandar el disco del sistema no toca los de datos.
        app.call("PATCH", "/api/instances/web", Some(json!({"disk_gb": 30})))
            .await;
        let (_, vm) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(
            (
                vm["disk_gb"].as_u64(),
                vm["data_disks"][0]["size_gb"].as_u64()
            ),
            (Some(30), Some(20))
        );
        let (st, _) = app.call("DELETE", "/api/instances/web/disks/0", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, _) = app.call("DELETE", "/api/instances/web/disks/2", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        assert!(
            app.node
                .calls
                .lock()
                .unwrap()
                .contains(&"delete_data_disk 2".to_owned())
        );
        let (st, v) = app
            .call("POST", "/api/instances/web/disks", Some(disk))
            .await;
        assert_eq!(
            (st, v["slot"].as_u64()),
            (StatusCode::CREATED, Some(2)),
            "reutiliza el hueco"
        );
    }

    /// Con la VM encendida, solo los discos virtio que tienen su propio puerto PCIe.
    #[tokio::test]
    async fn data_disks_hot_plug_rules() {
        let app = TestApp::new().await;
        let disks = "/api/instances/web/disks";
        let disk = Some(json!({"size_gb": 1}));
        let (_, vm) = app
            .call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        for _ in 0..2 {
            let (st, v) = app.call("POST", disks, disk.clone()).await;
            assert_eq!(st, StatusCode::CREATED, "{v}");
        }
        // El 2, como los de antes de la v0.20.
        sqlx::query("UPDATE volumes SET fixed_pci = 1 WHERE slot = 2")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        assert_eq!((spec.data_disks, spec.port_disks), (vec![1, 2], vec![1]));
        let (st, v) = app.call("DELETE", &format!("{disks}/2"), None).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        let (st, _) = app.call("DELETE", &format!("{disks}/1"), None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        app.node.set_state(id, ObservedState::Paused);
        let (st, _) = app.call("POST", disks, disk.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT, "en pausa");
        app.node.set_state(id, ObservedState::Running);
        sqlx::query("UPDATE instances SET disk_bus = 'sata'")
            .execute(&app.state.pool)
            .await
            .unwrap();
        let (st, v) = app.call("POST", disks, disk.clone()).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v.to_string().contains("SATA"), "{v}");
        app.node.set_state(id, ObservedState::Stopped);
        let (st, _) = app.call("POST", disks, disk).await;
        assert_eq!(st, StatusCode::CREATED);
        let (st, _) = app.call("DELETE", &format!("{disks}/2"), None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
    }

    /// Un disco de datos crece con la VM encendida o apagada; ni se reduce ni pasa de la cuota.
    #[tokio::test]
    async fn data_disks_grow_on_and_off() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        post(&app, "stop", None).await;
        let size = |gb: u32| Some(json!({ "size_gb": gb }));
        let disk = "/api/instances/web/disks/1";
        let (st, _) = app.call("PATCH", disk, size(20)).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "aún no tiene ese disco");
        app.call("POST", "/api/instances/web/disks", size(10)).await;
        let (st, v) = app.call("PATCH", disk, size(20)).await;
        assert_eq!(
            (st, &v["slot"], &v["size_gb"]),
            (StatusCode::OK, &json!(1), &json!(20))
        );
        post(&app, "start", None).await;
        let (st, v) = app.call("PATCH", disk, size(30)).await;
        assert_eq!(st, StatusCode::OK, "encendida: {v}");
        for (gb, want) in [
            (30, StatusCode::OK),
            (29, StatusCode::BAD_REQUEST),
            (0, StatusCode::BAD_REQUEST),
            (2049, StatusCode::BAD_REQUEST),
        ] {
            let (st, v) = app.call("PATCH", disk, size(gb)).await;
            assert_eq!(st, want, "{gb}: {v}");
        }
        let (st, _) = app
            .call("PATCH", "/api/instances/web/disks/0", size(50))
            .await;
        assert_eq!(st, StatusCode::CONFLICT, "el del sistema va por la VM");
        let (_, q) = app.call("GET", "/api/quota", None).await;
        let used = q["used"]["disk_gb"].as_u64().unwrap();
        app.call("PUT", "/api/quota", Some(json!({"disk_gb": used + 5})))
            .await;
        let (st, _) = app.call("PATCH", disk, size(36)).await;
        assert_eq!(st, StatusCode::CONFLICT, "pasa de la cuota");
        let (st, _) = app.call("PATCH", disk, size(35)).await;
        assert_eq!(st, StatusCode::OK, "solo cuenta lo que crece");
        post(&app, "snapshots", Some(json!({"name": "s"}))).await;
        app.call("PUT", "/api/quota", Some(json!({}))).await;
        let (st, v) = app.call("PATCH", disk, size(40)).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        assert!(v.to_string().contains("instantáneas"), "{v}");
        let (_, vm) = app.call("GET", "/api/instances/web", None).await;
        assert_eq!(vm["data_disks"][0]["size_gb"], 35);
        let calls = app.node.calls();
        let grown: Vec<_> = calls
            .iter()
            .filter(|c| c.starts_with("resize_data_disk"))
            .collect();
        assert_eq!(
            grown,
            [
                "resize_data_disk 1 a 20",
                "resize_data_disk 1 a 30",
                "resize_data_disk 1 a 35"
            ]
        );
    }

    /// Un disco pasa a otra VM con sus opciones, al primer hueco libre, y solo entre VMs apagadas del
    /// mismo nodo y almacén.
    #[tokio::test]
    async fn a_disk_goes_to_another_vm() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        for (name, bus) in [("a", "sata"), ("b", "virtio")] {
            let mut body = create_body(Some(name));
            body["disk_bus"] = json!(bus);
            body["start"] = json!(false);
            body["data_disks"] = json!([{"size_gb": 5}]);
            let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
            assert_eq!(st, StatusCode::CREATED, "{v}");
        }
        let options = json!({"options": {"ssd": true, "read_mbps": 40, "backup": false}});
        let (st, _) = app
            .call("PATCH", "/api/instances/a/disks/1", Some(options))
            .await;
        assert_eq!(st, StatusCode::OK);
        let give = async |slot: u8, to: &str| {
            let url = format!("/api/instances/a/disks/{slot}/give");
            app.call("POST", &url, Some(json!({ "to": to }))).await
        };
        for (slot, to, want) in [
            (0, "b", StatusCode::CONFLICT),
            (1, "a", StatusCode::CONFLICT),
            (2, "b", StatusCode::NOT_FOUND),
            (1, "nadie", StatusCode::NOT_FOUND),
        ] {
            assert_eq!(give(slot, to).await.0, want, "{slot} a {to}");
        }
        // Lo que lo impide en cada momento, y cómo se quita.
        for (sql, undo) in [
            (
                "UPDATE instances SET protection = 1 WHERE name = 'a'",
                "UPDATE instances SET protection = 0",
            ),
            (
                "UPDATE instances SET store = 'nas' WHERE name = 'a'",
                "UPDATE instances SET store = 'local'",
            ),
        ] {
            let set = async |what: &'static str| {
                sqlx::query(what).execute(&app.pool).await.unwrap();
            };
            set(sql).await;
            assert_eq!(give(1, "b").await.0, StatusCode::CONFLICT, "{sql}");
            set(undo).await;
        }
        for vm in ["a", "b"] {
            app.call("POST", &format!("/api/instances/{vm}/start"), None)
                .await;
            assert_eq!(give(1, "b").await.0, StatusCode::CONFLICT, "{vm} encendida");
            let force = Some(json!({"force": true}));
            app.call("POST", &format!("/api/instances/{vm}/stop"), force)
                .await;
        }
        app.call(
            "POST",
            "/api/instances/a/snapshots",
            Some(json!({"name": "s"})),
        )
        .await;
        assert_eq!(
            give(1, "b").await.0,
            StatusCode::CONFLICT,
            "con instantáneas"
        );
        app.call("DELETE", "/api/instances/a/snapshots/s", None)
            .await;
        app.node.fail_plug.store(true, Ordering::SeqCst);
        assert_eq!(give(1, "b").await.0, StatusCode::CONFLICT, "el nodo falla");
        app.node.fail_plug.store(false, Ordering::SeqCst);
        let (_, a) = app.call("GET", "/api/instances/a", None).await;
        assert_eq!(a["data_disks"].as_array().unwrap().len(), 1);

        let (st, v) = give(1, "b").await;
        assert_eq!(
            (st, &v["slot"], &v["size_gb"]),
            (StatusCode::OK, &json!(2), &json!(5)),
            "{v}"
        );
        assert_eq!(app.node.calls().last().unwrap(), "give_data_disk 1 a 2");
        let (_, a) = app.call("GET", "/api/instances/a", None).await;
        let (_, b) = app.call("GET", "/api/instances/b", None).await;
        assert_eq!(a["data_disks"], json!([]));
        let o = &b["data_disks"][1]["options"];
        assert_eq!(
            (&o["ssd"], &o["read_mbps"], &o["backup"]),
            (&json!(false), &json!(40), &json!(false)),
            "sin SSD, que es de SATA"
        );
        let paths: Vec<String> = sqlx::query_scalar("SELECT path FROM volumes WHERE slot = 2")
            .fetch_all(&app.pool)
            .await
            .unwrap();
        assert_eq!(
            paths,
            [format!(
                "instances/{}/disk2.qcow2",
                b["id"].as_str().unwrap()
            )]
        );
        let (_, h) = app.call("GET", "/api/instances/b/events", None).await;
        assert_eq!(h[0]["action"], "disk_give", "{h}");
    }

    /// Opciones de disco: se guardan, llegan al nodo, vuelven atrás si falla y van en copias y clones.
    #[tokio::test]
    async fn disk_options() {
        use std::sync::atomic::Ordering;
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        app.call(
            "POST",
            "/api/instances/web/disks",
            Some(json!({"size_gb": 10})),
        )
        .await;
        let (_, vm) = app.call("GET", "/api/instances/web", None).await;
        let id: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
        assert_eq!(vm["disk_options"]["discard"], true);
        assert_eq!(vm["data_disks"][0]["options"], vm["disk_options"]);
        let patch = async |slot: u8, options: Value| {
            let url = format!("/api/instances/web/disks/{slot}");
            app.call("PATCH", &url, Some(json!({ "options": options })))
                .await
        };
        // En marcha: los límites y las copias, sí; lo demás, no.
        let (st, v) = patch(0, json!({"read_mbps": 50})).await;
        assert_eq!(
            (st, &v["options"]["read_mbps"]),
            (StatusCode::OK, &json!(50))
        );
        assert_eq!(v["size_gb"], vm["disk_gb"]);
        assert_eq!(
            app.node.calls().last().unwrap(),
            "set_disk_options 0: Writeback Some(50)"
        );
        let (st, _) = patch(1, json!({"backup": false})).await;
        assert_eq!(st, StatusCode::OK);
        let (st, _) = patch(1, json!({"backup": false, "cache": "none"})).await;
        assert_eq!(st, StatusCode::CONFLICT);
        for (slot, bad) in [
            (0, json!({"backup": false})),
            (1, json!({"ssd": true})),
            (1, json!({"write_iops": 0})),
        ] {
            let (st, v) = patch(slot, bad).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        }
        let (st, _) = patch(2, json!({})).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        app.node.fail_plug.store(true, Ordering::SeqCst);
        let (st, _) = patch(0, json!({})).await;
        assert_eq!(st, StatusCode::CONFLICT);
        app.node.fail_plug.store(false, Ordering::SeqCst);
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, _) = patch(0, json!({"read_mbps": 50, "cache": "none"})).await;
        assert_eq!(st, StatusCode::OK);
        let spec = crate::api::instances::load_spec(&app.state, id)
            .await
            .unwrap();
        assert_eq!(spec.disk_options.len(), 2);
        let system = nidal_common::disk_options_at(&spec.disk_options, 0);
        assert_eq!(
            (system.cache, system.read_mbps),
            (nidal_common::DiskCache::None, Some(50))
        );

        // La copia no lleva el disco excluido; la VM que sale de ella, las opciones del sistema.
        let (_, v) = post(&app, "backup", None).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        assert!(app.node.calls().contains(&"backup sin [1]".to_owned()));
        let (_, list) = app.call("GET", "/api/backups", None).await;
        assert_eq!(list[0]["data_disks"], json!([]));
        let url = format!("/api/backups/{}/instance", list[0]["id"].as_str().unwrap());
        let (_, v) = app.call("POST", &url, Some(json!({"name": "nueva"}))).await;
        assert_eq!(finish(&app, &v).await["status"], "succeeded");
        let (st, v) = post(&app, "clone", Some(json!({"name": "copia"}))).await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        for (name, disks) in [("nueva", 0), ("copia", 1)] {
            let (_, vm) = app
                .call("GET", &format!("/api/instances/{name}"), None)
                .await;
            assert_eq!(vm["disk_options"]["cache"], "none", "{name}");
            assert_eq!(vm["data_disks"].as_array().unwrap().len(), disks, "{name}");
        }
        let (_, copy) = app.call("GET", "/api/instances/copia", None).await;
        assert_eq!(copy["data_disks"][0]["options"]["backup"], false);
    }

    /// Disco de VMware: se sube, se convierte en una tarea y arranca sin cloud-init, con SATA y e1000e.
    #[tokio::test]
    async fn imported_disk_boots_without_cloud_init_on_sata_and_e1000() {
        let app = TestApp::new().await;
        let (st, v) = app
            .call_raw("PUT", "/api/images/import/win2019", b"KDMV....".to_vec())
            .await;
        assert_eq!(st, StatusCode::ACCEPTED, "{v}");
        let task = v["task_id"].as_str().unwrap().to_owned();
        let mut status = Value::Null;
        for _ in 0..50 {
            let (_, t) = app.call("GET", &format!("/api/tasks/{task}"), None).await;
            status = t["status"].clone();
            if status != "running" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(status, "succeeded");
        let (st, _) = app
            .call_raw("PUT", "/api/images/import/win2019", b"x".to_vec())
            .await;
        assert_eq!(st, StatusCode::CONFLICT);
        let (st, _) = app
            .call_raw("PUT", "/api/images/import/x.iso", b"x".to_vec())
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let body = json!({"name": "win", "image": "win2019", "vcpus": 2, "memory_mb": 4096,
                          "firmware": "uefi", "disk_bus": "sata", "nic_model": "e1000"});
        let (st, v) = app.call("POST", "/api/instances", Some(body)).await;
        assert_eq!(st, StatusCode::CREATED, "{v}");
        assert_eq!(
            (&v["disk_bus"], &v["nic_model"]),
            (&json!("sata"), &json!("e1000"))
        );
    }

    /// Con la protección puesta no se borra la VM ni sus discos de datos.
    #[tokio::test]
    async fn protection_blocks_deleting_the_vm_and_its_disks() {
        let app = TestApp::new().await;
        app.call("POST", "/api/instances", Some(create_body(Some("web"))))
            .await;
        post(&app, "stop", Some(json!({"force": true}))).await;
        let (st, _) = app
            .call(
                "POST",
                "/api/instances/web/disks",
                Some(json!({"size_gb": 1})),
            )
            .await;
        assert_eq!(st, StatusCode::CREATED);
        let (_, v) = app
            .call(
                "PATCH",
                "/api/instances/web",
                Some(json!({"protection": true})),
            )
            .await;
        assert_eq!(v["protection"], true);
        for (m, uri) in [
            ("DELETE", "/api/instances/web"),
            ("DELETE", "/api/instances/web/disks/1"),
        ] {
            let (st, v) = app.call(m, uri, None).await;
            assert_eq!(st, StatusCode::CONFLICT, "{uri}");
            assert!(v["error"].as_str().unwrap().contains("protegida"));
        }
        app.call(
            "PATCH",
            "/api/instances/web",
            Some(json!({"protection": false})),
        )
        .await;
        let (st, _) = app.call("DELETE", "/api/instances/web", None).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
    }
}
