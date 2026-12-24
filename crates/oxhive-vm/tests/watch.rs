//! The two ends of the conversation with `oxhive-watch`, with its real reader.

use oxhive_vm::{api, auth, manager::Manager, modules::Modules, qemu::Tools, tasks::Tasks};
use oxhive_watch::source::{Reading, Sources, client};
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;

#[tokio::test]
async fn the_reader_understands_what_the_server_tells() {
    let data = std::env::temp_dir().join(format!("oxhive-feed-{}", auth::random_hex(6).unwrap()));
    std::fs::create_dir_all(data.join("watch")).unwrap();
    let (auth, _) = auth::Auth::load(&data).unwrap();
    let manager = Manager::new(data.clone(), data.join("backups"), Tools::find(None).unwrap(), vec!["tcg".into()]).unwrap();
    let settings = serde_json::from_value(json!({ "name": "web", "cores": 2, "memory_mib": 64, "networks": [] })).unwrap();
    manager.create(Some(100), settings, vec![]).await.unwrap();
    // One that is no longer there.
    let drive = data.with_extension("drive");
    std::fs::create_dir(&drive).unwrap();
    manager.add_location("nas", drive.to_str().unwrap()).await.unwrap();
    std::fs::remove_file(drive.join("oxhive-location.json")).unwrap();
    let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
    let closed = SocketAddr::from(([127, 0, 0, 1], 1));
    let modules = Arc::new(Modules { cluster_dir: data.join("cluster"), supervisor: closed });
    let app = api::router(api::App { manager: manager.clone(), tasks, auth: Arc::new(auth), modules });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let vm = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>()).await });

    let read = async |token: &str| {
        let s = Sources { vm, supervisor: closed, cluster_dir: data.join("cluster"), token: token.into(), client: client().unwrap() };
        s.observe().await.vm
    };
    // Without the module there is no token, and an empty one opens nothing.
    for token in ["", "secret"] {
        assert_eq!(read(token).await, Reading::Error("it replied with code 401".into()));
    }
    std::fs::write(data.join("watch").join("api.token"), "secret\n").unwrap();
    assert!(matches!(read("other").await, Reading::Error(_)));
    let Reading::Ok(f) = read("secret").await else { panic!("not understood") };
    assert_eq!((f.vms.len(), f.vms[0].id, f.vms[0].name.as_str(), f.vms[0].status.as_str(), f.vms[0].memory), (1, 100, "web", "stopped", 64 << 20));
    assert_eq!(f.stores.len(), 1, "the backups are on the same drive");
    assert!(f.stores[0].free > 0 && f.stores[0].total > f.stores[0].free && f.backups.unwrap().every_hours.is_none());
    tokio::spawn(manager.clone().watch_storage());
    let nas = loop {
        let Reading::Ok(f) = read("secret").await else { panic!("not understood") };
        if let Some(s) = f.stores.into_iter().nth(1) {
            break s;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert_eq!((nas.name.as_str(), nas.free), ("location-nas", 0));
    assert!(nas.problem.unwrap().contains("not connected"));
    // The browser goes through the session, not through this token.
    let r = client().unwrap().get(format!("http://{vm}/api/alerts")).bearer_auth("secret").send().await.unwrap();
    assert_eq!(r.status().as_u16(), 401);
    manager.disconnect().await;
    std::fs::remove_dir_all(&data).unwrap();
    std::fs::remove_dir_all(&drive).unwrap();
}
