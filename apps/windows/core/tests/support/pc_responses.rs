//! Small real-TLS receiver to deterministically lose an effect response.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use http_body_util::{BodyExt, Full};
use hyper::{Request, Response, body::Incoming};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU8, Ordering},
};
use tokio_rustls::TlsAcceptor;

type Counts = Arc<Mutex<HashMap<String, usize>>>;
async fn mock(
    lost_complete_failed: bool,
    delayed_create: bool,
    cancel_after_publication: Option<CancellationToken>,
) -> (
    Arc<PcClient>,
    Counts,
    CancellationToken,
    Arc<tokio::sync::Notify>,
) {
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
        vec![CertificateDer::from(cert.der().to_vec())],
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
    let stop = CancellationToken::new();
    let stopping = stop.clone();
    let counts: Counts = Arc::new(Mutex::new(HashMap::new()));
    let observed = counts.clone();
    let created = Arc::new(tokio::sync::Notify::new());
    let creation = created.clone();
    let state = Arc::new(AtomicU8::new(0));
    tokio::spawn(async move {
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let mut connections = tokio::task::JoinSet::new();
        loop {
            let accepted = tokio::select! { _ = stopping.cancelled() => break, value = listener.accept() => value };
            let (socket, _) = accepted.unwrap();
            let acceptor = acceptor.clone();
            let counts = observed.clone();
            let state = state.clone();
            let transfer_id = transfer_id.clone();
            let server_id = server_id.clone();
            let created = creation.clone();
            let cancel_after_publication = cancel_after_publication.clone();
            connections.spawn(async move {
                let Ok(tls) = acceptor.accept(socket).await else { return; };
                let service = hyper::service::service_fn(move |request: Request<Incoming>| {
                    let counts = counts.clone(); let state = state.clone(); let transfer_id = transfer_id.clone(); let server_id = server_id.clone(); let created = created.clone();
                    let cancel_after_publication = cancel_after_publication.clone();
                    async move {
                        let path = request.uri().path().to_owned();
                        *counts.lock().unwrap().entry(format!("{} {path}", request.method())).or_default() += 1;
                        request.into_body().collect().await.map_err(std::io::Error::other)?;
                        let (status, value) = if path == "/v1/pair" {
                            (201, serde_json::json!({"protocol_version":1,"server_device_id":server_id,"server_name":"PC simulado","credential":URL_SAFE_NO_PAD.encode([1u8;32])}))
                        } else {
                            let mut value = serde_json::json!({"transfer_id":transfer_id,"direction":"upload","file_name":"dato.txt","size_bytes":"4","state":"ready","bytes_transferred":"0"});
                            let status = if path == "/v1/transfers" {
                                value["state"] = "awaiting_acceptance".into();
                                created.notify_one();
                                if delayed_create { tokio::time::sleep(Duration::from_millis(200)).await; }
                                201
                            } else if path.ends_with("/content") {
                                state.store(1, Ordering::Release);
                                value["state"] = "awaiting_verification".into(); value["bytes_transferred"] = "4".into(); value["sha256"] = digest(b"dato").into(); 200
                            } else if path.ends_with("/complete") {
                                state.store(2, Ordering::Release);
                                if let Some(cancel) = cancel_after_publication { cancel.cancel(); }
                                return Err(std::io::Error::other("response intentionally lost"));
                            } else if path.ends_with("/cancel") {
                                value["state"] = "cancelled".into(); 200
                            } else {
                                if state.load(Ordering::Acquire) == 2 {
                                    value["bytes_transferred"] = "4".into();
                                    if lost_complete_failed { value["state"] = "failed".into(); value["error_code"] = "io_error".into(); }
                                    else { value["state"] = "completed".into(); value["sha256"] = digest(b"dato").into(); }
                                }
                                200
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
    let client = PcClient::pair(
        descriptor,
        &new_id(),
        "PC pruebas",
        CancellationToken::new(),
    )
    .await
    .unwrap();
    (Arc::new(client), counts, stop, created)
}
#[tokio::test]
async fn lost_complete_response_is_reconciled_without_replaying_any_effect() {
    for failed in [false, true] {
        let (client, counts, stop, _) = mock(failed, false, None).await;
        let source = TempDir::new().unwrap();
        let file = source.path().join("dato.txt");
        fs::write(&file, b"dato").unwrap();
        let result = client
            .send(
                inspect_selection(vec![file]).unwrap(),
                CancellationToken::new(),
                |_| {},
            )
            .await;
        if failed {
            assert_eq!(result.unwrap_err().code, "io_error");
        } else {
            result.unwrap();
        }
        let counts = counts.lock().unwrap();
        assert_eq!(counts["POST /v1/transfers"], 1);
        assert_eq!(
            counts
                .iter()
                .filter(|(key, _)| key.ends_with("/content"))
                .map(|(_, count)| count)
                .sum::<usize>(),
            1
        );
        assert_eq!(
            counts
                .iter()
                .filter(|(key, _)| key.ends_with("/complete"))
                .map(|(_, count)| count)
                .sum::<usize>(),
            1
        );
        stop.cancel();
    }
}
#[tokio::test]
async fn cancellation_observes_the_create_response_then_cancels_the_known_id() {
    let (client, counts, stop, created) = mock(false, true, None).await;
    let source = TempDir::new().unwrap();
    let file = source.path().join("dato.txt");
    fs::write(&file, b"dato").unwrap();
    let cancel = CancellationToken::new();
    let cancelling = cancel.clone();
    let task = tokio::spawn(async move {
        client
            .send(inspect_selection(vec![file]).unwrap(), cancelling, |_| {})
            .await
    });
    created.notified().await;
    cancel.cancel();
    assert_eq!(task.await.unwrap().unwrap_err().code, "cancelled");
    let counts = counts.lock().unwrap();
    assert_eq!(counts["POST /v1/transfers"], 1);
    assert_eq!(
        counts
            .iter()
            .filter(|(key, _)| key.ends_with("/cancel"))
            .map(|(_, count)| count)
            .sum::<usize>(),
        1
    );
    assert!(!counts.keys().any(|key| key.ends_with("/content")));
    stop.cancel();
}

#[tokio::test]
async fn cancellation_after_the_receiver_publishes_preserves_uncertainty_without_replaying() {
    let cancel = CancellationToken::new();
    let (client, counts, stop, _) = mock(false, false, Some(cancel.clone())).await;
    let source = TempDir::new().unwrap();
    let file = source.path().join("dato.txt");
    fs::write(&file, b"dato").unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    let error = client
        .send(
            inspect_selection(vec![file]).unwrap(),
            cancel,
            move |event| observed.lock().unwrap().push(event),
        )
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
    let counts = counts.lock().unwrap();
    assert_eq!(counts["POST /v1/transfers"], 1);
    assert_eq!(
        counts
            .iter()
            .filter(|(key, _)| key.ends_with("/complete"))
            .map(|(_, count)| count)
            .sum::<usize>(),
        1
    );
    assert!(!counts.keys().any(|key| key.ends_with("/cancel")));
    stop.cancel();
}
