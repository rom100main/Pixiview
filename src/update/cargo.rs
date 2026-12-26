#[cfg(test)]
use std::path::PathBuf;
use std::time::Duration;

use cargo_packager_updater::semver::Version;
use cargo_packager_updater::url::Url;
use cargo_packager_updater::{Config, Update, UpdaterBuilder};

use super::state::UpdateFailure;

/// Total request timeout for discovery and download.
const REQUEST_TIMEOUT: Duration = Duration::from_mins(30);

pub struct CargoPackagerSource {
    endpoint: Url,
    pubkey: String,
    current_version: Version,
    #[cfg(test)]
    executable: Option<PathBuf>,
}

impl CargoPackagerSource {
    /// Builds the source for this build, using `env!("CARGO_PKG_VERSION")`.
    pub fn production(endpoint: &str, pubkey: &str) -> Result<Self, String> {
        Self::new(endpoint, pubkey, env!("CARGO_PKG_VERSION"))
    }

    /// Builds a source against an explicit endpoint, public key, and version.
    pub fn new(endpoint: &str, pubkey: &str, version: &str) -> Result<Self, String> {
        let pubkey = pubkey.trim();
        if pubkey.is_empty() {
            return Err("updater public key is empty".to_owned());
        }
        Ok(Self {
            endpoint: endpoint.parse().map_err(|error| format!("{error}"))?,
            pubkey: pubkey.to_owned(),
            current_version: version.parse().map_err(|error| format!("{error}"))?,
            #[cfg(test)]
            executable: None,
        })
    }

    /// Overrides the executable path the crate updates.
    #[cfg(test)]
    fn with_executable(mut self, path: PathBuf) -> Self {
        self.executable = Some(path);
        self
    }

    fn build_updater(&self) -> Result<cargo_packager_updater::Updater, UpdateFailure> {
        let builder = UpdaterBuilder::new(
            self.current_version.clone(),
            Config {
                endpoints: vec![self.endpoint.clone()],
                pubkey: self.pubkey.clone(),
                windows: None,
            },
        )
        .timeout(REQUEST_TIMEOUT);
        #[cfg(test)]
        let builder = if let Some(executable) = &self.executable {
            builder.executable_path(executable)
        } else {
            builder
        };
        builder.build().map_err(|error| {
            eprintln!("Update discovery could not be configured: {error}");
            UpdateFailure::Check
        })
    }

    pub fn check(&self) -> Result<Option<CargoStagedUpdate>, UpdateFailure> {
        let updater = self.build_updater()?;
        match updater.check() {
            Ok(Some(update)) => {
                let version = update.version.parse().map_err(|error| {
                    eprintln!("Update manifest announced an invalid version: {error}");
                    UpdateFailure::Check
                })?;
                Ok(Some(CargoStagedUpdate { update, version }))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                eprintln!("Update discovery failed: {error}");
                Err(UpdateFailure::Check)
            }
        }
    }
}

pub struct CargoStagedUpdate {
    update: Update,
    version: Version,
}

impl CargoStagedUpdate {
    pub const fn version(&self) -> &Version {
        &self.version
    }

    pub fn download(
        &self,
        on_progress: impl Fn(u64, Option<u64>),
    ) -> Result<Vec<u8>, UpdateFailure> {
        let received = std::cell::Cell::new(0_u64);
        self.update
            .download_extended(
                |chunk, total| {
                    // The crate reports chunk lengths, including a final zero-byte read.
                    received.set(
                        received
                            .get()
                            .saturating_add(u64::try_from(chunk).unwrap_or(u64::MAX)),
                    );
                    on_progress(received.get(), total);
                },
                || {},
            )
            .map_err(|error| {
                eprintln!("Update download failed: {error}");
                UpdateFailure::Download
            })
    }

