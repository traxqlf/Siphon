//! End-to-end checks of the JSON-RPC client against the real `aria2c` sidecar.
//!
//! Local only: the tests spawn the sidecar, serve files with `python3`, then
//! drive aria2c the same way the app does. Each test is skipped when the
//! sidecar binary is absent.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::aria2::locate_binary;
use crate::aria2::Aria2Rpc;

struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn wait_for_port(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    panic!("port {port} never opened");
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("siphon-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("out")).unwrap();
    dir
}

fn start_aria2(
    binary: &Path,
    port: u16,
    secret: &str,
    out_dir: &Path,
    log: &Path,
    extra: &[&str],
) -> Guard {
    let mut command = Command::new(binary);
    command.args([
        "--enable-rpc",
        "--rpc-listen-all=false",
        &format!("--rpc-listen-port={port}"),
        &format!("--rpc-secret={secret}"),
        &format!("--dir={}", out_dir.display()),
        "--continue=true",
        "--file-allocation=none",
        "--summary-interval=0",
    ]);
    command.args(extra);

    let child = command
        .stdout(Stdio::from(fs::File::create(log).unwrap()))
        .stderr(Stdio::null())
        .spawn()
        .expect("aria2c sidecar");
    wait_for_port(port);
    Guard(child)
}

#[tokio::test]
async fn rpc_round_trip_with_the_sidecar() {
    let Some(binary) = locate_binary() else {
        eprintln!("aria2c sidecar absent: test skipped");
        return;
    };

    let tmp = temp_dir("rpc");
    fs::create_dir_all(tmp.join("www")).unwrap();
    // 4 MB so the transfer is observable while it runs.
    let payload = vec![7u8; 4 * 1024 * 1024];
    fs::write(tmp.join("www/payload.bin"), &payload).unwrap();
    let checksum: u64 = payload.iter().map(|b| *b as u64).sum();

    let http_port = free_port();
    let server = Command::new("python3")
        .args(["-m", "http.server", &http_port.to_string(), "--bind", "127.0.0.1"])
        .current_dir(tmp.join("www"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("python3 http server");
    let _server_guard = Guard(server);
    wait_for_port(http_port);

    let rpc_port = free_port();
    let secret = "test-secret".to_string();
    let log: PathBuf = tmp.join("aria2.log");
    let _aria2_guard = start_aria2(
        &binary,
        rpc_port,
        &secret,
        &tmp.join("out"),
        &log,
        &["--max-download-limit=3M"],
    );

    let rpc = Aria2Rpc::new(rpc_port, secret.clone());
    rpc.global_stat().await.expect("getGlobalStat");

    let url = format!("http://127.0.0.1:{http_port}/payload.bin");
    let gid = rpc
        .add_uri(
            &url,
            Some("payload.bin"),
            &[],
            tmp.join("out").to_str().unwrap(),
            false,
        )
        .await
        .expect("addUri");
    assert_eq!(gid.len(), 16);

    // A wrong secret must be rejected: the RPC stays local and authenticated.
    let bad = Aria2Rpc::new(rpc_port, "wrong");
    assert!(bad.global_stat().await.is_err());

    let mut observed = None;
    for _ in 0..40 {
        let statuses = rpc
            .tell_status_multi(&[gid.clone()])
            .await
            .expect("system.multicall");
        assert_eq!(statuses.len(), 1);
        if let Some(status) = &statuses[0] {
            if !status.status.is_empty() {
                observed = Some(status.clone());
            }
            if status.status == "complete" {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    let status = observed.expect("status returned by aria2c");
    assert_eq!(status.total(), 4 * 1024 * 1024);
    assert!(status.path().is_some_and(|p| p.ends_with("payload.bin")));

    // Pause / resume behave like the UI expects.
    let current = rpc.tell_status_multi(&[gid.clone()]).await.unwrap();
    let in_flight = current[0]
        .as_ref()
        .is_some_and(|s| matches!(s.status.as_str(), "active" | "waiting"));
    if in_flight {
        rpc.force_pause(&gid).await.expect("forcePause");
        tokio::time::sleep(Duration::from_millis(150)).await;
        let paused = rpc.tell_status_multi(&[gid.clone()]).await.unwrap();
        if let Some(entry) = &paused[0] {
            assert!(
                matches!(entry.status.as_str(), "paused" | "complete"),
                "status after pause: {}",
                entry.status
            );
        }
        let _ = rpc.unpause(&gid).await;
    }

    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        let statuses = rpc.tell_status_multi(&[gid.clone()]).await.unwrap();
        if statuses[0].as_ref().is_some_and(|s| s.status == "complete") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let written = fs::read(tmp.join("out/payload.bin")).expect("downloaded file");
    assert_eq!(written.len(), payload.len());
    assert_eq!(written.iter().map(|b| *b as u64).sum::<u64>(), checksum);

    rpc.remove(&gid).await.expect("remove");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after = rpc.tell_status_multi(&[gid.clone()]).await.unwrap();
    assert!(after[0].is_none(), "gid should be forgotten by aria2c");

    let _ = fs::remove_dir_all(&tmp);
}

/// Throttled HTTP server that honours `Range` and refuses requests without the
/// `X-Siphon-Test: ok` header, so the test proves the headers are replayed.
const RANGE_SERVER: &str = r#"
import http.server, os, socketserver, sys, time

ROOT = sys.argv[1]
PORT = int(sys.argv[2])
PATH = os.path.join(ROOT, "payload.bin")
SIZE = os.path.getsize(PATH)
RATE = 1024 * 1024  # bytes per second, per connection

class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        if self.headers.get("X-Siphon-Test") != "ok":
            self.send_error(403)
            return
        if not self.path.startswith("/payload.bin"):
            self.send_error(404)
            return
        start, end, partial = 0, SIZE - 1, False
        rng = self.headers.get("Range")
        if rng and rng.startswith("bytes="):
            spec = rng[6:].split("-")
            try:
                start = int(spec[0]) if spec[0] else 0
                end = int(spec[1]) if len(spec) > 1 and spec[1] else SIZE - 1
                partial = True
            except ValueError:
                partial = False
        start = max(0, min(start, SIZE - 1))
        end = max(start, min(end, SIZE - 1))
        length = end - start + 1
        self.send_response(206 if partial else 200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(length))
        self.send_header("Accept-Ranges", "bytes")
        if partial:
            self.send_header("Content-Range", "bytes %d-%d/%d" % (start, end, SIZE))
        self.end_headers()
        with open(PATH, "rb") as f:
            f.seek(start)
            remaining = length
            while remaining > 0:
                data = f.read(min(32 * 1024, remaining))
                if not data:
                    break
                try:
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    return
                remaining -= len(data)
                time.sleep(len(data) / RATE)

    def log_message(self, *args):
        pass

socketserver.ThreadingTCPServer.allow_reuse_address = True
with socketserver.ThreadingTCPServer(("127.0.0.1", PORT), Handler) as httpd:
    httpd.serve_forever()
"#;

/// Serves `tmp/www` slowly, with `Range` support, and keeps the process alive
/// through the returned guard.
fn start_range_server(tmp: &Path) -> (u16, Guard) {
    let script = tmp.join("server.py");
    fs::write(&script, RANGE_SERVER).unwrap();
    let port = free_port();
    let child = Command::new("python3")
        .arg(&script)
        .arg(tmp.join("www"))
        .arg(port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("python3 range server");
    wait_for_port(port);
    (port, Guard(child))
}

#[tokio::test]
async fn retry_resumes_a_partial_download_and_purges_the_old_gid() {
    let Some(binary) = locate_binary() else {
        eprintln!("aria2c sidecar absent: test skipped");
        return;
    };

    let tmp = temp_dir("retry");
    fs::create_dir_all(tmp.join("www")).unwrap();
    // Patterned content: a bad resume shows up as a checksum mismatch.
    let payload: Vec<u8> = (0..4 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    fs::write(tmp.join("www/payload.bin"), &payload).unwrap();

    let (http_port, _server_guard) = start_range_server(&tmp);

    let rpc_port = free_port();
    let secret = "retry-secret";
    let log = tmp.join("aria2.log");
    let out_dir = tmp.join("out");
    let out = out_dir.to_str().unwrap().to_string();
    let _aria2_guard = start_aria2(
        &binary,
        rpc_port,
        secret,
        &out_dir,
        &log,
        &[
            "--split=1",
            "--max-connection-per-server=1",
            "--min-split-size=1M",
            "--max-download-limit=1M",
        ],
    );

    let rpc = Aria2Rpc::new(rpc_port, secret);
    let url = format!("http://127.0.0.1:{http_port}/payload.bin");
    let headers = vec![("X-Siphon-Test".to_string(), "ok".to_string())];

    let gid = rpc
        .add_uri(&url, Some("partial.bin"), &headers, &out, false)
        .await
        .expect("addUri");

    // Let it download a part of the file.
    let mut partial = 0;
    for _ in 0..150 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let status = rpc.tell_status_multi(&[gid.clone()]).await.unwrap();
        if let Some(entry) = &status[0] {
            if entry.status == "complete" {
                panic!("transfer finished before it could be interrupted");
            }
            if entry.completed() >= 1024 * 1024 {
                partial = entry.completed();
                break;
            }
        }
    }
    assert!(partial >= 1024 * 1024, "no partial progress: {partial}");

    // Mimic a failure: the transfer stops but aria2c keeps a stopped entry.
    rpc.force_remove(&gid).await.expect("forceRemove");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let stopped = rpc.tell_status_multi(&[gid.clone()]).await.unwrap();
    assert!(
        stopped[0].is_some(),
        "aria2c should still hold the failed entry (the orphan case)"
    );

    // The exact path used by the "Réessayer" button.
    let new_gid =
        crate::commands::restart_transfer(&rpc, &gid, &url, "partial.bin", &headers, &out)
            .await
            .expect("restart_transfer");
    assert_ne!(new_gid, gid);

    let after = rpc.tell_status_multi(&[gid.clone()]).await.unwrap();
    assert!(after[0].is_none(), "old gid must be purged from aria2c");

    // The retry continues from the partial file, with the resolver headers.
    let mut resumed_from = 0;
    let mut finished = false;
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let status = rpc.tell_status_multi(&[new_gid.clone()]).await.unwrap();
        let Some(entry) = &status[0] else { continue };
        if resumed_from == 0 && entry.completed() > 0 {
            resumed_from = entry.completed();
        }
        match entry.status.as_str() {
            "complete" => {
                finished = true;
                break;
            }
            "error" => panic!("retry failed: {:?}", entry.error()),
            _ => {}
        }
    }
    assert!(finished, "retry did not finish");
    assert!(
        resumed_from + 1024 * 1024 >= partial,
        "retry started from zero (resumed at {resumed_from}, partial was {partial})"
    );

    let written = fs::read(tmp.join("out/partial.bin")).expect("downloaded file");
    assert_eq!(written.len(), payload.len());
    assert!(written == payload, "content differs after the retry");

    let _ = fs::remove_dir_all(&tmp);
}

/// After an engine restart, the transfers the user paused must stay paused and
/// only the others must run again.
#[tokio::test]
async fn replay_keeps_paused_transfers_paused() {
    use crate::state::{StoredItem, TrackedDownload};

    let Some(binary) = locate_binary() else {
        eprintln!("aria2c sidecar absent: test skipped");
        return;
    };

    let tmp = temp_dir("replay");
    fs::create_dir_all(tmp.join("www")).unwrap();
    fs::write(tmp.join("www/payload.bin"), vec![3u8; 4 * 1024 * 1024]).unwrap();

    let (http_port, _server_guard) = start_range_server(&tmp);

    // The new process, as after a restart: the gids below are stale.
    let out_dir = tmp.join("out");
    let rpc_port = free_port();
    let secret = "replay-secret";
    let _aria2_guard = start_aria2(
        &binary,
        rpc_port,
        secret,
        &out_dir,
        &tmp.join("aria2.log"),
        &["--split=1", "--min-split-size=1M", "--max-download-limit=1M"],
    );
    let rpc = Aria2Rpc::new(rpc_port, secret);

    let url = format!("http://127.0.0.1:{http_port}/payload.bin");
    let headers = vec![("X-Siphon-Test".to_string(), "ok".to_string())];
    let dir = out_dir.to_str().unwrap().to_string();
    let item = |status: &str, filename: &str| {
        let mut item = StoredItem::new(
            url.clone(),
            url.clone(),
            "127.0.0.1".to_string(),
            filename.to_string(),
            dir.clone(),
            headers.clone(),
        );
        item.status = status.to_string();
        item
    };

    let mut tracks = vec![
        TrackedDownload {
            gid: "stale-paused".to_string(),
            item: item("paused", "paused.bin"),
        },
        TrackedDownload {
            gid: "stale-active".to_string(),
            item: item("active", "active.bin"),
        },
        TrackedDownload {
            gid: String::new(),
            item: item("complete", "done.bin"),
        },
    ];

    crate::commands::replay_queue(&rpc, &mut tracks).await;

    assert_eq!(tracks[0].item.status, "paused");
    assert_eq!(tracks[1].item.status, "waiting");
    // A finished transfer stays history: replaying it would make it "waiting".
    assert_eq!(tracks[2].item.status, "complete");

    // aria2c must really hold the paused transfer, without any progress.
    let statuses = rpc
        .tell_status_multi(&[tracks[0].gid.clone(), tracks[1].gid.clone()])
        .await
        .expect("tellStatus");

    let paused = statuses[0].as_ref().expect("paused transfer tracked");
    assert_eq!(paused.status, "paused");
    assert_eq!(paused.completed(), 0, "a paused transfer must not download");

    // The other one runs.
    let mut started = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let status = rpc.tell_status_multi(&[tracks[1].gid.clone()]).await.unwrap();
        if status[0].as_ref().is_some_and(|s| s.completed() > 0) {
            started = true;
            break;
        }
    }
    assert!(started, "the active transfer did not resume");

    let paused = rpc
        .tell_status_multi(&[tracks[0].gid.clone()])
        .await
        .unwrap();
    assert_eq!(paused[0].as_ref().unwrap().status, "paused");

    let _ = fs::remove_dir_all(&tmp);
}
