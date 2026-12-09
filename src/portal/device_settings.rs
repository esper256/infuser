//! Library-origin page that holds one game's device settings in localStorage.
//! The player embeds it. Values never reach the server.
//!
//! `session_auth` only gates `/api/*` on this host, so this page and its
//! scripts load with no Library session. Guests, Join friend, and visits can
//! embed them. The page has no server data.
use super::*;

pub(super) async fn page(State(p): State<Platform>, h: HeaderMap) -> Answer {
    p.main_host(&h)?;
    let policy = format!(
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'none'; frame-ancestors https://*.{}; base-uri 'none'",
        p.domain()
    );
    Ok((
        [
            ("Content-Security-Policy", policy.as_str()),
            ("Cross-Origin-Embedder-Policy", "require-corp"),
            ("Cross-Origin-Resource-Policy", "same-site"),
            ("Referrer-Policy", "no-referrer"),
            ("Cache-Control", "no-store"),
        ],
        Html(include_str!("../../web/device-settings.html")),
    )
        .into_response())
}
