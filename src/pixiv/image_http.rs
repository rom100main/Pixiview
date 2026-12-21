//! GPUI `HttpClient` backed by `reqwest` and a shared Tokio runtime that injects
//! the required Pixiv `Referer` header for allowlisted `pximg.net` image CDN hosts.
use std::sync::OnceLock;
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{AsyncReadExt as _, FutureExt as _, TryStreamExt as _};
use gpui_kit::Result;
use gpui_kit::http_client::{
    AsyncBody, HttpClient, RedirectPolicy, Request, Response, Url,
    http::{
        HeaderValue,
        header::{REFERER, USER_AGENT},
    },
};
use reqwest::redirect;

const PIXIV_REFERER: &str = "https://www.pixiv.net/";
const PIXIV_IMAGE_USER_AGENT: &str = "PixivAndroidApp/5.0.234 (Android 11; Pixel 5)";
const ALLOWED_IMAGE_HOST_SUFFIX: &str = "pximg.net";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

fn shared_http_runtime() -> std::io::Result<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<std::result::Result<tokio::runtime::Runtime, String>> =
        OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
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
pub fn is_pixiv_image_uri(uri: &gpui_kit::http_client::http::Uri) -> bool {
    uri.scheme_str()
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https"))
        && uri
            .host()
            .is_some_and(|host| host_matches_suffix(host, ALLOWED_IMAGE_HOST_SUFFIX))
}

/// GPUI `HttpClient` using `reqwest` that attaches Pixiv CDN headers for `*.pximg.net`.
pub struct PixivHttpClient {
    follow: reqwest::Client,
    no_follow: reqwest::Client,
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
        if is_pixiv_image_uri(&head.uri) {
            head.headers
                .insert(REFERER, HeaderValue::from_static(PIXIV_REFERER));
            head.headers
                .entry(USER_AGENT)
                .or_insert_with(|| HeaderValue::from_static(PIXIV_IMAGE_USER_AGENT));
        }

        let client = match head.extensions.get::<RedirectPolicy>() {
            Some(RedirectPolicy::NoFollow) => self.no_follow.clone(),
            _ => self.follow.clone(),
        };

        async move {
            let mut request_bytes = Vec::new();
            body.read_to_end(&mut request_bytes).await?;

            let request = client
                .request(head.method, head.uri.to_string())
                .headers(head.headers)
                .body(request_bytes);

            let runtime = shared_http_runtime()?;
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
    use gpui_kit::http_client::http::Uri;

    use super::is_pixiv_image_uri;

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
}
