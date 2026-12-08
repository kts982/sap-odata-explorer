//! "Run as": a profile's system with another user's logon
//! (`config::run_as_connection`), over HTTP.
//!
//! Two properties matter. The requests carry the other user's credentials
//! and nothing of the profile's. And a refused logon is exactly one
//! request: SAP counts failed logons per user and locks the user after a
//! few (`login/fails_to_user_lock`), so the client must not try again on
//! its own. The desktop app discards the password on that error.

mod common;

use sap_odata_core::client::SapClient;
use sap_odata_core::config::{self, ConnectionProfile};
use sap_odata_core::error::ODataError;
use wiremock::matchers::{basic_auth, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SERVICE_PATH: &str = "/sap/opu/odata4/test/SrvD";
const TINY_V4: &str = include_str!("fixtures/v4/tiny.xml");

/// A Basic profile for the developer's own user, pointed at the mock.
fn developer_profile(server: &MockServer) -> ConnectionProfile {
    ConnectionProfile {
        base_url: server.uri(),
        client: "100".into(),
        language: "EN".into(),
        username: "DEVELOPER".into(),
        password: Some("dev-pw".into()),
        sso: false,
        browser_sso: false,
        insecure_tls: false,
        sso_delegate: false,
        aliases: Default::default(),
        environment: None,
        run_as_users: Vec::new(),
    }
}

#[tokio::test]
async fn requests_carry_the_other_users_logon_only() {
    let server = MockServer::start().await;
    // Only BIZ_USER's credentials are answered; anything else (the
    // profile's DEVELOPER / dev-pw included) falls through to a 404.
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .and(basic_auth("BIZ_USER", "biz-pw"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .and(basic_auth("BIZ_USER", "biz-pw"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Content-Type", "application/xml")
                .set_body_string(TINY_V4),
        )
        .expect(1)
        .mount(&server)
        .await;

    let connection = config::run_as_connection(&developer_profile(&server), "BIZ_USER", "biz-pw");
    let client = SapClient::new(connection).expect("client");
    client
        .fetch_metadata(SERVICE_PATH)
        .await
        .expect("metadata as the other user");
}

#[tokio::test]
async fn a_refused_logon_is_one_request_and_an_auth_failure() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(401).set_body_raw(
            r#"{"error":{"code":"00/000","message":{"lang":"en","value":"Logon failed"}}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let connection = config::run_as_connection(&developer_profile(&server), "BIZ_USER", "wrong");
    let client = SapClient::new(connection).expect("client");
    let err = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();

    // The desktop keys its "discard the password" rule on this variant.
    assert!(matches!(err, ODataError::AuthFailed(_)), "{err:?}");
    assert!(err.to_string().contains("Logon failed"), "{err}");

    let requests = server.received_requests().await.expect("request recording");
    assert_eq!(
        requests.len(),
        1,
        "a refused logon must not be retried: {:?}",
        requests.iter().map(|r| r.url.path()).collect::<Vec<_>>()
    );
}
