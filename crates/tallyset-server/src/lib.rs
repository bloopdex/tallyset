//! Tallyset server.
//!
//! Two routers over one domain core and one store:
//! - the control plane, `/api/v1` (people and automation: sessions, API tokens);
//! - the distribution plane, `/dist/v1` (running applications: consumer tokens).

pub mod admin;
pub mod api;
pub mod auth;
pub mod db;
pub mod dist;
pub mod error;
pub mod limits;
pub mod metrics;
mod notify;
pub mod retention;
pub mod rollout;

use axum::Router;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

pub use db::Db;
pub use notify::Notifier;

/// Largest request body: a 1 MiB document plus JSON framing.
pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Settings {
    /// A consumer silent for longer than this is STALE.
    pub stale_after: Duration,
    /// Requests per minute per client address; 0 disables the limit.
    pub rate_limit_per_minute: u32,
    /// How often open rollouts are evaluated.
    pub rollout_tick: Duration,
    /// Reverse proxies whose X-Forwarded-For names the client (rate limits, logs). Empty: none.
    pub trusted_proxies: Vec<std::net::IpAddr>,
    /// Live (not stale) instances one environment of one application may have; more are refused.
    pub max_instances: u32,
    /// A request (its body included) must be answered within this; it stops clients that drip a body.
    /// Longer than the longest long poll.
    pub request_deadline: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            stale_after: Duration::from_secs(150),
            rate_limit_per_minute: 6000,
            rollout_tick: Duration::from_secs(1),
            trusted_proxies: Vec::new(),
            max_instances: 10_000,
            request_deadline: Duration::from_secs(90),
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub notify: Arc<Notifier>,
    pub settings: Arc<Settings>,
    pub metrics: Arc<metrics::Metrics>,
    pub limiter: Arc<limits::Limiter>,
}

impl AppState {
    pub fn new(db: Db, settings: Settings) -> AppState {
        AppState {
            db,
            notify: Arc::new(Notifier::default()),
            settings: Arc::new(settings),
            metrics: Arc::new(metrics::Metrics::default()),
            limiter: Arc::new(limits::Limiter::default()),
        }
    }
}

