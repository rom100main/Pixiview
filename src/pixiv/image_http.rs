//! GPUI `HttpClient` backed by `reqwest`
//! and a shared Tokio runtime that injects the required Pixiv `Referer` header
//! and maintains a sharded local disk cache for allowlisted `pximg.net` image CDN hosts.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use futures::future::BoxFuture;
use futures::{AsyncReadExt as _, FutureExt as _, StreamExt as _, TryStreamExt as _};
use gpui_kit::Result;
use gpui_kit::http_client::{
    AsyncBody, HttpClient, RedirectPolicy, Request, Response, Url,
    http::{
        HeaderMap, HeaderValue, Method, StatusCode, Uri, Version,
        header::{CONTENT_TYPE, REFERER, USER_AGENT},
    },
};
use reqwest::redirect;
use tokio::sync::{Semaphore, watch};

use super::runtime::shared_tokio_runtime;

const PIXIV_REFERER: &str = "https://www.pixiv.net/";
const PIXIV_IMAGE_USER_AGENT: &str = "PixivAndroidApp/5.0.234 (Android 11; Pixel 5)";
const ALLOWED_IMAGE_HOST_SUFFIX: &str = "pximg.net";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const SHARD_DIVISOR: u64 = 1_000_000;
const MAX_CONCURRENT_IMAGE_FETCHES: usize = 20;
const SAVE_DOWNLOAD_CONCURRENCY: usize = 4;
const MAX_CACHE_BYTES: u64 = 3 * 1024 * 1024 * 1024;
const CACHE_EVICT_BYTES: u64 = 500 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CachePruneStats {
    deleted_files: usize,
    deleted_bytes: u64,
    remaining_bytes: u64,
}

struct CacheEntry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

fn collect_cache_entries(dir: &Path, out: &mut Vec<CacheEntry>) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_cache_entries(&path, out);
        } else if meta.is_file() {
            let is_tmp = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("tmp"));
            if is_tmp {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push(CacheEntry {
                path,
                size: meta.len(),
                modified,
            });
        }
    }
}

/// Checks `cache_dir` total size and, when strictly above `max_bytes`, deletes the oldest
/// cached files until at least `evict_bytes` below `max_bytes` (`remaining <= max_bytes - evict_bytes`).
fn prune_cache_dir(cache_dir: &Path, max_bytes: u64, evict_bytes: u64) -> CachePruneStats {
    if !cache_dir.exists() {
        return CachePruneStats::default();
    }
    let mut entries = Vec::new();
    collect_cache_entries(cache_dir, &mut entries);

    let total_bytes = entries
        .iter()
        .fold(0_u64, |acc, item| acc.saturating_add(item.size));
    if total_bytes <= max_bytes {
        return CachePruneStats {
            deleted_files: 0,
            deleted_bytes: 0,
            remaining_bytes: total_bytes,
        };
    }

    let target_bytes = max_bytes.saturating_sub(evict_bytes);
    entries.sort_by(|a, b| {
        a.modified
            .cmp(&b.modified)
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut remaining = total_bytes;
    let mut deleted_files = 0_usize;
    let mut deleted_bytes = 0_u64;

    for entry in entries {
        if remaining <= target_bytes {
            break;
        }
        if std::fs::remove_file(&entry.path).is_ok() {
            remaining = remaining.saturating_sub(entry.size);
            deleted_bytes = deleted_bytes.saturating_add(entry.size);
            deleted_files = deleted_files.saturating_add(1);
        }
    }

    CachePruneStats {
        deleted_files,
        deleted_bytes,
        remaining_bytes: remaining,
    }
}

struct CacheQuota {
    tracked_bytes: AtomicU64,
    pruning: AtomicBool,
}

impl CacheQuota {
    const fn new() -> Self {
        Self {
            tracked_bytes: AtomicU64::new(0),
            pruning: AtomicBool::new(false),
        }
    }

    fn record_write(&'static self, cache_dir: &Path, written_bytes: usize) {
        let added = u64::try_from(written_bytes).unwrap_or(0);
        let new_total = self
            .tracked_bytes
            .fetch_add(added, Ordering::Relaxed)
            .saturating_add(added);
        if new_total > MAX_CACHE_BYTES {
            self.trigger_background_prune(cache_dir.to_path_buf());
        }
    }

    fn trigger_background_prune(&'static self, cache_dir: PathBuf) {
        if self
            .pruning
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let Ok(runtime) = shared_http_runtime() else {
            self.pruning.store(false, Ordering::Release);
            return;
        };
        runtime.spawn_blocking(move || {
            let stats = prune_cache_dir(&cache_dir, MAX_CACHE_BYTES, CACHE_EVICT_BYTES);
            self.tracked_bytes
                .store(stats.remaining_bytes, Ordering::Relaxed);
            if stats.deleted_files > 0 {
                let freed_mib = stats.deleted_bytes / (1024 * 1024);
                let remaining_mib = stats.remaining_bytes / (1024 * 1024);
                eprintln!(
                    "[pixiview][cache] pruned {} oldest files ({freed_mib} MiB freed, {remaining_mib} MiB remaining)",
                    stats.deleted_files
                );
            }
            self.pruning.store(false, Ordering::Release);
        });
    }
}

fn cache_quota() -> &'static CacheQuota {
    static QUOTA: CacheQuota = CacheQuota::new();
    &QUOTA
}

fn shared_http_runtime() -> std::io::Result<&'static tokio::runtime::Runtime> {
    shared_tokio_runtime().map_err(|error| std::io::Error::other(error.to_string()))
}

