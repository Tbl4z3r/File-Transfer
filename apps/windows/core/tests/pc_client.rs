use file_transfer_core::{
    Engine, inspect_selection,
    model::*,
    pc_client::{PcClient, PcProgress},
};
use std::{
    fs,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct Receiver {
    core: Arc<Engine>,
    _data: TempDir,
    destination: TempDir,
}
impl Receiver {
    async fn new() -> Self {
        let data = TempDir::new().unwrap();
        let core = Engine::open_ephemeral(data.path(), "PC receptor").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        core.start_session(Ipv4Addr::LOCALHOST, port).await.unwrap();
        core.set_receive_enabled(true).unwrap();
        Self {
            core,
            _data: data,
            destination: TempDir::new().unwrap(),
        }
    }
    async fn pair(&self) -> (Arc<PcClient>, String) {
        let id = new_id();
        let client = PcClient::pair(
            self.core.open_pairing_window().unwrap(),
            &id,
            "PC emisor",
            CancellationToken::new(),
        )
        .await
        .unwrap();
        (Arc::new(client), id)
    }
    async fn wait_request(&self) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = self.core.snapshot();
                if snapshot.upload_batch.is_some() || !snapshot.transfers.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
    fn accept(&self) {
        let snapshot = self.core.snapshot();
        if let Some(batch) = snapshot.upload_batch {
            self.core
                .accept_upload_batch(&batch.batch_id, self.destination.path())
                .unwrap();
        } else {
            self.core
                .accept_upload(
                    &snapshot.transfers[0].transfer.transfer_id,
                    self.destination.path(),
                )
                .unwrap();
        }
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.core.stop_session();
    }
}
#[tokio::test]
async fn desktop_single_upload_consent_integrity_progress_and_disconnect() {
    let receiver = Receiver::new().await;
    let (client, id) = receiver.pair().await;
    assert_eq!(client.server_name(), "PC receptor");
    let peer = receiver.core.snapshot().peers.remove(0);
    assert!(peer.is_desktop);
    assert!(!peer.supports_inbox);
    let source = TempDir::new().unwrap();
    let bytes: Vec<_> = (0..BUFFER_SIZE * 4 + 13).map(|i| (i % 251) as u8).collect();
    let file = source.path().join("archivo.bin");
    fs::write(&file, &bytes).unwrap();
    assert_eq!(
        receiver.core.offer_download(&id, &file).unwrap_err().code,
        "invalid_state"
    );
    let events = Arc::new(Mutex::new(Vec::<PcProgress>::new()));
    let reporting = events.clone();
    let sending = client.clone();
    let task = tokio::spawn(async move {
        sending
            .send(
                inspect_selection(vec![file]).unwrap(),
                CancellationToken::new(),
                move |p| reporting.lock().unwrap().push(p),
            )
            .await
    });
    receiver.wait_request().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        fs::read_dir(receiver.destination.path()).unwrap().count(),
        0
    );
    assert!(!task.is_finished());
    receiver.accept();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        fs::read(receiver.destination.path().join("archivo.bin")).unwrap(),
        bytes
    );
    {
        let events = events.lock().unwrap();
        assert!(
            events
                .iter()
                .any(|p| p.state == "streaming" && p.index == 1 && p.total == 1)
        );
        assert_eq!(events.last().unwrap().state, "completed");
        assert_eq!(events.last().unwrap().verified_files, 1);
        assert!(
            events
                .windows(2)
                .all(|pair| pair[0].verified_files <= pair[1].verified_files)
        );
        assert!(
            events
                .iter()
                .any(|p| p.state == "awaiting_verification" && p.verified_files == 1)
        );
        assert_eq!(
            events.last().unwrap().bytes_transferred,
            bytes.len().to_string()
        );
    }
    client.heartbeat().await.unwrap();
    client.disconnect().await.unwrap();
    assert!(receiver.core.snapshot().peers.is_empty());
    assert_eq!(client.heartbeat().await.unwrap_err().code, "unauthorized");
}
#[tokio::test]
async fn desktop_batch_zero_byte_file_and_empty_folder() {
    let receiver = Receiver::new().await;
    let (client, id) = receiver.pair().await;
    let source = TempDir::new().unwrap();
    let a = source.path().join("a.txt");
    let b = source.path().join("b.txt");
    fs::write(&a, b"lote").unwrap();
    fs::write(&b, b"").unwrap();
    let session = receiver.core.snapshot().session.unwrap().session_id;
    assert_eq!(
        receiver
            .core
            .offer_download_batch(&id, vec![a.clone(), b.clone()], &session)
            .unwrap_err()
            .code,
        "invalid_state"
    );
    let events = Arc::new(Mutex::new(Vec::<PcProgress>::new()));
    let reported = events.clone();
    let sending = client.clone();
    let task = tokio::spawn(async move {
        sending
            .send(
                inspect_selection(vec![a, b]).unwrap(),
                CancellationToken::new(),
                move |event| reported.lock().unwrap().push(event),
            )
            .await
    });
    receiver.wait_request().await;
    receiver.accept();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        fs::read(receiver.destination.path().join("a.txt")).unwrap(),
        b"lote"
    );
    assert_eq!(
        fs::read(receiver.destination.path().join("b.txt")).unwrap(),
        b""
    );
    assert_eq!(
        receiver.core.snapshot().upload_batch.unwrap().state,
        file_transfer_core::BatchState::Completed
    );
    {
        let events = events.lock().unwrap();
        assert_eq!(events.first().unwrap().verified_files, 0);
        assert_eq!(events.last().unwrap().verified_files, 2);
        assert!(
            events
                .windows(2)
                .all(|pair| pair[0].verified_files <= pair[1].verified_files)
        );
        assert!(
            events
                .iter()
                .any(|event| event.file_name.as_deref() == Some("b.txt")
                    && event.state == "awaiting_verification"
                    && event.verified_files == 1)
        );
        for verified in [1, 2] {
            assert!(
                events
                    .iter()
                    .any(|event| event.state == "awaiting_verification"
                        && event.verified_files == verified)
            );
        }
    }
    let empty = source.path().join("Carpeta vacía");
    fs::create_dir(&empty).unwrap();
    let sending = client.clone();
    let task = tokio::spawn(async move {
        sending
            .send(
                inspect_selection(vec![empty]).unwrap(),
                CancellationToken::new(),
                |_| {},
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snapshot = receiver.core.snapshot();
            if snapshot.upload_batch.is_some_and(|batch| {
                batch.state == file_transfer_core::BatchState::AwaitingAcceptance
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    receiver.accept();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(receiver.destination.path().join("Carpeta vacía").is_dir());
}
#[tokio::test]
async fn pin_failure_does_not_send_pairing_token_and_descriptor_is_validated() {
    let receiver = Receiver::new().await;
    let descriptor = receiver.core.open_pairing_window().unwrap();
    let mut wrong = descriptor.clone();
    wrong.cert_sha256 = "0".repeat(64);
    assert!(
        PcClient::pair(wrong, &new_id(), "PC", CancellationToken::new())
            .await
            .is_err()
    );
    assert!(receiver.core.snapshot().peers.is_empty());
    let mut invalid = descriptor.clone();
    invalid.v = 2;
    assert_eq!(
        PcClient::pair(invalid, &new_id(), "PC", CancellationToken::new())
            .await
            .err()
            .unwrap()
            .code,
        "invalid_request"
    );
    PcClient::pair(descriptor, &new_id(), "PC", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(receiver.core.snapshot().peers.len(), 1);
}
#[tokio::test]
async fn cancellation_waiting_consent_and_during_batch_stream_removes_partials() {
    let receiver = Receiver::new().await;
    let (client, _) = receiver.pair().await;
    let source = TempDir::new().unwrap();
    let a = source.path().join("a.bin");
    let b = source.path().join("b.bin");
    fs::write(&a, vec![7u8; BUFFER_SIZE * 40]).unwrap();
    fs::write(&b, b"pendiente").unwrap();
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let sending = client.clone();
    let selection = inspect_selection(vec![a.clone()]).unwrap();
    let task = tokio::spawn(async move { sending.send(selection, stop, |_| {}).await });
    receiver.wait_request().await;
    cancel.cancel();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .code,
        "cancelled"
    );
    assert_eq!(
        receiver.core.snapshot().transfers[0].transfer.state,
        TransferState::Cancelled
    );
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let sending = client.clone();
    let selection = inspect_selection(vec![a, b]).unwrap();
    let task = tokio::spawn(async move {
        sending
            .send(selection, stop, move |p| {
                if p.state == "streaming" {
                    cancel.cancel();
                }
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if receiver.core.snapshot().upload_batch.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    receiver.accept();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .code,
        "cancelled"
    );
    assert_eq!(
        receiver.core.snapshot().upload_batch.unwrap().state,
        file_transfer_core::BatchState::Cancelled
    );
    assert_eq!(
        fs::read_dir(receiver.destination.path()).unwrap().count(),
        0
    );
}

#[tokio::test]
async fn folder_manifest_keeps_nested_files_and_empty_directories() {
    let receiver = Receiver::new().await;
    let (client, _) = receiver.pair().await;
    let source = TempDir::new().unwrap();
    let folder = source.path().join("Fotos");
    fs::create_dir_all(folder.join("2026/Vacía")).unwrap();
    fs::write(folder.join("2026/foto.bin"), b"contenido de foto").unwrap();
    let task = tokio::spawn(async move {
        client
            .send(
                inspect_selection(vec![folder]).unwrap(),
                CancellationToken::new(),
                |_| {},
            )
            .await
    });
    receiver.wait_request().await;
    receiver.accept();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        fs::read(receiver.destination.path().join("Fotos/2026/foto.bin")).unwrap(),
        b"contenido de foto"
    );
    assert!(
        receiver
            .destination
            .path()
            .join("Fotos/2026/Vacía")
            .is_dir()
    );
}

#[tokio::test]
async fn changed_source_is_rejected_before_request_and_during_stream() {
    let receiver = Receiver::new().await;
    let (client, _) = receiver.pair().await;
    let source = TempDir::new().unwrap();
    let file = source.path().join("cambiante.bin");
    fs::write(&file, b"inicial").unwrap();
    let selection = inspect_selection(vec![file.clone()]).unwrap();
    fs::write(&file, b"modificado").unwrap();
    assert_eq!(
        client
            .send(selection, CancellationToken::new(), |_| {})
            .await
            .unwrap_err()
            .code,
        "source_changed"
    );
    assert!(receiver.core.snapshot().transfers.is_empty());
    fs::write(&file, vec![3u8; BUFFER_SIZE * 32]).unwrap();
    let selection = inspect_selection(vec![file.clone()]).unwrap();
    let changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let task = tokio::spawn(async move {
        client
            .send(selection, CancellationToken::new(), move |p| {
                if p.state == "streaming"
                    && !changed.swap(true, std::sync::atomic::Ordering::AcqRel)
                {
                    fs::write(&file, b"cambio").unwrap();
                }
            })
            .await
    });
    receiver.wait_request().await;
    receiver.accept();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .code,
        "source_changed"
    );
    assert_eq!(
        fs::read_dir(receiver.destination.path()).unwrap().count(),
        0
    );
}

#[path = "support/pc_responses.rs"]
mod pc_responses;
