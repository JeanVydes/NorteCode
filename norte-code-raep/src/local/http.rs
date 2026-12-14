//! Deployment gate only. RAEP still authenticates and authorizes each request.
use axum::{
    Router,
    extract::{MatchedPath, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use std::{net::SocketAddr, sync::Arc};

use crate::HostConfig;
use tower_http::cors::{AllowOrigin, CorsLayer};

#[derive(Clone)]
struct Gate {
    address: SocketAddr,
    origins: Arc<[HeaderValue]>,
    websocket: bool,
}

pub(super) fn managed(
    app: Router,
    address: SocketAddr,
    config: &HostConfig,
) -> Result<Router, Box<dyn std::error::Error>> {
    let mut origins = Vec::new();
    for value in &config.allowed_origins {
        let uri: axum::http::Uri = value.parse()?;
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || uri.authority().is_none()
            || uri.path() != "/"
            || uri.query().is_some()
            || value.contains('@')
            || value.contains('*')
        {
            return Err("invalid allowed browser origin".into());
        }
        origins.push(HeaderValue::from_str(value)?);
    }
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins.clone()))
        .allow_methods([Method::GET, Method::POST, Method::DELETE])
        .allow_headers(tower_http::cors::Any);
    let policy = Gate {
        address,
        origins: origins.into(),
        websocket: true,
    };
    Ok(app
        .layer(cors)
        .layer(middleware::from_fn_with_state(policy, gate)))
}

#[cfg(test)]
pub(super) fn restrict(app: Router, address: SocketAddr) -> Router {
    let policy = Gate {
        address,
        origins: Arc::default(),
        websocket: false,
    };
    app.layer(middleware::from_fn_with_state(policy, gate))
}

impl Gate {
    fn host(&self, authority: &str) -> bool {
        if authority == self.address.to_string() {
            return true;
        }
        if !self.websocket {
            return false;
        }
        if self.address.ip().is_loopback()
            && authority == format!("localhost:{}", self.address.port())
        {
            return true;
        }
        // Wildcard listeners have no concrete address to compare to, but
        // still require a literal address and the exact bound port.
        self.address.ip().is_unspecified()
            && authority.parse::<SocketAddr>().is_ok_and(|addr| {
                addr.port() == self.address.port() && addr.is_ipv4() == self.address.is_ipv4()
            })
    }
}

async fn gate(State(policy): State<Gate>, request: Request, next: Next) -> Response {
    let websocket = request
        .extensions()
        .get::<MatchedPath>()
        .is_some_and(|p| p.as_str() == "/raep/v2/ws");
    if websocket && !policy.websocket {
        return StatusCode::NOT_FOUND.into_response();
    }
    let headers = request.headers();
    if request.uri().authority().is_some()
        || request.uri().scheme().is_some()
        || headers.get_all(header::ORIGIN).iter().count() > 1
        || headers
            .get(header::ORIGIN)
            .is_some_and(|v| !policy.origins.contains(v))
        || (!websocket && headers.contains_key(header::UPGRADE))
        || headers.get_all(header::HOST).iter().count() != 1
        || !headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|h| policy.host(h))
        || headers.get_all(header::AUTHORIZATION).iter().count() > 1
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}
