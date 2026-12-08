// Included only by pc_client's unit tests, keeping deadline injection private.
use super::super::*;
use crate::inspect_selection;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::{BodyExt, Full};
use hyper::{Request, Response, body::Incoming};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use std::{
    collections::HashMap,
    fs,
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::TempDir;
use tokio_rustls::TlsAcceptor;

#[derive(Clone, Copy)]
enum Mode {
    Normal,
    StallEmission,
    DelayHeaders,
    UncertainComplete,
}
struct Mock {
    client: Arc<PcClient>,
    counts: Arc<Mutex<HashMap<String, usize>>>,
    content: Arc<tokio::sync::Notify>,
    stop: CancellationToken,
}
impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
fn deadlines() -> Deadlines {
    Deadlines {
        connect: Duration::from_secs(1),
        control: Duration::from_millis(500),
        emission_idle: Duration::from_millis(250),
        upload_response: Duration::from_millis(100),
    }
}
impl Mock {
    async fn new(mode: Mode, bytes: &[u8], deadlines: Deadlines) -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut params = rcgen::CertificateParams::new(vec![TLS_HOST.into()]).unwrap();
        params.not_before = time::OffsetDateTime::now_utc() - time::Duration::days(1);
        params.not_after = time::OffsetDateTime::now_utc() + time::Duration::days(1);
        let cert = params.self_signed(&key).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let descriptor = Descriptor {
            v: 1,
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            server_device_id: new_id(),
            cert_sha256: digest(cert.der()),
            pairing_token: URL_SAFE_NO_PAD.encode([0u8; 32]),
        };
        let server_id = descriptor.server_device_id.clone();
        let transfer_id = new_id();
        let size = bytes.len().to_string();
        let hash = digest(bytes);
        let stop = CancellationToken::new();
        let stopping = stop.clone();
        let counts = Arc::new(Mutex::new(HashMap::new()));
        let observed = counts.clone();
        let content = Arc::new(tokio::sync::Notify::new());
        let received = content.clone();
        let completed = Arc::new(AtomicBool::new(false));
        tokio::spawn(async move {
            let acceptor = TlsAcceptor::from(Arc::new(config));
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let accepted = tokio::select! { _ = stopping.cancelled() => break, value = listener.accept() => value };
                let (socket, _) = accepted.unwrap();
                let acceptor = acceptor.clone();
                let counts = observed.clone();
                let completed = completed.clone();
                let transfer_id = transfer_id.clone();
                let server_id = server_id.clone();
                let size = size.clone();
                let hash = hash.clone();
                let content = received.clone();
                connections.spawn(async move {
                    let Ok(tls) = acceptor.accept(socket).await else { return; };
                    let service = hyper::service::service_fn(move |request: Request<Incoming>| {
                        let counts = counts.clone(); let completed = completed.clone();
                        let transfer_id = transfer_id.clone(); let server_id = server_id.clone();
                        let size = size.clone(); let hash = hash.clone(); let content = content.clone();
                        async move {
                            let path = request.uri().path().to_owned();
                            *counts.lock().unwrap().entry(format!("{} {path}", request.method())).or_default() += 1;
                            if path.ends_with("/content") {
                                content.notify_one();
                                if matches!(mode, Mode::StallEmission) {
                                    futures_util::future::pending::<()>().await;
                                }
                            }
                            let data = request.into_body().collect().await.map_err(std::io::Error::other)?.to_bytes();
                            let (status, value) = if path == "/v1/pair" {
                                (201, serde_json::json!({"protocol_version":1,"server_device_id":server_id,"server_name":"PC TLS","credential":URL_SAFE_NO_PAD.encode([1u8;32])}))
                            } else {
                                let mut value = serde_json::json!({"transfer_id":transfer_id,"direction":"upload","file_name":"dato.bin","size_bytes":size,"state":"ready","bytes_transferred":"0"});
                                let status = if path == "/v1/transfers" { 201 }
                                else if path.ends_with("/content") {
                                    assert_eq!(digest(&data), hash);
                                    if matches!(mode, Mode::DelayHeaders) { tokio::time::sleep(Duration::from_secs(2)).await; }
                                    value["state"] = "awaiting_verification".into();
                                    value["bytes_transferred"] = size.clone().into(); value["sha256"] = hash.clone().into(); 200
                                } else if path.ends_with("/complete") {
                                    if matches!(mode, Mode::UncertainComplete) { return Err(std::io::Error::other("lost complete")); }
                                    completed.store(true, Ordering::Release);
                                    value["state"] = "completed".into(); value["bytes_transferred"] = size.clone().into(); value["sha256"] = hash.clone().into(); 200
                                } else if path.ends_with("/cancel") { value["state"] = "cancelled".into(); 200 }
                                else {
                                    value["state"] = if completed.load(Ordering::Acquire) { "completed" } else { "awaiting_verification" }.into();
                                    value["bytes_transferred"] = size.into(); value["sha256"] = hash.into(); 200
                                };
                                (status, value)
                            };
                            Ok::<_, std::io::Error>(Response::builder().status(status).header("Content-Type", "application/json").body(Full::new(bytes::Bytes::from(serde_json::to_vec(&value).unwrap()))).unwrap())
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls), service).await;
                });
            }
            connections.abort_all();
        });
        let client = PcClient::pair_with_deadlines(
            descriptor,
            &new_id(),
            "PC pruebas",
            CancellationToken::new(),
            deadlines,
        )
        .await
        .unwrap();
        Self {
            client: Arc::new(client),
            counts,
            content,
            stop,
        }
    }
    fn count_suffix(&self, suffix: &str) -> usize {
        self.counts
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.ends_with(suffix))
            .map(|(_, n)| n)
            .sum()
    }
}
fn source(bytes: &[u8]) -> (TempDir, FolderSelection) {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("dato.bin");
    fs::write(&file, bytes).unwrap();
    let selection = inspect_selection(vec![file]).unwrap();
    (dir, selection)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_tls_upload_outlives_the_short_response_and_control_deadlines() {
    let bytes = vec![7u8; BUFFER_SIZE * 40];
    let mock = Mock::new(Mode::Normal, &bytes, deadlines()).await;
    let (_source, selection) = source(&bytes);
    let start = tokio::time::Instant::now();
    mock.client
        .send(selection, CancellationToken::new(), |event| {
            // A slow observer paces body emission without blocking the other runtime
            // worker. Activity remains frequent throughout a >500ms HTTPS PUT.
            if event.state == "streaming" {
                std::thread::sleep(Duration::from_millis(15));
            }
        })
        .await
        .unwrap();
    assert!(start.elapsed() > deadlines().control);
    assert_eq!(mock.count_suffix("/content"), 1);
    assert_eq!(mock.count_suffix("/complete"), 1);
}

#[tokio::test]
async fn stalled_tls_emission_times_out_without_completing() {
    let bytes = vec![3u8; BUFFER_SIZE * 512];
    let mock = Mock::new(Mode::StallEmission, &bytes, deadlines()).await;
    let (_source, selection) = source(&bytes);
    let start = tokio::time::Instant::now();
    let error = tokio::time::timeout(
        Duration::from_secs(3),
        mock.client
            .send(selection, CancellationToken::new(), |_| {}),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(error.code, "timeout");
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(mock.count_suffix("/content"), 1);
    assert_eq!(mock.count_suffix("/complete"), 0);
    assert!(mock.count_suffix("/cancel") > 0);
}

#[tokio::test]
async fn response_deadline_starts_after_body_including_empty_files() {
    for bytes in [vec![], vec![4u8; 4]] {
        let mut limits = deadlines();
        limits.emission_idle = Duration::from_secs(1);
        let mock = Mock::new(Mode::DelayHeaders, &bytes, limits).await;
        let (_source, selection) = source(&bytes);
        let events = Arc::new(Mutex::new(Vec::new()));
        let reported = events.clone();
        let start = tokio::time::Instant::now();
        let error = mock
            .client
            .send(selection, CancellationToken::new(), move |p| {
                reported.lock().unwrap().push(p)
            })
            .await
            .unwrap_err();
        assert_eq!(error.code, "timeout");
        assert!(start.elapsed() >= deadlines().upload_response);
        assert!(start.elapsed() < limits.emission_idle);
        assert_eq!(mock.count_suffix("/complete"), 0);
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .all(|event| event.verified_files == 0)
        );
    }
}

#[tokio::test]
async fn cancellation_while_waiting_for_tls_put_response_is_prompt() {
    let bytes = b"dato";
    let mut limits = deadlines();
    limits.upload_response = Duration::from_secs(2);
    let mock = Mock::new(Mode::DelayHeaders, bytes, limits).await;
    let (_source, selection) = source(bytes);
    let cancel = CancellationToken::new();
    let cancelling = cancel.clone();
    let client = mock.client.clone();
    let task = tokio::spawn(async move { client.send(selection, cancelling, |_| {}).await });
    mock.content.notified().await;
    cancel.cancel();
    assert_eq!(
        tokio::time::timeout(Duration::from_millis(500), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .code,
        "cancelled"
    );
    assert_eq!(mock.count_suffix("/complete"), 0);
    assert!(mock.count_suffix("/cancel") > 0);
}

#[tokio::test]
async fn uncertain_complete_never_advances_verified_files_or_replays_effects() {
    let mock = Mock::new(Mode::UncertainComplete, b"dato", deadlines()).await;
    let (_source, selection) = source(b"dato");
    let events = Arc::new(Mutex::new(Vec::new()));
    let reported = events.clone();
    let error = mock
        .client
        .send(selection, CancellationToken::new(), move |p| {
            reported.lock().unwrap().push(p)
        })
        .await
        .unwrap_err();
    assert_eq!(error.code, "confirmation_uncertain");
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .all(|event| event.verified_files == 0)
    );
    assert_eq!(mock.count_suffix("/content"), 1);
    assert_eq!(mock.count_suffix("/complete"), 1);
    assert_eq!(mock.count_suffix("/v1/transfers"), 1);
    assert_eq!(mock.count_suffix("/cancel"), 0);
}
