//! Private loopback benchmark. Automatic consent exists only in this example.
//! Usage: benchmark_pc DESTINATION SOURCE... (destination must be empty).
use file_transfer_core::{
    BatchState, Engine, inspect_selection,
    model::{BUFFER_SIZE, TransferState, new_id},
    pc_client::{PcClient, PcProgress},
};
use serde::Serialize;
use std::{
    net::Ipv4Addr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FileTiming {
    first: Option<f64>,
    last: Option<f64>,
    put_ack: Option<f64>,
    confirmed: Option<f64>,
}
#[derive(Default)]
struct Observation {
    files: Vec<FileTiming>,
    events: usize,
    verified: usize,
}
#[derive(Serialize)]
struct Metrics {
    bytes: u64,
    files: usize,
    setup_seconds: f64,
    inspection_seconds: f64,
    elapsed_seconds: f64,
    control_before_emission_seconds: f64,
    emission_seconds: f64,
    post_body_to_put_ack_seconds: f64,
    complete_control_seconds: f64,
    post_body_to_confirmed_seconds: f64,
    residual_seconds: f64,
    end_to_end_mib_per_second: f64,
    emission_mib_per_second: f64,
    cpu_user_system_seconds: Option<f64>,
    cpu_percent: Option<f64>,
    progress_events: usize,
    verified_files: usize,
}
fn cpu_ticks() -> Option<u64> {
    // /proc/self/stat includes every thread in this process (sender + receiver).
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let fields: Vec<_> = stat.rsplit_once(") ")?.1.split_whitespace().collect();
    Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
}
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.len() < 2 {
        return Err("usage: benchmark_pc DESTINATION SOURCE...".into());
    }
    let destination = args[0].clone();
    if std::fs::read_dir(&destination)?.next().is_some() {
        return Err("destination must be empty".into());
    }
    let inspect_start = Instant::now();
    let selection = inspect_selection(args[1..].to_vec())?;
    let inspection_seconds = inspect_start.elapsed().as_secs_f64();
    let lengths: Vec<u64> = selection
        .sources
        .iter()
        .map(|s| s.stamp.size_bytes.parse().unwrap())
        .collect();
    let bytes: u64 = lengths.iter().sum();
    let mut sum = 0;
    let endings: Vec<u64> = lengths
        .iter()
        .map(|length| {
            sum += length;
            sum
        })
        .collect();
    if lengths.iter().any(|length| *length <= BUFFER_SIZE as u64) {
        return Err("benchmark fixtures must exceed 64 KiB to observe emission duration".into());
    }
    let setup_start = Instant::now();
    let identity = TempDir::new()?;
    let engine = Engine::open_ephemeral(identity.path(), "Benchmark privado")?;
    engine.start_session_auto(Ipv4Addr::LOCALHOST).await?;
    engine.set_receive_enabled(true)?;
    let client = PcClient::pair(
        engine.open_pairing_window()?,
        &new_id(),
        "Benchmark emisor",
        CancellationToken::new(),
    )
    .await?;
    let setup_seconds = setup_start.elapsed().as_secs_f64();
    let stopping = CancellationToken::new();
    let stop = stopping.clone();
    let accepting = engine.clone();
    let consent = tokio::spawn(async move {
        loop {
            let snapshot = accepting.snapshot();
            if let Some(batch) = snapshot.upload_batch {
                if batch.state == BatchState::AwaitingAcceptance {
                    accepting
                        .accept_upload_batch(&batch.batch_id, &destination)
                        .unwrap();
                    break;
                }
            } else {
                for transfer in snapshot.transfers {
                    if transfer.transfer.state == TransferState::AwaitingAcceptance {
                        accepting
                            .accept_upload(&transfer.transfer.transfer_id, &destination)
                            .unwrap();
                        return;
                    }
                }
            }
            tokio::select! { _ = stop.cancelled() => break, _ = tokio::time::sleep(Duration::from_millis(1)) => {} }
        }
    });
    let observed = Arc::new(Mutex::new(Observation {
        files: (0..lengths.len()).map(|_| FileTiming::default()).collect(),
        ..Default::default()
    }));
    let reporting = observed.clone();
    let cpu_start = cpu_ticks();
    let start = Instant::now();
    let result = client
        .send(
            selection,
            CancellationToken::new(),
            move |event: PcProgress| {
                let now = start.elapsed().as_secs_f64();
                let mut observations = reporting.lock().unwrap();
                observations.events += 1;
                assert!(event.verified_files >= observations.verified);
                observations.verified = event.verified_files;
                if event.index == 0 {
                    return;
                }
                let file = &mut observations.files[event.index - 1];
                if event.state == "streaming" {
                    file.first.get_or_insert(now);
                    if event.bytes_transferred.parse::<u64>().unwrap() == endings[event.index - 1] {
                        file.last = Some(now);
                    }
                } else if event.state == "awaiting_verification" {
                    if event.verified_files == event.index {
                        file.confirmed = Some(now);
                    } else {
                        file.put_ack.get_or_insert(now);
                    }
                }
            },
        )
        .await;
    let elapsed_seconds = start.elapsed().as_secs_f64();
    let cpu_end = cpu_ticks();
    stopping.cancel();
    consent.await?;
    engine.stop_session();
    result?;
    let observations = observed.lock().unwrap();
    assert_eq!(observations.verified, lengths.len());
    let mut emission_seconds = 0.0;
    let mut post_body_to_put_ack_seconds = 0.0;
    let mut complete_control_seconds = 0.0;
    let mut control_before_emission_seconds = 0.0;
    let mut prior = 0.0;
    for file in &observations.files {
        let first = file.first.ok_or("missing first body event")?;
        let last = file.last.ok_or("missing final body event")?;
        let ack = file.put_ack.ok_or("missing PUT acknowledgement event")?;
        let confirmed = file.confirmed.ok_or("missing file confirmation event")?;
        control_before_emission_seconds += first - prior;
        emission_seconds += last - first;
        post_body_to_put_ack_seconds += ack - last;
        complete_control_seconds += confirmed - ack;
        prior = confirmed;
    }
    let cpu_user_system_seconds = cpu_start.zip(cpu_end).and_then(|(before, after)| {
        let ticks = std::env::var("FT_BENCH_CLK_TCK")
            .ok()?
            .parse::<f64>()
            .ok()?;
        (ticks > 0.0).then_some((after - before) as f64 / ticks)
    });
    println!(
        "{}",
        serde_json::to_string(&Metrics {
            bytes,
            files: lengths.len(),
            setup_seconds,
            inspection_seconds,
            elapsed_seconds,
            control_before_emission_seconds,
            emission_seconds,
            post_body_to_put_ack_seconds,
            complete_control_seconds,
            post_body_to_confirmed_seconds: post_body_to_put_ack_seconds + complete_control_seconds,
            residual_seconds: elapsed_seconds - prior,
            end_to_end_mib_per_second: bytes as f64 / 1048576.0 / elapsed_seconds,
            emission_mib_per_second: bytes as f64 / 1048576.0 / emission_seconds,
            cpu_user_system_seconds,
            cpu_percent: cpu_user_system_seconds.map(|seconds| seconds / elapsed_seconds * 100.0),
            progress_events: observations.events,
            verified_files: observations.verified,
        })?
    );
    Ok(())
}