    pub fn install(&self, bytes: &[u8]) -> Result<(), String> {
        self.update
            .install(bytes.to_vec())
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use base64::Engine as _;
    use cargo_packager_updater::semver::Version;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const BUNDLE: &[u8] = &[42; 128 * 1024];

    fn encode_public_key(pk: &minisign::PublicKey) -> Result<String, Box<dyn std::error::Error>> {
        Ok(base64::engine::general_purpose::STANDARD.encode(pk.to_box()?.to_string()))
    }

    struct TestServer {
        addr: std::net::SocketAddr,
        routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        running: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn start() -> Result<Self, Box<dyn std::error::Error>> {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            listener.set_nonblocking(true)?;
            let addr = listener.local_addr()?;
            let routes = Arc::new(Mutex::new(HashMap::new()));
            let running = Arc::new(AtomicBool::new(true));
            let routes_thread = Arc::clone(&routes);
            let running_thread = Arc::clone(&running);
            let handle = thread::spawn(move || {
                while running_thread.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => serve(stream, &routes_thread),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Ok(Self {
                addr,
                routes,
                running,
                handle: Some(handle),
            })
        }

        fn set(&self, path: &str, body: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
            self.routes
                .lock()
                .map_err(|_| "routes mutex poisoned")?
                .insert(path.to_owned(), body);
            Ok(())
        }

        fn url(&self, path: &str) -> String {
            format!("http://{}{path}", self.addr)
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.running.store(false, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn serve(mut stream: TcpStream, routes: &Arc<Mutex<HashMap<String, Vec<u8>>>>) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let Ok(cloned) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(cloned);
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).is_err() {
            return;
        }
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .to_owned();
        loop {
            let mut header = String::new();
            match reader.read_line(&mut header) {
                Ok(0) | Err(_) => break,
                Ok(_) if header == "\r\n" => break,
                Ok(_) => {}
            }
        }

        let body = routes.lock().ok().and_then(|map| map.get(&path).cloned());
        let status = if body.is_some() { 200 } else { 404 };
        let body = body.unwrap_or_default();
        let reason = if status == 200 { "OK" } else { "Not Found" };
        let head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&body);
        let _ = stream.flush();
    }

    fn keypair() -> Result<minisign::KeyPair, Box<dyn std::error::Error>> {
        Ok(minisign::KeyPair::generate_unencrypted_keypair(
            minisign::KeyAlgorithm::Ed25519,
        )?)
    }

    fn sign(
        keypair: &minisign::KeyPair,
        bytes: &[u8],
    ) -> Result<String, Box<dyn std::error::Error>> {
        let signature = minisign::sign(None, &keypair.sk, bytes, None, None)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(signature.to_string()))
    }

    fn manifest(
        url: &str,
        signature: &str,
        version: &str,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let platform = serde_json::json!({
            "signature": signature,
            "url": url,
            "format": "appimage",
        });
        Ok(serde_json::to_vec(&serde_json::json!({
            "version": version,
            "pub_date": "2026-09-11T00:00:00Z",
            "platforms": {
                "linux-x86_64": platform,
                "linux-aarch64": platform,
                "macos-x86_64": platform,
                "macos-aarch64": platform,
                "windows-x86_64": platform,
                "windows-aarch64": platform,
            }
        }))?)
    }

    fn make_source(
        server: &TestServer,
        pubkey: &str,
        target: &std::path::Path,
    ) -> Result<CargoPackagerSource, Box<dyn std::error::Error>> {
        Ok(
            CargoPackagerSource::new(&server.url("/latest.json"), pubkey, "0.1.0")?
                .with_executable(target.to_path_buf()),
        )
    }

    fn temp_target(name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let path = std::env::temp_dir().join(format!(
            "pixiview-update-{name}-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "-")
        ));
        std::fs::write(&path, b"old appimage")?;
        Ok(path)
    }

    fn ensure(condition: bool, message: &str) -> TestResult {
        if condition {
            Ok(())
        } else {
            Err(message.into())
        }
    }

    fn ensure_eq<T: PartialEq + std::fmt::Debug>(actual: &T, expected: &T) -> TestResult {
        if actual == expected {
            Ok(())
        } else {
            Err(format!("expected {expected:?}, got {actual:?}").into())
        }
    }

    #[test]
    fn signed_bundle_downloads_with_cumulative_progress() -> TestResult {
        let server = TestServer::start()?;
        let keys = keypair()?;
        let pubkey = encode_public_key(&keys.pk)?;
        let signature = sign(&keys, BUNDLE)?;
        server.set("/bundle", BUNDLE.to_vec())?;
        server.set(
            "/latest.json",
            manifest(&server.url("/bundle"), &signature, "0.2.0")?,
        )?;
        let target = temp_target("ready")?;
        let source = make_source(&server, &pubkey, &target)?;

        let update = source
            .check()
            .map_err(|_| "check failed")?
            .ok_or("expected update")?;
        ensure_eq(update.version(), &Version::new(0, 2, 0))?;

        let seen = Mutex::new(Vec::new());
        let bytes = update
            .download(|received, total| {
                if let Ok(mut guard) = seen.lock() {
                    guard.push((received, total));
                }
            })
            .map_err(|_| "download failed")?;
        ensure_eq(&bytes.as_slice(), &BUNDLE)?;

        let seen = seen.into_inner().map_err(|_| "mutex poisoned")?;
        ensure(!seen.is_empty(), "progress callback should fire")?;
        let bundle_len = u64::try_from(BUNDLE.len())?;
        ensure_eq(
            &seen.first().and_then(|(_, total)| *total),
            &Some(bundle_len),
        )?;
        ensure_eq(
            &seen.last().map(|(received, _)| *received),
            &Some(bundle_len),
        )?;
        ensure(
            seen.windows(2).all(|pair| match pair {
                [prev, next] => prev.0 <= next.0,
                _ => false,
            }),
            "progress should be monotonic",
        )?;

        #[cfg(target_os = "linux")]
        {
            update.install(&bytes)?;
            ensure_eq(&std::fs::read(&target)?.as_slice(), &BUNDLE)?;
        }
        let _ = std::fs::remove_file(&target);
        Ok(())
    }

    #[test]
    fn tampered_bundle_is_rejected() -> TestResult {
        let server = TestServer::start()?;
        let keys = keypair()?;
        let pubkey = encode_public_key(&keys.pk)?;
        let signature = sign(&keys, BUNDLE)?;
        let mut tampered = BUNDLE.to_vec();
        tampered.extend_from_slice(b"tampered");
        server.set("/bundle", tampered)?;
        server.set(
            "/latest.json",
            manifest(&server.url("/bundle"), &signature, "0.2.0")?,
        )?;
        let target = temp_target("tampered")?;
        let source = make_source(&server, &pubkey, &target)?;

        let update = source
            .check()
            .map_err(|_| "check failed")?
            .ok_or("expected update")?;
        ensure_eq(&update.download(|_, _| {}), &Err(UpdateFailure::Download))?;
        let _ = std::fs::remove_file(&target);
        Ok(())
    }

    #[test]
    fn bundle_signed_by_another_key_is_rejected() -> TestResult {
        let server = TestServer::start()?;
        let trusted = keypair()?;
        let attacker = keypair()?;
        let pubkey = encode_public_key(&trusted.pk)?;
        let signature = sign(&attacker, BUNDLE)?;
        server.set("/bundle", BUNDLE.to_vec())?;
        server.set(
            "/latest.json",
            manifest(&server.url("/bundle"), &signature, "0.2.0")?,
        )?;
        let target = temp_target("wrong-key")?;
        let source = make_source(&server, &pubkey, &target)?;

        let update = source
            .check()
            .map_err(|_| "check failed")?
            .ok_or("expected update")?;
        ensure_eq(&update.download(|_, _| {}), &Err(UpdateFailure::Download))?;
        let _ = std::fs::remove_file(&target);
        Ok(())
    }

    #[test]
    fn missing_signature_is_rejected() -> TestResult {
        let server = TestServer::start()?;
        let keys = keypair()?;
        let pubkey = encode_public_key(&keys.pk)?;
        server.set("/bundle", BUNDLE.to_vec())?;
        server.set(
            "/latest.json",
            manifest(&server.url("/bundle"), "", "0.2.0")?,
        )?;
        let target = temp_target("unsigned")?;
        let source = make_source(&server, &pubkey, &target)?;

        let update = source
            .check()
            .map_err(|_| "check failed")?
            .ok_or("expected update")?;
        ensure_eq(&update.download(|_, _| {}), &Err(UpdateFailure::Download))?;
        let _ = std::fs::remove_file(&target);
        Ok(())
    }

    #[test]
    fn equal_or_fallback_version_offers_no_update() -> TestResult {
        let server = TestServer::start()?;
        let keys = keypair()?;
        let pubkey = encode_public_key(&keys.pk)?;
        let signature = sign(&keys, BUNDLE)?;
        server.set("/bundle", BUNDLE.to_vec())?;
        let target = temp_target("equal")?;
        let source = make_source(&server, &pubkey, &target)?;

        for version in ["0.1.0", "0.0.0"] {
            server.set(
                "/latest.json",
                manifest(&server.url("/bundle"), &signature, version)?,
            )?;
            ensure(
                source.check().map_err(|_| "check failed")?.is_none(),
                "expected no update",
            )?;
        }
        let _ = std::fs::remove_file(&target);
        Ok(())
    }

    #[test]
    fn missing_manifest_is_a_check_failure() -> TestResult {
        let server = TestServer::start()?;
        let keys = keypair()?;
        let pubkey = encode_public_key(&keys.pk)?;
        let target = temp_target("missing")?;
        let source = make_source(&server, &pubkey, &target)?;

        ensure(
            matches!(source.check(), Err(UpdateFailure::Check)),
            "expected check failure",
        )?;
        let _ = std::fs::remove_file(&target);
        Ok(())
    }

    #[test]
    fn empty_public_key_is_rejected() {
        assert!(
            CargoPackagerSource::new("https://example.com/latest.json", "  ", "0.1.0").is_err()
        );
    }
}
