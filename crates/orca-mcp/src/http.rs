//! Every HTTP client Orca builds starts here.
//!
//! reqwest is built with `rustls-no-provider`: TLS goes through rustls,
//! certificates are checked against the operating system's trust store
//! (`rustls-platform-verifier`), and the cryptography comes from the
//! provider the process installed. These builders install ring, once,
//! before the first client.
//!
//! A client can fail to build. On Linux the system's CA certificates are
//! read when a client is built, so a system that has none (a minimal
//! container image) cannot build one at all. That is an error, never a
//! panic: [`client`] and [`blocking_client`] return it, and [`build_error`]
//! words it for the callers that use the builders.

use std::sync::Once;

/// What the platform verifier says when it finds no CA certificate on the
/// system. The Linux integration test of this crate fails if a new version
/// of it says something else.
const NO_CA_CERTIFICATES: &str = "No CA certificates were loaded from the system";

/// A builder for an async client.
pub fn client_builder() -> reqwest::ClientBuilder {
    install_crypto_provider();
    reqwest::Client::builder()
}

/// A builder for a blocking client.
pub fn blocking_client_builder() -> reqwest::blocking::ClientBuilder {
    install_crypto_provider();
    reqwest::blocking::Client::builder()
}

/// An async client with reqwest's defaults, as `reqwest::Client::new()`
/// builds it, but an error where that panics. The error is worded by
/// [`build_error`].
pub fn client() -> Result<reqwest::Client, String> {
    client_builder()
        .build()
        .map_err(|error| build_error(&error))
}

/// A blocking client with reqwest's defaults, as
/// `reqwest::blocking::Client::new()` builds it, but an error where that
/// panics. The error is worded by [`build_error`].
pub fn blocking_client() -> Result<reqwest::blocking::Client, String> {
    blocking_client_builder()
        .build()
        .map_err(|error| build_error(&error))
}

/// The redirects a client may follow when its requests carry headers of
/// their own, such as the key an MCP server is configured with: only those
/// that stay on the origin (scheme, host and port) the request went to.
/// reqwest keeps such headers when a redirect leads to another host; it
/// removes only `Authorization` and cookies. Ten redirects at most, as
/// reqwest's default allows.
pub fn same_origin_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let same_origin = attempt
            .previous()
            .first()
            .is_some_and(|first| first.origin() == attempt.url().origin());
        if !same_origin {
            attempt.stop()
        } else if attempt.previous().len() > 10 {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}

/// [`client`] following only [`same_origin_redirects`].
pub fn same_origin_client() -> Result<reqwest::Client, String> {
    client_builder()
        .redirect(same_origin_redirects())
        .build()
        .map_err(|error| build_error(&error))
}

/// [`blocking_client`] following only [`same_origin_redirects`].
pub fn same_origin_blocking_client() -> Result<reqwest::blocking::Client, String> {
    blocking_client_builder()
        .redirect(same_origin_redirects())
        .build()
        .map_err(|error| build_error(&error))
}

/// Why a client could not be built, for a message to the user: reqwest's
/// error with each cause after it, so the reason survives ("builder error:
/// unexpected error: No CA certificates were loaded from the system"). On
/// Linux, when the reason is that the system has no CA certificates, it
/// adds what to install.
pub fn build_error(error: &reqwest::Error) -> String {
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(next) = cause {
        text.push_str(": ");
        text.push_str(&next.to_string());
        cause = next.source();
    }
    with_install_hint(text, cfg!(target_os = "linux"))
}

/// `text` with what to install when it says the system has no CA
/// certificates, on Linux. The package is named for Linux systems only: the
/// other platforms have a store of their own, which is never empty.
fn with_install_hint(mut text: String, linux: bool) -> String {
    if linux && text.contains(NO_CA_CERTIFICATES) {
        text.push_str("; install the ca-certificates package");
    }
    text
}

fn install_crypto_provider() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        // Another library may have installed a provider first; reqwest
        // then uses that one, which is as good.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpListener;

    /// Answers one request on `listener` with `response` and returns the
    /// request it read.
    fn answer_once(listener: TcpListener, response: String) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).expect("read the request");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&request).into_owned()
        })
    }

    fn redirect_to(location: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        )
    }

    /// An MCP server's configured headers, a key among them, never follow a
    /// redirect to another origin; a redirect on the same origin is
    /// followed as before.
    #[test]
    fn mcp_clients_follow_redirects_only_on_the_same_origin() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        elsewhere.set_nonblocking(true).unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", server.local_addr().unwrap());
        let served = answer_once(
            server,
            redirect_to(&format!(
                "http://{}/collect",
                elsewhere.local_addr().unwrap()
            )),
        );

        let response = same_origin_blocking_client()
            .unwrap()
            .get(format!("{origin}/mcp"))
            .header("x-api-key", "configured-key")
            .send()
            .expect("the redirect is answered, not followed");

        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        assert!(served.join().unwrap().contains("x-api-key: configured-key"));
        assert!(
            matches!(elsewhere.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock),
            "the other origin must not be contacted"
        );

        let same = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", same.local_addr().unwrap());
        let next = format!("{origin}/next");
        let served = std::thread::spawn(move || {
            let first = answer_once(same.try_clone().unwrap(), redirect_to(&next));
            first.join().unwrap();
            answer_once(
                same,
                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok".to_string(),
            )
            .join()
            .unwrap()
        });
        let response = same_origin_blocking_client()
            .unwrap()
            .get(format!("{origin}/mcp"))
            .send()
            .expect("followed");
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert!(served.join().unwrap().starts_with("GET /next "));
    }

    #[test]
    fn a_build_error_keeps_the_cause_reqwest_gives() {
        // No TLS version is both at least 1.3 and at most 1.2, on every
        // platform, so these builds fail without touching the system.
        let from_async = client_builder()
            .min_tls_version(reqwest::tls::Version::TLS_1_3)
            .max_tls_version(reqwest::tls::Version::TLS_1_2)
            .build()
            .expect_err("no TLS version satisfies both bounds");
        let from_blocking = blocking_client_builder()
            .min_tls_version(reqwest::tls::Version::TLS_1_3)
            .max_tls_version(reqwest::tls::Version::TLS_1_2)
            .build()
            .expect_err("no TLS version satisfies both bounds");

        for error in [from_async, from_blocking] {
            assert_eq!(
                build_error(&error),
                "builder error: empty supported tls versions"
            );
        }
    }

    #[test]
    fn the_install_hint_is_for_linux_and_for_a_system_without_ca_certificates() {
        let no_certificates =
            "builder error: unexpected error: No CA certificates were loaded from the system";

        assert_eq!(
            with_install_hint(no_certificates.to_string(), true),
            format!("{no_certificates}; install the ca-certificates package")
        );
        assert_eq!(
            with_install_hint(no_certificates.to_string(), false),
            no_certificates
        );
        assert_eq!(
            with_install_hint("builder error: invalid proxy".to_string(), true),
            "builder error: invalid proxy"
        );
    }
}
