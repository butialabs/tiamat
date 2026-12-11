//! Health check, panic recovery, the connection limit and the HTTP listener.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use http::Request as HttpRequest;
use http::{HeaderValue, StatusCode, header};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use serde_json::json;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::config::ServerConfig;
use crate::handler::Handler;
use crate::log;

fn plain(status: StatusCode, msg: &str) -> Response {
    let mut r = Response::new(Body::from(format!("{msg}\n")));
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

async fn health() -> Response {
    let mut r = Response::new(Body::from("ok\n"));
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

async fn limit_clients(State(sem): State<Arc<Semaphore>>, req: Request, next: Next) -> Response {
    let Ok(_permit) = sem.try_acquire() else {
        let mut r = plain(StatusCode::SERVICE_UNAVAILABLE, "server busy");
        r.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return r;
    };
    next.run(req).await
}

fn on_panic(err: Box<dyn std::any::Any + Send + 'static>) -> Response {
    let msg = err
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "panic".into());
    log::error("panic", &[("err", json!(msg))]);
    plain(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

/// The application: /health, then every request to the handler.
pub fn app(c: &ServerConfig, h: Arc<Handler>) -> Router {
    let mut r = Router::new()
        .route("/health", get(health))
        .fallback(move |req: Request| h.clone().serve(req));
    if c.max_clients > 0 {
        let sem = Arc::new(Semaphore::new(c.max_clients as usize));
        r = r.layer(middleware::from_fn_with_state(sem, limit_clients));
    }
    r.layer(tower_http::catch_panic::CatchPanicLayer::custom(on_panic))
}

/// ":8080" listens on every interface, IPv6 and IPv4.
pub fn listen_addr(listen: &str) -> String {
    if listen.starts_with(':') {
        format!("[::]{listen}")
    } else {
        listen.to_owned()
    }
}

pub async fn bind(listen: &str) -> std::io::Result<tokio::net::TcpListener> {
    let addr = listen_addr(listen);
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => Ok(l),
        // No IPv6: fall back to IPv4 only.
        Err(_) if listen.starts_with(':') => {
            tokio::net::TcpListener::bind(format!("0.0.0.0{listen}")).await
        }
        Err(e) => Err(e),
    }
}

/// Serves until shutdown is cancelled, then waits up to grace for open requests.
pub async fn serve(
    listener: tokio::net::TcpListener,
    app: Router,
    read_timeout: Duration,
    shutdown: CancellationToken,
    grace: Duration,
) -> std::io::Result<()> {
    let mut builder = auto::Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .title_case_headers(true)
        .header_read_timeout(if read_timeout.is_zero() {
            None
        } else {
            Some(read_timeout)
        })
        .max_buf_size(64 << 10);
    builder
        .http2()
        .timer(TokioTimer::new())
        .keep_alive_interval(Some(Duration::from_secs(60)));
    let builder = Arc::new(builder);
    let graceful = GracefulShutdown::new();
    loop {
        let (stream, peer): (tokio::net::TcpStream, SocketAddr) = tokio::select! {
            r = listener.accept() => match r {
                Ok(v) => v,
                Err(e) => {
                    // EMFILE and friends: back off instead of spinning.
                    log::warn("accept", &[("err", json!(e.to_string()))]);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            _ = shutdown.cancelled() => break,
        };
        let _ = stream.set_nodelay(true);
        let svc = TowerToHyperService::new(tower::ServiceExt::map_request(
            app.clone(),
            move |mut r: HttpRequest<hyper::body::Incoming>| {
                r.extensions_mut().insert(axum::extract::ConnectInfo(peer));
                r
            },
        ));
        let conn = builder
            .serve_connection_with_upgrades(TokioIo::new(stream), svc)
            .into_owned();
        let conn = graceful.watch(conn);
        tokio::spawn(async move {
            let _ = conn.await;
        });
    }
    drop(listener);
    if tokio::time::timeout(grace, graceful.shutdown())
        .await
        .is_err()
    {
        log::warn(
            "shutdown",
            &[("err", json!("grace period expired with open connections"))],
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_limit_and_panic() {
        use tower::ServiceExt;
        let r = Router::new().route("/health", get(health)).route(
            "/boom",
            get(|| async {
                panic!("boom");
                #[allow(unreachable_code)]
                ""
            }),
        );
        let sem = Arc::new(Semaphore::new(1));
        let app = r
            .layer(middleware::from_fn_with_state(sem.clone(), limit_clients))
            .layer(tower_http::catch_panic::CatchPanicLayer::custom(on_panic));

        let req = |p: &str| Request::builder().uri(p).body(Body::empty()).unwrap();
        let resp = app.clone().oneshot(req("/health")).await.unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers()["cache-control"], "no-store");

        let resp = app.clone().oneshot(req("/boom")).await.unwrap();
        assert_eq!(resp.status(), 500);
        assert_eq!(resp.headers()["cache-control"], "no-store");

        let _held = sem.clone().try_acquire_owned().unwrap();
        let resp = app.oneshot(req("/health")).await.unwrap();
        assert_eq!(resp.status(), 503);
        assert_eq!(resp.headers()["retry-after"], "1");
    }

    #[test]
    fn addresses() {
        assert_eq!(listen_addr(":8080"), "[::]:8080");
        assert_eq!(listen_addr("127.0.0.1:9"), "127.0.0.1:9");
    }
}
