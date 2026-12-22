//! GPUI `HttpClient` backed by `reqwest`
//! and a shared Tokio runtime that injects the required Pixiv `Referer` header
//! and maintains a sharded local disk cache for allowlisted `pximg.net` image CDN hosts.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{AsyncReadExt as _, FutureExt as _, TryStreamExt as _};
use gpui_kit::Result;
use gpui_kit::http_client::{
    AsyncBody, HttpClient, RedirectPolicy, Request, Response, Url,
    http::{
        HeaderValue, Method, StatusCode, Uri,
        header::{CONTENT_TYPE, REFERER, USER_AGENT},
    },
};
use reqwest::redirect;
use tokio::sync::Semaphore;

const PIXIV_REFERER: &str = "https://www.pixiv.net/";
const PIXIV_IMAGE_USER_AGENT: &str = "PixivAndroidApp/5.0.234 (Android 11; Pixel 5)";
const ALLOWED_IMAGE_HOST_SUFFIX: &str = "pximg.net";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const SHARD_DIVISOR: u64 = 1_000_000;
const MAX_CONCURRENT_IMAGE_FETCHES: usize = 20;

fn shared_http_runtime() -> std::io::Result<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<std::result::Result<tokio::runtime::Runtime, String>> =
        OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .thread_name("pixiview-http")
                .enable_all()
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|message| std::io::Error::other(message.clone()))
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

async fn write_cache_atomic(path: &Path, bytes: &[u8]) {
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
    if tokio::fs::write(&tmp_path, bytes).await.is_ok()
        && tokio::fs::rename(&tmp_path, path).await.is_err()
    {
        let _ = tokio::fs::remove_file(&tmp_path).await;
    }
}

/// GPUI `HttpClient` using `reqwest` that attaches Pixiv CDN headers
/// and caches `*.pximg.net` thumbnails on disk with bounded concurrency.
pub struct PixivHttpClient {
    follow: reqwest::Client,
    no_follow: reqwest::Client,
    cache_dir: Option<PathBuf>,
    image_semaphore: Arc<Semaphore>,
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
        Ok(Self {
            follow: build(redirect::Policy::limited(10))?,
            no_follow: build(redirect::Policy::none())?,
            cache_dir: default_cache_dir(),
            image_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IMAGE_FETCHES)),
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

        let cache_path = if is_pixiv_image && head.method == Method::GET {
            self.cache_dir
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

            if let Some(path) = cache_path {
                let fetched = runtime
                    .spawn(async move {
                        let _permit = semaphore.acquire_owned().await;
                        let response = request.send().await?;
                        let status = response.status();
                        let version = response.version();
                        let headers = response.headers().clone();
                        let bytes = response.bytes().await?;
                        if status.is_success() && !bytes.is_empty() {
                            write_cache_atomic(&path, &bytes).await;
                        }
                        Ok::<_, reqwest::Error>((status, version, headers, bytes))
                    })
                    .await??;

                let mut builder = Response::builder().status(fetched.0).version(fetched.1);
                if let Some(headers) = builder.headers_mut() {
                    *headers = fetched.2;
                }
                return Ok(builder.body(AsyncBody::from(fetched.3.to_vec()))?);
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
    }
}