fn host_matches_suffix(host: &str, suffix: &str) -> bool {
    host.eq_ignore_ascii_case(suffix)
        || (host.len() > suffix.len()
            && host
                .get(host.len().saturating_sub(suffix.len())..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
            && host
                .as_bytes()
                .get(host.len().saturating_sub(suffix.len()).saturating_sub(1))
                == Some(&b'.'))
}

/// Returns `true` when `uri` is an HTTPS URL hosted on `pximg.net` or a subdomain.
#[must_use]
pub fn is_pixiv_image_uri(uri: &Uri) -> bool {
    uri.scheme_str()
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https"))
        && uri
            .host()
            .is_some_and(|host| host_matches_suffix(host, ALLOWED_IMAGE_HOST_SUFFIX))
}

fn default_cache_dir() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("Pixiview").join("images"))
}

fn cache_variant_dir(path: &str) -> Option<&str> {
    let trimmed = path.trim_start_matches('/');
    if trimmed.starts_with("img-original/") {
        return Some("original");
    }
    if trimmed.starts_with("img-master/") {
        return Some("large");
    }
    if let Some(after_c) = trimmed.strip_prefix("c/") {
        let spec = after_c.split('/').next()?;
        if spec == "360x360_70" {
            return None;
        }
        if !spec.is_empty()
            && spec
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Some(spec);
        }
    }
    None
}

/// Computes a safe, sharded local cache file path for a Pixiv CDN image URI, separating
/// resolution variants (`original`, `large`, `540x540_70`, etc.) so they never collide.
#[must_use]
pub fn cache_path_for_uri(cache_dir: &Path, uri: &Uri) -> Option<PathBuf> {
    let path = uri.path();
    let raw_name = path.rsplit('/').next()?.trim();
    if raw_name.is_empty()
        || raw_name.contains("..")
        || !raw_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return None;
    }

    let shard = raw_name
        .split('_')
        .next()
        .and_then(|prefix| prefix.parse::<u64>().ok())
        .map_or_else(|| "misc".to_owned(), |id| (id / SHARD_DIVISOR).to_string());

    let dir = match cache_variant_dir(path) {
        Some(variant) => cache_dir.join(shard).join(variant),
        None => cache_dir.join(shard),
    };
    Some(dir.join(raw_name))
}

fn content_type_for_path(path: &Path) -> HeaderValue {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => HeaderValue::from_static("image/png"),
        Some("webp") => HeaderValue::from_static("image/webp"),
        Some("gif") => HeaderValue::from_static("image/gif"),
        _ => HeaderValue::from_static("image/jpeg"),
    }
}

