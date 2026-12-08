//! Session-only HTTPS sender. Every effect is attempted once; ambiguous delivery
//! is surfaced to the caller instead of silently creating another transfer.
use crate::{
    BatchState, BatchStatus, Engine, FolderSelection, SelectedSource, SourceStamp,
    folders::ManifestFile, model::*,
};
use futures_util::{StreamExt, stream};
use reqwest::{Client, Method, RequestBuilder};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Serialize)]
pub struct PcProgress {
    pub state: String,
    pub file_name: Option<String>,
    pub bytes_transferred: String,
    pub size_bytes: String,
    pub index: usize,
    pub total: usize,
    /// Files whose Completed state and SHA-256 have been confirmed.
    pub verified_files: usize,
}
/// Credentials stay in memory. This type intentionally implements neither Debug nor Serialize.
pub struct PcClient {
    http: Client,
    base: String,
    device_id: String,
    credential: String,
    server_name: String,
    sending: tokio::sync::Mutex<()>,
    deadlines: Deadlines,
}
/// Keep response waiting separate from upload activity: reqwest's read_timeout
/// also runs while the request body is still being sent.
#[derive(Clone, Copy)]
struct Deadlines {
    connect: Duration,
    control: Duration,
    emission_idle: Duration,
    upload_response: Duration,
}
impl Default for Deadlines {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(15),
            control: Duration::from_secs(15),
            emission_idle: Duration::from_secs(60),
            upload_response: Duration::from_secs(60),
        }
    }
}
#[derive(Clone, Copy)]
struct UploadActivity {
    touched: tokio::time::Instant,
    body_finished: bool,
}
/// Hyper can stop polling at Content-Length without polling the stream's EOF.
/// Mark the body finished when yielding its last bytes (or initially for zero).
async fn upload_deadline(
    mut activity: tokio::sync::watch::Receiver<UploadActivity>,
    deadlines: Deadlines,
) {
    loop {
        let current = *activity.borrow_and_update();
        let limit = if current.body_finished {
            deadlines.upload_response
        } else {
            deadlines.emission_idle
        };
        tokio::select! {
            biased;
            changed = activity.changed() => {
                if changed.is_err() {
                    // The body finished and its sender was dropped. Keep the
                    // final deadline rather than spinning on a closed channel.
                    tokio::time::sleep_until(current.touched + limit).await;
                    return;
                }
            }
            _ = tokio::time::sleep_until(current.touched + limit) => return,
        }
    }
}
#[derive(Debug)]
struct PinnedVerifier {
    pin: String,
}
impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        use subtle::ConstantTimeEq;
        if !bool::from(digest(leaf.as_ref()).as_bytes().ct_eq(self.pin.as_bytes())) {
            return Err(rustls::Error::General("certificate pin mismatch".into()));
        }
        // The exact pinned leaf is the only trust anchor. WebPKI still checks
        // the leaf's validity, DNS name, usage and TLS certificate signatures.
        let mut roots = rustls::RootCertStore::empty();
        roots.add(leaf.clone().into_owned())?;
        let verifier = WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::new(rustls::crypto::ring::default_provider()),
        )
        .build()
        .map_err(|_| rustls::Error::General("invalid trust anchor".into()))?;
        verifier.verify_server_cert(leaf, chain, name, ocsp, now)
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
fn cancelled() -> Fault {
    Fault::new(409, "cancelled")
}
fn uncertain() -> Fault {
    Fault::new(409, "confirmation_uncertain")
}
fn invalid() -> Fault {
    Fault::new(400, "invalid_response")
}
fn network(error: reqwest::Error) -> Fault {
    if error.is_timeout() {
        Fault::new(408, "timeout")
    } else {
        Fault::new(503, "network_error")
    }
}
fn remote_code(code: &str) -> &'static str {
    match code {
        "unauthorized" => "unauthorized",
        "pairing_denied" => "pairing_denied",
        "already_paired" => "already_paired",
        "receive_disabled" => "receive_disabled",
        "busy" => "busy",
        "integrity_mismatch" => "integrity_mismatch",
        "source_changed" => "source_changed",
        "invalid_name" => "invalid_name",
        "invalid_state" => "invalid_state",
        "not_found" => "not_found",
        "limit_exceeded" => "limit_exceeded",
        "insufficient_space" => "insufficient_space",
        "cancelled" => "cancelled",
        "timeout" => "timeout",
        "io_error" => "io_error",
        "size_mismatch" => "size_mismatch",
        _ => "remote_error",
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteError {
    error: ErrorDetail,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ErrorDetail {
    code: String,
    message: String,
}
async fn response_json<T: DeserializeOwned>(
    response: reqwest::Response,
    expected: u16,
) -> Result<T> {
    let status = response.status().as_u16();
    if response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        != Some("application/json")
        || response
            .headers()
            .get("content-encoding")
            .is_some_and(|v| v != "identity")
        || response.content_length().is_some_and(|n| n > 16384)
    {
        return Err(invalid());
    }
    let mut data = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(network)?;
        if data.len() + chunk.len() > 16384 {
            return Err(invalid());
        }
        data.extend_from_slice(&chunk);
    }
    if status != expected {
        let error: RemoteError = serde_json::from_slice(&data).map_err(|_| invalid())?;
        if error.error.message.chars().count() > 256 {
            return Err(invalid());
        }
        return Err(Fault::new(status, remote_code(&error.error.code)));
    }
    serde_json::from_slice(&data).map_err(|_| invalid())
}
async fn json<T: DeserializeOwned>(
    request: RequestBuilder,
    status: u16,
    cancel: &CancellationToken,
    effect: bool,
    deadline: Duration,
) -> Result<T> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    tokio::select! {
        biased;
        _ = cancel.cancelled(), if !effect => Err(cancelled()),
        result = tokio::time::timeout(deadline, async {
            let response = request.send().await.map_err(network)?;
            response_json(response, status).await
        }) => match result {
            Ok(Err(error)) if effect && matches!(error.code, "network_error" | "timeout" | "invalid_response") => Err(uncertain()),
            Ok(result) => result,
            Err(_) => Err(if effect { uncertain() } else { Fault::new(408, "timeout") }),
        }
    }
}
impl PcClient {
    pub async fn pair(
        descriptor: Descriptor,
        device_id: &str,
        name: &str,
        cancel: CancellationToken,
    ) -> Result<Self> {
        Self::pair_with_deadlines(descriptor, device_id, name, cancel, Deadlines::default()).await
    }
    async fn pair_with_deadlines(
        descriptor: Descriptor,
        device_id: &str,
        name: &str,
        cancel: CancellationToken,
        deadlines: Deadlines,
    ) -> Result<Self> {
        let ip: Ipv4Addr = descriptor
            .host
            .parse()
            .map_err(|_| Fault::new(400, "invalid_request"))?;
        if descriptor.v != 1
            || ip.to_string() != descriptor.host
            || ip.octets()[0] == 0
            || ip.octets()[0] >= 240
            || ip.is_unspecified()
            || ip.is_multicast()
            || ip == Ipv4Addr::BROADCAST
            || descriptor.port < 1024
            || !valid_id(&descriptor.server_device_id)
            || !valid_hash(&descriptor.cert_sha256)
            || !crate::valid_secret(&descriptor.pairing_token)
            || !valid_id(device_id)
            || !valid_device_name(name)
        {
            return Err(Fault::new(400, "invalid_request"));
        }
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| invalid())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedVerifier {
            pin: descriptor.cert_sha256,
        }))
        .with_no_client_auth();
        let http = Client::builder()
            .use_preconfigured_tls(tls)
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .resolve(TLS_HOST, SocketAddr::from((ip, descriptor.port)))
            .connect_timeout(deadlines.connect)
            .build()
            .map_err(network)?;
        let base = format!("https://{TLS_HOST}:{}", descriptor.port);
        let pairing_token = descriptor.pairing_token.clone();
        let response: PairResponse = json(
            http.post(format!("{base}/v1/pair"))
                .header("X-FT-Desktop", "v1")
                .header("X-FT-Folders", "v1")
                .json(&PairRequest {
                    pairing_token: descriptor.pairing_token,
                    device_id: device_id.into(),
                    device_name: name.into(),
                }),
            201,
            &cancel,
            true,
            deadlines.control,
        )
        .await?;
        if response.protocol_version != 1
            || response.server_device_id != descriptor.server_device_id
            || !valid_device_name(&response.server_name)
            || !crate::valid_secret(&response.credential)
            || response.credential == pairing_token
        {
            return Err(uncertain());
        }
        let client = Self {
            http,
            base,
            device_id: device_id.into(),
            credential: response.credential,
            server_name: response.server_name,
            sending: tokio::sync::Mutex::new(()),
            deadlines,
        };
        if cancel.is_cancelled() {
            client.disconnect().await?;
            return Err(cancelled());
        }
        Ok(client)
    }
    async fn json<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
        status: u16,
        cancel: &CancellationToken,
        effect: bool,
    ) -> Result<T> {
        json(request, status, cancel, effect, self.deadlines.control).await
    }
    pub fn server_name(&self) -> &str {
        &self.server_name
    }
    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header("X-Device-Id", &self.device_id)
            .bearer_auth(&self.credential)
    }
    pub async fn heartbeat(&self) -> Result<()> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Support {
            folders: bool,
        }
        let value: Support = self
            .json(
                self.request(Method::GET, "/v1/folder-support"),
                200,
                &CancellationToken::new(),
                false,
            )
            .await?;
        if value.folders {
            Ok(())
        } else {
            Err(invalid())
        }
    }
    pub async fn disconnect(&self) -> Result<()> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Disconnected {
            disconnected: bool,
        }
        let value: Disconnected = self
            .json(
                self.request(Method::POST, "/v1/disconnect")
                    .json(&serde_json::json!({})),
                200,
                &CancellationToken::new(),
                true,
            )
            .await?;
        if value.disconnected {
            Ok(())
        } else {
            Err(uncertain())
        }
    }
    async fn cancel_remote(&self, path: &str) {
        let _: Result<serde_json::Value> = self
            .json(
                self.request(Method::POST, &format!("{path}/cancel"))
                    .json(&serde_json::json!({})),
                200,
                &CancellationToken::new(),
                false,
            )
            .await;
    }
    pub async fn send(
        &self,
        selection: FolderSelection,
        cancel: CancellationToken,
        progress: impl Fn(PcProgress) + Send + Sync + 'static,
    ) -> Result<()> {
        let _guard = self
            .sending
            .try_lock()
            .map_err(|_| Fault::new(409, "busy"))?;
        selection.validate()?;
        let size = selection
            .sources
            .iter()
            .try_fold(0u64, |sum, s| {
                parse_size(&s.stamp.size_bytes).and_then(|n| sum.checked_add(n))
            })
            .ok_or(Fault::new(400, "invalid_request"))?;
        let last = Arc::new(Mutex::new(None::<PcProgress>));
        let reported = last.clone();
        let progress: Arc<dyn Fn(PcProgress) + Send + Sync> = Arc::new(move |event| {
            *reported.lock().unwrap() = Some(event.clone());
            progress(event);
        });
        let total = selection.sources.len();
        let emit = |state: &str,
                    bytes: u64,
                    index: usize,
                    verified_files: usize,
                    file_name: Option<String>| {
            progress(PcProgress {
                state: state.into(),
                file_name,
                bytes_transferred: bytes.to_string(),
                size_bytes: size.to_string(),
                index,
                total,
                verified_files,
            })
        };
        emit("awaiting_acceptance", 0, 0, 0, None);
        let mut batch_path = None;
        let mut transfer_path = None;
        let result = async {
            if !selection.directories.is_empty() || total > 1 {
                if !selection.directories.is_empty() {
                    self.heartbeat().await?;
                }
                let files: Vec<_> = selection
                    .sources
                    .iter()
                    .map(|s| ManifestFile {
                        file_name: s.file_name.clone(),
                        size_bytes: s.stamp.size_bytes.clone(),
                        relative_path: s.relative_path.clone(),
                    })
                    .collect();
                let mut body = serde_json::json!({"files": files});
                if !selection.directories.is_empty() {
                    body["directories"] = serde_json::json!(
                        selection
                            .directories
                            .iter()
                            .map(|d| &d.relative_path)
                            .collect::<Vec<_>>()
                    );
                }
                if serde_json::to_vec(&body).map_err(|_| invalid())?.len() > 16384 {
                    return Err(Fault::new(413, "limit_exceeded"));
                }
                let batch: BatchStatus = self
                    .json(
                        self.request(Method::POST, "/v1/upload-batches").json(&body),
                        201,
                        &cancel,
                        true,
                    )
                    .await?;
                if !valid_id(&batch.batch_id) || batch.state != BatchState::AwaitingAcceptance {
                    return Err(uncertain());
                }
                batch_path = Some(format!("/v1/upload-batches/{}", batch.batch_id));
                let path = batch_path.as_ref().unwrap();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(125);
                loop {
                    pause(&cancel).await?;
                    let state: BatchStatus = self
                        .json(self.request(Method::GET, path), 200, &cancel, false)
                        .await?;
                    if state.batch_id != batch.batch_id {
                        return Err(invalid());
                    }
                    match state.state {
                        BatchState::Accepted => break,
                        BatchState::Completed if total == 0 => return Ok(()),
                        BatchState::AwaitingAcceptance
                            if tokio::time::Instant::now() < deadline => {}
                        BatchState::Cancelled => return Err(cancelled()),
                        _ => return Err(Fault::new(409, "invalid_state")),
                    }
                }
            }
            let mut sent = 0;
            for (index, source) in selection.sources.iter().enumerate() {
                let transfer: Transfer = if let Some(path) = &batch_path {
                    let started: Result<Transfer> = self
                        .json(
                            self.request(Method::POST, &format!("{path}/start"))
                                .json(&serde_json::json!({"index": index})),
                            200,
                            &cancel,
                            true,
                        )
                        .await;
                    match started {
                        Ok(transfer) => transfer,
                        Err(error) => {
                            if error.code == "confirmation_uncertain" {
                                self.cancel_remote(path).await;
                            }
                            return Err(error);
                        }
                    }
                } else {
                    self.json(
                        self.request(Method::POST, "/v1/transfers")
                            .json(&CreateUpload {
                                file_name: source.file_name.clone(),
                                size_bytes: source.stamp.size_bytes.clone(),
                            }),
                        201,
                        &cancel,
                        true,
                    )
                    .await?
                };
                validate_transfer(&transfer, source).map_err(|_| uncertain())?;
                transfer_path = Some(format!("/v1/transfers/{}", transfer.transfer_id));
                let path = transfer_path.as_ref().unwrap();
                let transfer_id = transfer.transfer_id.clone();
                let mut state = transfer;
                let deadline = tokio::time::Instant::now() + Duration::from_secs(125);
                while state.state == TransferState::AwaitingAcceptance {
                    pause(&cancel).await?;
                    state = self
                        .json(self.request(Method::GET, path), 200, &cancel, false)
                        .await?;
                    validate_transfer(&state, source)?;
                    if state.transfer_id != transfer_id {
                        return Err(invalid());
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err(Fault::new(408, "timeout"));
                    }
                }
                if state.state != TransferState::Ready {
                    return Err(transfer_fault(&state));
                }
                self.upload(
                    path,
                    source,
                    &cancel,
                    progress.clone(),
                    sent,
                    size,
                    index + 1,
                    total,
                    index,
                )
                .await?;
                sent += parse_size(&source.stamp.size_bytes).unwrap();
                // This event is emitted even for zero-byte files. Keep the
                // existing state names; verified_files carries confirmation.
                emit(
                    "awaiting_verification",
                    sent,
                    index + 1,
                    index + 1,
                    Some(source.file_name.clone()),
                );
                transfer_path = None;
            }
            Ok(())
        }
        .await;
        if let Err(error) = &result {
            // A lost complete response may already have published the file. Do
            // not cancel or resend when the destination needs manual review.
            if error.code != "confirmation_uncertain" {
                if let Some(path) = &batch_path {
                    self.cancel_remote(path).await;
                } else if let Some(path) = &transfer_path {
                    self.cancel_remote(path).await;
                }
            }
            if error.code == "cancelled" {
                let previous = last.lock().unwrap().clone();
                if let Some(mut event) = previous {
                    event.state = "cancelled".into();
                    progress(event);
                }
            }
        } else {
            emit("completed", size, total, total, None);
        }
        result
    }
    #[allow(clippy::too_many_arguments)]
    async fn upload(
        &self,
        path: &str,
        source: &SelectedSource,
        cancel: &CancellationToken,
        progress: Arc<dyn Fn(PcProgress) + Send + Sync>,
        prior: u64,
        size: u64,
        index: usize,
        total: usize,
        verified_files: usize,
    ) -> Result<()> {
        crate::folders::no_links(&source.source)?;
        let (_, inspected) = Engine::inspect_source(&source.source)?;
        if !source.stamp.matches(&inspected) {
            return Err(Fault::new(409, "source_changed"));
        }
        let file = tokio::fs::File::open(&source.source)
            .await
            .map_err(|e| io_fault(&e))?;
        check_stamp(&file, &source.stamp).await?;
        let length = inspected.len;
        let hash = Arc::new(Mutex::new(if length == 0 {
            Some(digest(&[]))
        } else {
            None
        }));
        let stream_hash = hash.clone();
        let stream_source = source.clone();
        let token = cancel.clone();
        let report = progress.clone();
        let stream_fault = Arc::new(Mutex::new(None::<Fault>));
        let reading_fault = stream_fault.clone();
        let (activity, observing_activity) = tokio::sync::watch::channel(UploadActivity {
            touched: tokio::time::Instant::now(),
            body_finished: length == 0,
        });
        let emission_idle = self.deadlines.emission_idle;
        let body = stream::try_unfold(
            (file, Sha256::new(), 0u64),
            move |(mut file, mut digest, mut count)| {
                let hash = stream_hash.clone();
                let source = stream_source.clone();
                let token = token.clone();
                let report = report.clone();
                let activity = activity.clone();
                async move {
                    // Let the outer sender cancel the remote record before
                    // dropping this HTTP body, rather than turning cancellation
                    // into a truncated stream at the receiver.
                    if token.is_cancelled() {
                        futures_util::future::pending::<()>().await;
                    }
                    let mut buffer = vec![0u8; (BUFFER_SIZE as u64).min(length - count) as usize];
                    if count == length {
                        check_stamp(&file, &source.stamp).await?;
                        let (_, inspected) = Engine::inspect_source(&source.source)?;
                        if !source.stamp.matches(&inspected) {
                            return Err(Fault::new(409, "source_changed"));
                        }
                        *hash.lock().unwrap() = Some(format!("{:x}", digest.finalize()));
                        return Ok(None);
                    }
                    let read = tokio::select! { biased; _ = token.cancelled() => futures_util::future::pending::<usize>().await, value = tokio::time::timeout(emission_idle, file.read(&mut buffer)) => value.map_err(|_| Fault::new(408, "timeout"))?.map_err(|e| io_fault(&e))? };
                    if read == 0 {
                        return Err(Fault::new(409, "source_changed"));
                    }
                    buffer.truncate(read);
                    digest.update(&buffer);
                    count += read as u64;
                    if count == length {
                        check_stamp(&file, &source.stamp).await?;
                        let (_, inspected) = Engine::inspect_source(&source.source)?;
                        if !source.stamp.matches(&inspected) {
                            return Err(Fault::new(409, "source_changed"));
                        }
                        *hash.lock().unwrap() = Some(format!("{:x}", digest.clone().finalize()));
                    }
                    report(PcProgress {
                        state: "streaming".into(),
                        file_name: Some(source.file_name),
                        bytes_transferred: (prior + count).to_string(),
                        size_bytes: size.to_string(),
                        index,
                        total,
                        verified_files,
                    });
                    activity.send_replace(UploadActivity {
                        touched: tokio::time::Instant::now(),
                        body_finished: count == length,
                    });
                    Ok(Some((buffer, (file, digest, count))))
                }
            },
        ).map(move |result| {
            if let Err(error) = &result { *reading_fault.lock().unwrap() = Some(error.clone()); }
            result
        });
        let request = self
            .request(Method::PUT, &format!("{path}/content"))
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", length)
            .body(reqwest::Body::wrap_stream(body))
            .send();
        tokio::pin!(request);
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => { self.cancel_remote(path).await; return Err(cancelled()); },
            _ = upload_deadline(observing_activity, self.deadlines) => return Err(Fault::new(408, "timeout")),
            value = &mut request => value.map_err(|error| stream_fault.lock().unwrap().clone().unwrap_or_else(|| network(error)))?,
        };
        let state: Transfer = tokio::select! { biased; _ = cancel.cancelled() => return Err(cancelled()), value = tokio::time::timeout(self.deadlines.control, response_json(response, 200)) => value.map_err(|_| Fault::new(408, "timeout"))?? };
        validate_transfer(&state, source)?;
        if !path.ends_with(&format!("/{}", state.transfer_id)) {
            return Err(invalid());
        }
        let (_, current) = Engine::inspect_source(&source.source)?;
        if !source.stamp.matches(&current) {
            return Err(Fault::new(409, "source_changed"));
        }
        let hash = hash
            .lock()
            .unwrap()
            .clone()
            .ok_or(Fault::new(409, "source_changed"))?;
        if state.state != TransferState::AwaitingVerification
            || state.sha256.as_deref() != Some(&hash)
        {
            return Err(Fault::new(409, "integrity_mismatch"));
        }
        progress(PcProgress {
            state: "awaiting_verification".into(),
            file_name: Some(source.file_name.clone()),
            bytes_transferred: (prior + length).to_string(),
            size_bytes: size.to_string(),
            index,
            total,
            verified_files,
        });
        let complete: Result<Transfer> = self
            .json(
                self.request(Method::POST, &format!("{path}/complete"))
                    .json(&CompleteRequest {
                        sha256: hash.clone(),
                    }),
                200,
                cancel,
                true,
            )
            .await;
        let confirmed = match complete {
            Ok(value) => value,
            Err(error) if error.code == "confirmation_uncertain" => {
                // Queries are safe; never send the bytes or create/start again.
                let state: Transfer = self
                    .json(self.request(Method::GET, path), 200, cancel, false)
                    .await
                    .map_err(|_| uncertain())?;
                state
            }
            Err(error) => return Err(error),
        };
        validate_transfer(&confirmed, source).map_err(|_| uncertain())?;
        if !path.ends_with(&format!("/{}", confirmed.transfer_id)) {
            return Err(uncertain());
        }
        if matches!(
            confirmed.state,
            TransferState::Cancelled | TransferState::Failed
        ) {
            return Err(transfer_fault(&confirmed));
        }
        if confirmed.state != TransferState::Completed || confirmed.sha256.as_deref() != Some(&hash)
        {
            return Err(uncertain());
        }
        Ok(())
    }
}
fn validate_transfer(transfer: &Transfer, source: &SelectedSource) -> Result<()> {
    if !valid_id(&transfer.transfer_id)
        || transfer.direction != Direction::Upload
        || transfer.file_name != source.file_name
        || transfer.size_bytes != source.stamp.size_bytes
        || parse_size(&transfer.bytes_transferred)
            .is_none_or(|n| n > parse_size(&source.stamp.size_bytes).unwrap_or(0))
    {
        return Err(invalid());
    }
    Ok(())
}
fn transfer_fault(state: &Transfer) -> Fault {
    if state.state == TransferState::Cancelled {
        cancelled()
    } else {
        Fault::new(
            409,
            state
                .error_code
                .as_deref()
                .map(remote_code)
                .unwrap_or("invalid_state"),
        )
    }
}
async fn pause(cancel: &CancellationToken) -> Result<()> {
    tokio::select! { biased; _ = cancel.cancelled() => Err(cancelled()), _ = tokio::time::sleep(Duration::from_millis(500)) => Ok(()) }
}
async fn check_stamp(file: &tokio::fs::File, stamp: &SourceStamp) -> Result<()> {
    let metadata = file.metadata().await.map_err(|e| io_fault(&e))?;
    if !metadata.is_file()
        || SourceStamp::new(
            metadata.len(),
            metadata.modified().map_err(|e| io_fault(&e))?,
        ) != *stamp
    {
        return Err(Fault::new(409, "source_changed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn certificate(name: &str, start_days: i64, end_days: i64) -> CertificateDer<'static> {
        let mut params = rcgen::CertificateParams::new(vec![name.into()]).unwrap();
        let now = time::OffsetDateTime::now_utc();
        params.not_before = now + time::Duration::days(start_days);
        params.not_after = now + time::Duration::days(end_days);
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        params.self_signed(&key).unwrap().der().clone()
    }
    mod deadlines {
        include!("../tests/support/pc_deadlines.rs");
    }
    #[test]
    fn exact_pin_still_requires_standard_hostname_and_validity() {
        let host = ServerName::try_from(TLS_HOST).unwrap();
        for (name, before, after, accepted) in [
            (TLS_HOST, -1, 1, true),
            ("otro.local", -1, 1, false),
            (TLS_HOST, -2, -1, false),
            (TLS_HOST, 1, 2, false),
        ] {
            let cert = certificate(name, before, after);
            let verifier = PinnedVerifier {
                pin: digest(cert.as_ref()),
            };
            assert_eq!(
                verifier
                    .verify_server_cert(&cert, &[], &host, &[], UnixTime::now())
                    .is_ok(),
                accepted
            );
        }
    }
}
