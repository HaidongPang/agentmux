use agentmux_sdk::{
    Client, CreateDeviceRequest, CreateWorkRequest, GetServerInfoRequest, GetWorkRequest,
    ListWorksRequest, RequestOptions, UpdateWorkResultRequest,
    models::{CreateDeviceBody, CreateWorkBody, UpdateWorkResultBody, WorkResultText},
};
use reqwest::header::{ETAG, IF_MATCH};
use std::{
    net::TcpListener,
    process::{Child, Command, Stdio},
    time::Duration,
};
use url::Url;

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn generated_sdk_creates_and_reads_a_work_across_transports() {
    let scratch = tempfile::tempdir().unwrap();
    let socket = scratch.path().join("daemon.sock");
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin: Url = format!("http://{}/", probe.local_addr().unwrap())
        .parse()
        .unwrap();
    drop(probe);
    let project = scratch.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let config = scratch.path().join("daemon.toml");
    std::fs::write(
        &config,
        format!(
            "[server]\nsocket_path={:?}\nlisten=[{:?}]\n[[projects]]\nid=\"sdk\"\nname=\"SDK\"\nroot={:?}\n",
            socket.to_str().unwrap(), origin.as_str(), project.to_str().unwrap(),
        ),
    ).unwrap();
    let mut daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_agentmux"))
            .env("HOME", scratch.path())
            .arg("daemon")
            .arg("--config")
            .arg(&config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = reqwest::Client::builder()
        .unix_socket(socket)
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let unix = Client::new(client, "http://localhost/".parse().unwrap(), None);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            assert!(
                daemon.0.try_wait().unwrap().is_none(),
                "daemon exited before binding"
            );
            if unix
                .get_server_info(&GetServerInfoRequest {}, RequestOptions::default())
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();

    let credential = unix
        .create_device(
            &CreateDeviceRequest {
                body: CreateDeviceBody::new("sdk test".into()),
            },
            RequestOptions::default(),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let network = Client::new(
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap(),
        origin,
        Some(credential.token),
    );
    let work = unix
        .create_work(
            &CreateWorkRequest {
                body: CreateWorkBody::new("sdk".into(), "create-sdk-work".into()),
            },
            RequestOptions::default(),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(work.result.is_none());
    let target = GetWorkRequest {
        work_id: work.work_id.clone(),
    };
    let observed = network
        .get_work(&target, RequestOptions::default())
        .await
        .unwrap();
    let tag = observed.headers()[ETAG].clone();
    assert_eq!(observed.json().await.unwrap().work_id, work.work_id);

    let mut options = RequestOptions::default();
    options.headers.insert(IF_MATCH, tag);
    options
        .headers
        .insert("idempotency-key", "sdk-result".parse().unwrap());
    let request = UpdateWorkResultRequest {
        work_id: work.work_id.clone(),
        body: UpdateWorkResultBody::new(WorkResultText::new("SDK conclusion".into())),
    };
    let outcome = network
        .update_work_result(&request, options)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(outcome.result.unwrap().text, "SDK conclusion");
    let verified = unix
        .get_work(&target, RequestOptions::default())
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(verified.result.unwrap().text, "SDK conclusion");

    let page = network
        .list_works(
            &ListWorksRequest {
                project_id: "sdk".into(),
                after: None,
            },
            RequestOptions::default(),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page.works[0]["workId"], work.work_id);
}