async fn write_cache_atomic(cache_root: &Path, path: &Path, bytes: &[u8]) {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent()
        && tokio::fs::create_dir_all(parent).await.is_err()
    {
        return;
    }
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(format!(".{seq}.tmp"));
    let tmp_path = PathBuf::from(tmp_name);
    if tokio::fs::write(&tmp_path, bytes).await.is_ok() {
        if tokio::fs::rename(&tmp_path, path).await.is_ok() {
            cache_quota().record_write(cache_root, bytes.len());
        } else {
            let _ = tokio::fs::remove_file(&tmp_path).await;
        }
    }
}

/// Extracts a safe basename from a Pixiv CDN image URL (e.g. `123456789_p0.png`),
/// falling back to `{illust_id}_p{page_index}.jpg` if the path segment is missing or unsafe.
#[must_use]
pub fn download_filename_for_url(raw_url: &str, illust_id: i64, page_index: usize) -> String {
    if let Ok(uri) = raw_url.parse::<Uri>()
        && let Some(raw_name) = uri.path().rsplit('/').next().map(str::trim)
        && !raw_name.is_empty()
        && !raw_name.contains("..")
        && raw_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return raw_name.to_owned();
    }
    format!("{illust_id}_p{page_index}.jpg")
}

fn shared_download_client() -> std::result::Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<std::result::Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(READ_TIMEOUT)
                .redirect(redirect::Policy::limited(10))
                .build()
                .map_err(|e| format!("Failed to build HTTP client: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

async fn save_single_image(
    client: reqwest::Client,
    downloads_dir: Arc<PathBuf>,
    cache_dir: Option<Arc<PathBuf>>,
    illust_id: i64,
    index: usize,
    raw_url: String,
) -> std::result::Result<(), String> {
    let uri = raw_url
        .parse::<Uri>()
        .map_err(|_| format!("Invalid image URL: {raw_url}"))?;
    if !is_pixiv_image_uri(&uri) {
        return Err("Refused to download non-Pixiv image URL.".to_owned());
    }

    let cached_path = cache_dir
        .as_deref()
        .and_then(|dir| cache_path_for_uri(dir, &uri));
    let bytes = if let Some(ref path) = cached_path
        && let Ok(cached) = tokio::fs::read(path).await
        && !cached.is_empty()
    {
        cached
    } else {
        let resp = client
            .get(&raw_url)
            .header(REFERER, PIXIV_REFERER)
            .header(USER_AGENT, PIXIV_IMAGE_USER_AGENT)
            .send()
            .await
            .map_err(|e| format!("Failed to download image: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Pixiv image CDN returned HTTP {}", resp.status()));
        }
        let data = resp
            .bytes()
            .await
            .map_err(|e| format!("Failed to read image bytes: {e}"))?
            .to_vec();
        if let (Some(root), Some(path)) = (cache_dir.as_deref(), cached_path.as_deref())
            && !data.is_empty()
        {
            write_cache_atomic(root, path, &data).await;
        }
        data
    };

    let filename = download_filename_for_url(&raw_url, illust_id, index);
    let target_path = downloads_dir.join(filename);
    tokio::fs::write(&target_path, &bytes)
        .await
        .map_err(|e| format!("Failed to write {}: {e}", target_path.display()))
}

/// Saves all full-resolution `urls` of an illustration into the user's Downloads folder.
/// Reuses already-cached full-resolution files from Pixiview's local cache when present,
/// otherwise fetches them from `*.pximg.net` with a pooled client and bounded concurrency.
///
/// # Errors
/// Returns a human-readable error message if the Downloads folder cannot be resolved,
/// a URL is invalid/disallowed, or network/disk I/O fails.
pub async fn save_pixiv_images_to_downloads(
    urls: Vec<String>,
    illust_id: i64,
) -> std::result::Result<usize, String> {
    if urls.is_empty() {
        return Err("No image URL available to save.".to_owned());
    }
    let downloads_dir = Arc::new(
        dirs::download_dir().ok_or_else(|| "Could not locate your Downloads folder.".to_owned())?,
    );
    let client = shared_download_client()?.clone();
    let total = urls.len();

    let runtime = shared_http_runtime().map_err(|e| format!("HTTP runtime error: {e}"))?;
    runtime
        .spawn(async move {
            tokio::fs::create_dir_all(downloads_dir.as_ref())
                .await
                .map_err(|e| format!("Failed to prepare Downloads folder: {e}"))?;

            let cache_dir = default_cache_dir().map(Arc::new);
            let mut stream = futures::stream::iter(urls.into_iter().enumerate())
                .map(|(index, raw_url)| {
                    save_single_image(
                        client.clone(),
                        downloads_dir.clone(),
                        cache_dir.clone(),
                        illust_id,
                        index,
                        raw_url,
                    )
                })
                .buffer_unordered(SAVE_DOWNLOAD_CONCURRENCY);

            while let Some(step) = stream.next().await {
                step?;
            }
            Ok(total)
        })
        .await
        .map_err(|e| format!("Image save task failed: {e}"))?
}

#[derive(Clone)]
struct CachedFetchPayload {
    status: StatusCode,
    version: Version,
    headers: HeaderMap,
    bytes: Arc<[u8]>,
}

type InFlightSlot = watch::Receiver<Option<std::result::Result<CachedFetchPayload, String>>>;
type InFlightMap = Arc<Mutex<HashMap<PathBuf, InFlightSlot>>>;

struct InFlightGuard {
    map: InFlightMap,
    key: PathBuf,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.key);
        }
    }
}