/// The full application: both planes, health and metrics, and the dashboard if `web_dir` is given.
pub fn router(state: AppState, web_dir: Option<PathBuf>) -> Router {
    let mut app = Router::new()
        .nest("/api/v1", api::router().merge(rollout::router()).merge(retention::router()))
        .nest("/dist/v1", dist::router())
        .merge(metrics::router())
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES));
    if let Some(dir) = web_dir {
        let index = dir.join("index.html");
        app = app.fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)));
    }
    app.layer(middleware::from_fn_with_state(state.clone(), access))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; img-src 'self' data:; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
            ),
        ))
        .layer(SetResponseHeaderLayer::overriding(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")))
        .layer(SetResponseHeaderLayer::overriding(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")))
        .layer(SetResponseHeaderLayer::overriding(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")))
        .with_state(state)
}

/// Per-address rate limit and one structured log line per request (path without query string).
async fn access(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    if let Some(ConnectInfo(peer)) = req.extensions().get::<ConnectInfo<SocketAddr>>().copied()
        && let Some(client) = forwarded_client(&state.settings.trusted_proxies, peer.ip(), req.headers())
    {
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(client, peer.port())));
    }
    let addr = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let limit = state.settings.rate_limit_per_minute;
    state.metrics.requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Some(ip) = addr
        && limit > 0
        && !state.limiter.allow(&format!("ip:{}", limits::client_key(ip)), limit, Duration::from_secs(60))
    {
        state.metrics.rate_limited.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return error::ApiError::too_many().into_response();
    }
    let (method, path) = (req.method().clone(), req.uri().path().to_owned());
    let started = Instant::now();
    let Ok(res) = tokio::time::timeout(state.settings.request_deadline, next.run(req)).await else {
        return error::ApiError::new(axum::http::StatusCode::REQUEST_TIMEOUT, "request_timeout", "the request took too long")
            .into_response();
    };
    tracing::info!(
        method = %method,
        path = %path,
        status = res.status().as_u16(),
        ms = started.elapsed().as_millis() as u64,
        client = ?addr,
        "request"
    );
    res
}

#[derive(Debug, Clone)]
pub struct ServeOptions {
    pub data_dir: PathBuf,
    pub listen: SocketAddr,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
    pub web_dir: Option<PathBuf>,
    pub allow_plaintext: bool,
    pub settings: Settings,
}

pub fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("TALLYSET_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().json().with_writer(std::io::stderr).with_env_filter(filter).try_init();
}

/// Run the server until Ctrl-C / SIGTERM.
pub async fn serve(opts: ServeOptions) -> Result<(), String> {
    let tls = match (&opts.tls_cert, &opts.tls_key) {
        (Some(c), Some(k)) => Some(tls_config(c, k)?),
        (None, None) => None,
        _ => return Err("--tls-cert and --tls-key go together".into()),
    };
    if tls.is_none() && !opts.listen.ip().is_loopback() && !opts.allow_plaintext {
        return Err(format!(
            "refusing to serve plain HTTP on {} (not a loopback address): give --tls-cert/--tls-key, \
             or put Tallyset behind a TLS-terminating proxy and pass --allow-plaintext",
            opts.listen
        ));
    }
    // Held until the server stops: a second server or a restore on this directory is refused.
    let _lock = db::lock(&opts.data_dir).map_err(|e| e.to_string())?;
    let db = Db::open(&opts.data_dir).map_err(|e| e.to_string())?;
    let state = AppState::new(db, opts.settings.clone());
    tokio::spawn(rollout::clock(state.clone()));
    let mut app = router(state, opts.web_dir.clone());
    if tls.is_some() {
        // Behind a proxy, the proxy decides this.
        app =
            app.layer(SetResponseHeaderLayer::overriding(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000")));
    }
    let listener = tokio::net::TcpListener::bind(opts.listen).await.map_err(|e| format!("cannot listen on {}: {e}", opts.listen))?;
    let scheme = if tls.is_some() { "https" } else { "http" };
    tracing::info!(address = %format!("{scheme}://{}", listener.local_addr().map_err(|e| e.to_string())?), dashboard = opts.web_dir.is_some(), "tallyset serving");
    serve_connections(listener, app, tls).await
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("stopping");
}

pub fn tls_config(cert: &std::path::Path, key: &std::path::Path) -> Result<Arc<rustls::ServerConfig>, String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let read = |p: &std::path::Path| std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()));
    let certs =
        CertificateDer::pem_slice_iter(&read(cert)?).collect::<Result<Vec<_>, _>>().map_err(|e| format!("{}: {e}", cert.display()))?;
    if certs.is_empty() {
        return Err(format!("{} holds no certificate", cert.display()));
    }
    let key = PrivateKeyDer::from_pem_slice(&read(key)?).map_err(|e| format!("{}: no usable private key ({e})", key.display()))?;
    // shortcut: ring (no post-quantum key exchange) because aws-lc-rs needs cmake and nasm on Windows; switch when that is acceptable.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("certificate and key do not match: {e}"))?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

/// Accept connections until shutdown, with or without TLS. Each request's headers must arrive within
/// 30 s, which also closes keep-alive connections idle that long; a long poll is unaffected, since its
/// headers arrived at once.
pub async fn serve_connections(
    listener: tokio::net::TcpListener,
    app: Router,
    tls: Option<Arc<rustls::ServerConfig>>,
) -> Result<(), String> {
    serve_with_timeouts(listener, app, tls, Duration::from_secs(30), Duration::from_secs(10)).await
}

/// [`serve_connections`] with other header and TLS handshake limits, so tests need not wait 30 s.
#[doc(hidden)]
pub async fn serve_with_timeouts(
    listener: tokio::net::TcpListener,
    app: Router,
    tls: Option<Arc<rustls::ServerConfig>>,
    header: Duration,
    handshake: Duration,
) -> Result<(), String> {
    use hyper_util::rt::{TokioIo, TokioTimer};
    use hyper_util::service::TowerToHyperService;
    use tower::ServiceExt;
    let acceptor = tls.map(tokio_rustls::TlsAcceptor::from);
    let stop = shutdown();
    tokio::pin!(stop);
    loop {
        let (tcp, peer) = tokio::select! {
            r = listener.accept() => match r {
                Ok(x) => x,
                // Out of file descriptors, say: wait instead of spinning.
                Err(e) => { tracing::warn!(error = %e, "accept failed"); tokio::time::sleep(Duration::from_millis(50)).await; continue; }
            },
            _ = &mut stop => return Ok(()),
        };
        let (acceptor, app) = (acceptor.clone(), app.clone());
        tokio::spawn(async move {
            let svc = TowerToHyperService::new(app.map_request(move |mut r: hyper::Request<hyper::body::Incoming>| {
                r.extensions_mut().insert(ConnectInfo(peer));
                r
            }));
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(TokioTimer::new()).header_read_timeout(header);
            match acceptor {
                None => {
                    let _ = http.serve_connection(TokioIo::new(tcp), svc).await;
                }
                Some(acceptor) => {
                    let Ok(Ok(tls)) = tokio::time::timeout(handshake, acceptor.accept(tcp)).await else {
                        return;
                    };
                    let _ = http.serve_connection(TokioIo::new(tls), svc).await;
                }
            }
        });
    }
}

/// The client a trusted proxy forwarded for: the last X-Forwarded-For entry, the one that proxy added.
/// Earlier entries come from the client and are not believed.
fn forwarded_client(trusted: &[std::net::IpAddr], peer: std::net::IpAddr, headers: &axum::http::HeaderMap) -> Option<std::net::IpAddr> {
    let peer = peer.to_canonical();
    // A dual-stack listener sees an IPv4 proxy as ::ffff:a.b.c.d.
    if !trusted.iter().any(|t| t.to_canonical() == peer) {
        return None;
    }
    let last = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).next_back()?;
    last.trim().parse::<std::net::IpAddr>().ok().map(|ip| ip.to_canonical())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_trusted_proxy_names_the_client() {
        let proxy: std::net::IpAddr = "10.0.0.2".parse().unwrap();
        let mut h = axum::http::HeaderMap::new();
        h.append("x-forwarded-for", "1.1.1.1, 203.0.113.7".parse().unwrap());
        assert_eq!(forwarded_client(&[proxy], proxy, &h), Some("203.0.113.7".parse().unwrap()));
        assert_eq!(forwarded_client(&[], proxy, &h), None);
        assert_eq!(forwarded_client(&[proxy], "10.0.0.3".parse().unwrap(), &h), None);
        // A dual-stack listener sees the proxy as IPv4-mapped.
        assert_eq!(forwarded_client(&[proxy], "::ffff:10.0.0.2".parse().unwrap(), &h), Some("203.0.113.7".parse().unwrap()));
        h.append("x-forwarded-for", "2001:db8::1".parse().unwrap());
        assert_eq!(forwarded_client(&[proxy], proxy, &h), Some("2001:db8::1".parse().unwrap()));
        h.insert("x-forwarded-for", "garbage".parse().unwrap());
        assert_eq!(forwarded_client(&[proxy], proxy, &h), None);
    }
}
