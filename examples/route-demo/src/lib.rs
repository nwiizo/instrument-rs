use axum::{Router, routing::get};

pub fn app() -> Router {
    Router::new().route("/ready", get(ready))
}

async fn ready() -> &'static str {
    status()
}

#[tracing::instrument(skip_all)]
fn status() -> &'static str {
    "ok"
}

#[cfg(test)]
mod tests {
    #[test]
    fn router_builds_and_status_is_available() {
        let _router = super::app();
        assert_eq!(super::status(), "ok");
    }
}