fn build_cached_response(payload: &CachedFetchPayload) -> Result<Response<AsyncBody>> {
    let mut builder = Response::builder()
        .status(payload.status)
        .version(payload.version);
    if let Some(headers) = builder.headers_mut() {
        *headers = payload.headers.clone();
    }
    Ok(builder.body(AsyncBody::from(payload.bytes.to_vec()))?)
}

async fn execute_cached_fetch(
    request: reqwest::RequestBuilder,
    root: &Path,
    path: &Path,
) -> std::result::Result<CachedFetchPayload, String> {
    let response = request.send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    let version = response.version();
    let headers = response.headers().clone();
    let bytes = response.bytes().await.map_err(|error| error.to_string())?;
    if status.is_success() && !bytes.is_empty() {
        write_cache_atomic(root, path, &bytes).await;
    }
    Ok(CachedFetchPayload {
        status,
        version,
        headers,
        bytes: Arc::from(bytes.as_ref()),
    })
}

async fn fetch_image_singleflight(
    runtime: &'static tokio::runtime::Runtime,
    in_flight: InFlightMap,
    semaphore: Arc<Semaphore>,
    request: reqwest::RequestBuilder,
    root: PathBuf,
    path: PathBuf,
) -> Result<Response<AsyncBody>> {
    let leader_or_waiter = {
        let mut map = in_flight
            .lock()
            .map_err(|_| std::io::Error::other("in-flight image lock poisoned"))?;
        let slot = map.get(&path).cloned().map_or_else(
            || {
                let (tx, rx) = watch::channel(None);
                map.insert(path.clone(), rx);
                Ok(tx)
            },
            Err,
        );
        drop(map);
        slot
    };

    let payload = match leader_or_waiter {
        Ok(tx) => runtime
            .spawn(async move {
                let _guard = InFlightGuard {
                    map: in_flight,
                    key: path.clone(),
                };
                let _permit = semaphore.acquire_owned().await;
                let fetched = execute_cached_fetch(request, &root, &path).await;
                let _ = tx.send(Some(fetched.clone()));
                fetched
            })
            .await?
            .map_err(std::io::Error::other)?,
        Err(mut rx) => runtime
            .spawn(async move {
                let val = rx
                    .wait_for(Option::is_some)
                    .await
                    .map_err(|_| "image fetch cancelled".to_owned())?;
                val.clone()
                    .unwrap_or_else(|| Err("image fetch cancelled".to_owned()))
            })
            .await?
            .map_err(std::io::Error::other)?,
    };

    build_cached_response(&payload)
}

/// GPUI `HttpClient` using `reqwest` that attaches Pixiv CDN headers,
/// deduplicates concurrent fetches per cache path, and caches `*.pximg.net` files on disk.
pub struct PixivHttpClient {
    follow: reqwest::Client,
    no_follow: reqwest::Client,
    cache_dir: Option<PathBuf>,
    image_semaphore: Arc<Semaphore>,
    in_flight: InFlightMap,
}

impl PixivHttpClient {
    /// Builds the follow and no-follow `reqwest` clients used by GPUI image loading.
    ///
    /// # Errors
    /// Returns an error if the underlying TLS/HTTP client fails to initialize.
    pub fn new() -> std::result::Result<Self, reqwest::Error> {
        let build = |policy| {
            reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(READ_TIMEOUT)
                .redirect(policy)
                .build()
        };
        let cache_dir = default_cache_dir();
        if let Some(ref dir) = cache_dir {
            cache_quota().trigger_background_prune(dir.clone());
        }
        Ok(Self {
            follow: build(redirect::Policy::limited(10))?,
            no_follow: build(redirect::Policy::none())?,
            cache_dir,
            image_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IMAGE_FETCHES)),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
        })
    }
}

impl HttpClient for PixivHttpClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, req: Request<AsyncBody>) -> BoxFuture<'static, Result<Response<AsyncBody>>> {
        let (mut head, mut body) = req.into_parts();
        let is_pixiv_image = is_pixiv_image_uri(&head.uri);
        if is_pixiv_image {
            head.headers
                .insert(REFERER, HeaderValue::from_static(PIXIV_REFERER));
            head.headers
                .entry(USER_AGENT)
                .or_insert_with(|| HeaderValue::from_static(PIXIV_IMAGE_USER_AGENT));
        }

        let cache_root = self.cache_dir.clone();
        let cache_path = if is_pixiv_image && head.method == Method::GET {
            cache_root
                .as_deref()
                .and_then(|dir| cache_path_for_uri(dir, &head.uri))
        } else {
            None
        };

        let client = match head.extensions.get::<RedirectPolicy>() {
            Some(RedirectPolicy::NoFollow) => self.no_follow.clone(),
            _ => self.follow.clone(),
        };
        let semaphore = self.image_semaphore.clone();
        let in_flight = self.in_flight.clone();

        async move {
            let runtime = shared_http_runtime()?;

            if let Some(ref path) = cache_path {
                let read_path = path.clone();
                if let Ok(Ok(cached_bytes)) = runtime
                    .spawn(async move { tokio::fs::read(&read_path).await })
                    .await
                {
                    let response = Response::builder()
                        .status(StatusCode::OK)
                        .header(CONTENT_TYPE, content_type_for_path(path))
                        .body(AsyncBody::from(cached_bytes))?;
                    return Ok(response);
                }
            }

            let mut request_bytes = Vec::new();
            body.read_to_end(&mut request_bytes).await?;

            let request = client
                .request(head.method, head.uri.to_string())
                .headers(head.headers)
                .body(request_bytes);

            if let (Some(root), Some(path)) = (cache_root, cache_path) {
                return fetch_image_singleflight(
                    runtime, in_flight, semaphore, request, root, path,
                )
                .await;
            }

            let response = runtime.spawn(request.send()).await??;
            let mut builder = Response::builder()
                .status(response.status())
                .version(response.version());
            if let Some(headers) = builder.headers_mut() {
                headers.clone_from(response.headers());
            }

            let stream = response
                .bytes_stream()
                .map_err(std::io::Error::other)
                .into_async_read();
            Ok(builder.body(AsyncBody::from_reader(stream))?)
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui_kit::http_client::http::Uri;

    use super::{cache_path_for_uri, is_pixiv_image_uri};

    fn parse_uri(raw: &str) -> Option<Uri> {
        raw.parse().ok()
    }

    #[test]
    fn matches_only_https_pximg_hosts() {
        assert!(
            parse_uri("https://i.pximg.net/c/360x360_70/img-master/img/1_p0_square1200.jpg")
                .is_some_and(|uri| is_pixiv_image_uri(&uri))
        );
        assert!(
            parse_uri("https://s.pximg.net/common/images/no_profile.png")
                .is_some_and(|uri| is_pixiv_image_uri(&uri))
        );
        assert!(
            parse_uri("https://pximg.net/test.jpg").is_some_and(|uri| is_pixiv_image_uri(&uri))
        );

        assert!(
            !parse_uri("http://i.pximg.net/test.jpg").is_some_and(|uri| is_pixiv_image_uri(&uri))
        );
        assert!(
            !parse_uri("https://evilpximg.net/test.jpg")
                .is_some_and(|uri| is_pixiv_image_uri(&uri))
        );
        assert!(
            !parse_uri("https://pximg.net.evil.example/test.jpg")
                .is_some_and(|uri| is_pixiv_image_uri(&uri))
        );
        assert!(
            !parse_uri("https://example.com/test.jpg").is_some_and(|uri| is_pixiv_image_uri(&uri))
        );
    }

    #[test]
    fn shards_pixiv_image_cache_paths_and_rejects_unsafe_names() {
        let base = Path::new("/tmp/pixiview-cache");
        let sharded = parse_uri(
            "https://i.pximg.net/c/360x360_70/img-master/img/2025/01/01/123456789_p0_square1200.jpg",
        )
        .and_then(|uri| cache_path_for_uri(base, &uri));
        assert_eq!(
            sharded,
            Some(base.join("123").join("123456789_p0_square1200.jpg"))
        );

        let medium = parse_uri(
            "https://i.pximg.net/c/540x540_70/img-master/img/2025/01/01/123456789_p0_master1200.jpg",
        )
        .and_then(|uri| cache_path_for_uri(base, &uri));
        let large =
            parse_uri("https://i.pximg.net/img-master/img/2025/01/01/123456789_p0_master1200.jpg")
                .and_then(|uri| cache_path_for_uri(base, &uri));
        let original =
            parse_uri("https://i.pximg.net/img-original/img/2025/01/01/123456789_p0.png")
                .and_then(|uri| cache_path_for_uri(base, &uri));
        assert_ne!(medium, large);
        assert_eq!(
            original,
            Some(base.join("123").join("original").join("123456789_p0.png"))
        );

        let misc = parse_uri("https://s.pximg.net/common/images/no_profile.png")
            .and_then(|uri| cache_path_for_uri(base, &uri));
        assert_eq!(misc, Some(base.join("misc").join("no_profile.png")));

        let traversal = parse_uri("https://i.pximg.net/a/..secret.jpg")
            .and_then(|uri| cache_path_for_uri(base, &uri));
        assert_eq!(traversal, None);

        assert_eq!(
            super::download_filename_for_url(
                "https://i.pximg.net/img-original/img/2025/01/01/123456789_p0.png",
                123_456_789,
                0
            ),
            "123456789_p0.png"
        );
        assert_eq!(
            super::download_filename_for_url("https://i.pximg.net/a/..evil.png", 42, 2),
            "42_p2.jpg"
        );
    }

    #[test]
    fn prunes_oldest_cached_files_when_exceeding_max_size() {
        use std::time::{Duration, SystemTime};

        let Ok(tmp) = tempfile::tempdir() else {
            return;
        };
        let shard_a = tmp.path().join("1").join("original");
        let shard_b = tmp.path().join("2");
        assert!(std::fs::create_dir_all(&shard_a).is_ok());
        assert!(std::fs::create_dir_all(&shard_b).is_ok());

        let base_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let write_sized = |path: &Path, len: usize, offset_secs: u64| {
            let Ok(file) = std::fs::File::create(path) else {
                return;
            };
            assert!(std::fs::write(path, vec![0xAB; len]).is_ok());
            assert!(
                file.set_modified(base_time + Duration::from_secs(offset_secs))
                    .is_ok()
            );
        };

        let oldest = shard_a.join("1_p0.png");
        let second = shard_b.join("2_p0.jpg");
        let third = shard_a.join("3_p0.png");
        let newest = shard_b.join("4_p0.jpg");

        write_sized(&oldest, 400, 10);
        write_sized(&second, 400, 20);
        write_sized(&third, 400, 30);
        write_sized(&newest, 400, 40);

        // Total = 1600 bytes; under max (2000) => no eviction.
        let noop = super::prune_cache_dir(tmp.path(), 2000, 500);
        assert_eq!(noop.deleted_files, 0);
        assert_eq!(noop.remaining_bytes, 1600);

        // Max = 1500, evict = 500 => target <= 1000 => deletes oldest two (800 bytes), leaves newest two (800 bytes).
        let pruned = super::prune_cache_dir(tmp.path(), 1500, 500);
        assert_eq!(pruned.deleted_files, 2);
        assert_eq!(pruned.deleted_bytes, 800);
        assert_eq!(pruned.remaining_bytes, 800);
        assert!(!oldest.exists());
        assert!(!second.exists());
        assert!(third.exists());
        assert!(newest.exists());
    }
}
