//! Edge cases: SAP error envelopes, invalid XML, unusual key shapes,
//! function imports.
//!
//! Each scenario inlines a small XML/JSON fixture rather than spinning up
//! a dedicated file under `fixtures/` — these payloads are small and the
//! parser-shape under test is the focus, not the realism of the metadata.

mod common;

use sap_odata_core::error::ODataError;
use sap_odata_core::query::ODataQuery;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SERVICE_PATH: &str = "/sap/opu/odata/test";

// ── responses without a body ──────────────────────────────────────────────

#[tokio::test]
async fn a_navigation_that_leads_nowhere_is_null() {
    // SAP answers 204 for a to-one navigation without a target entity.
    // An empty 200 is no OData answer and stays an error.
    let server = MockServer::start().await;
    for (segment, status) in [("Orders('1')/Customer", 204), ("Orders('2')/Customer", 200)] {
        Mock::given(method("GET"))
            .and(path(format!("{SERVICE_PATH}/{segment}")))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let customer_of = |key: &str| ODataQuery::new("Orders").key(key).navigate("Customer");
    let none = client.query_json(SERVICE_PATH, &customer_of("'1'")).await;
    assert_eq!(none.expect("204 is an answer"), serde_json::Value::Null);
    let blank = client.query_json(SERVICE_PATH, &customer_of("'2'")).await;
    assert!(blank.is_err(), "got {blank:?}");
}

// ── SAP error envelopes ───────────────────────────────────────────────────

#[tokio::test]
async fn extracts_message_from_v2_json_error_envelope() {
    // OData V2 error JSON shape: { "error": { "message": { "value": "..." } } }
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(500).set_body_raw(
            r#"{"error":{"code":"BACKEND_ERROR","message":{"lang":"en","value":"Service implementation raised exception"}}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client
        .fetch_metadata(SERVICE_PATH)
        .await
        .expect_err("500 should fail");
    match err {
        ODataError::ResponseParse(msg) => {
            assert!(
                msg.contains("Service implementation raised exception"),
                "expected SAP error to be surfaced, got: {msg}"
            );
        }
        other => panic!("expected ResponseParse, got {other:?}"),
    }
}

#[tokio::test]
async fn extracts_message_from_v4_json_error_envelope() {
    // OData V4 shape: `message` is a plain string, not `{ value }`. Body
    // modelled on a real SAP RAP response to a bad $filter.
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(400).set_body_raw(
            r#"{"error":{"code":"/IWCOR/CX_OD_EXPR_PARSER_ERROR/0123456789ABCDEF0123456789ABCDEF","message":"Invalid token 'NoSuchProperty' at position '1'","@SAP__common.ExceptionCategory":"Client_Error","innererror":{"ErrorDetails":{"@SAP__common.Application":{"ServiceRepository":"SRVD"}}}}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client
        .fetch_metadata(SERVICE_PATH)
        .await
        .expect_err("400 should fail");
    let msg = err.to_string();
    assert!(
        msg.contains("Invalid token 'NoSuchProperty' at position '1'"),
        "expected V4 SAP message to be surfaced, got: {msg}"
    );
    assert!(
        !msg.contains("parse error"),
        "an HTTP 400 is not a parse error: {msg}"
    );
}

#[tokio::test]
async fn extracts_message_from_v4_error_details_when_top_level_is_empty() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(400).set_body_raw(
            r#"{"error":{"code":"X/1","message":"","details":[{"code":"X/2","message":"Plant 1000 is locked"}]}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client
        .fetch_metadata(SERVICE_PATH)
        .await
        .expect_err("400 should fail");
    assert!(
        err.to_string().contains("Plant 1000 is locked"),
        "got: {err}"
    );
}

#[tokio::test]
async fn extracts_message_from_xml_error_envelope() {
    // Some V2 services emit XML errors:
    // <error><code>...</code><message xml:lang="en">...</message></error>
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(500).set_body_raw(
            r#"<?xml version="1.0"?>
<error xmlns="http://schemas.microsoft.com/ado/2007/08/dataservices/metadata">
  <code>SY/530</code>
  <message xml:lang="en">Resource not found for the segment 'foo'</message>
</error>"#,
            "application/xml",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client
        .fetch_metadata(SERVICE_PATH)
        .await
        .expect_err("500 with XML error should fail");
    match err {
        ODataError::ResponseParse(msg) => {
            assert!(
                msg.contains("Resource not found for the segment 'foo'"),
                "expected XML <message> to be extracted, got: {msg}"
            );
        }
        other => panic!("expected ResponseParse, got {other:?}"),
    }
}

#[tokio::test]
async fn http_404_surfaces_as_service_not_found() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client
        .fetch_metadata(SERVICE_PATH)
        .await
        .expect_err("404 should fail");
    assert!(
        matches!(err, ODataError::ServiceNotFound(_)),
        "expected ServiceNotFound, got {err:?}"
    );
}

#[tokio::test]
async fn read_by_unknown_key_reports_saps_message_not_a_missing_service() {
    // SAP Gateway's 404 for a key no entity has. The service answered, so
    // the error must carry SAP's message and no guess about the path.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/Currencies('ZZZ')")))
        .respond_with(ResponseTemplate::new(404).set_body_raw(
            r#"{"error":{"code":"/IWBEP/CM_MGW_RT/020","message":{"lang":"en","value":"Resource not found for segment 'CurrencyType'"}}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let query = sap_odata_core::query::ODataQuery::new("Currencies").key("'ZZZ'");
    let err = client.query_json(SERVICE_PATH, &query).await.unwrap_err();
    assert!(
        !matches!(err, ODataError::ServiceNotFound(_)),
        "the service was found: {err:?}"
    );
    let msg = err.to_string();
    assert!(msg.starts_with("server returned 404 Not Found"), "{msg}");
    assert!(
        msg.contains("SAP error: Resource not found for segment 'CurrencyType'"),
        "{msg}"
    );
    assert!(!msg.contains("may be wrong"), "{msg}");
}

// ── Malformed metadata ────────────────────────────────────────────────────

#[tokio::test]
async fn invalid_xml_in_metadata_surfaces_as_metadata_parse_error() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            // Unclosed tag → not valid XML
            "<edmx:Edmx xmlns:edmx=\"http://docs.oasis-open.org/odata/ns/edmx\" Version=\"4.0\"><broken",
            "application/xml",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client
        .fetch_metadata(SERVICE_PATH)
        .await
        .expect_err("invalid XML should fail");
    assert!(
        matches!(err, ODataError::MetadataParse(_)),
        "expected MetadataParse, got {err:?}"
    );
}

// ── Unusual key shapes ────────────────────────────────────────────────────

const COMPOSITE_KEY_V4: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<edmx:Edmx xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx" Version="4.0">
  <edmx:DataServices>
    <Schema xmlns="http://docs.oasis-open.org/odata/ns/edm" Namespace="CompositeKey">
      <EntityType Name="OrderLine">
        <Key>
          <PropertyRef Name="OrderID"/>
          <PropertyRef Name="LineNumber"/>
        </Key>
        <Property Name="OrderID" Type="Edm.String" Nullable="false"/>
        <Property Name="LineNumber" Type="Edm.Int32" Nullable="false"/>
        <Property Name="Material" Type="Edm.String"/>
      </EntityType>
      <EntityContainer Name="C">
        <EntitySet Name="OrderLines" EntityType="CompositeKey.OrderLine"/>
      </EntityContainer>
    </Schema>
  </edmx:DataServices>
</edmx:Edmx>"#;

#[tokio::test]
async fn parses_composite_key_in_source_order() {
    let meta = common::fetch_parsed_metadata(SERVICE_PATH, COMPOSITE_KEY_V4).await;
    let line = meta
        .entity_types
        .iter()
        .find(|e| e.name == "OrderLine")
        .expect("OrderLine entity type");
    assert_eq!(
        line.keys,
        vec!["OrderID", "LineNumber"],
        "composite key must preserve source order"
    );
}

const KEYLESS_V4: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<edmx:Edmx xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx" Version="4.0">
  <edmx:DataServices>
    <Schema xmlns="http://docs.oasis-open.org/odata/ns/edm" Namespace="Keyless">
      <!-- Function-result entity type — V4 allows entity types without
           a <Key> when used only as the return type of a function. The
           parser must not crash. -->
      <EntityType Name="Summary">
        <Property Name="TotalCount" Type="Edm.Int64"/>
        <Property Name="GeneratedAt" Type="Edm.DateTimeOffset"/>
      </EntityType>
      <EntityContainer Name="C"/>
    </Schema>
  </edmx:DataServices>
</edmx:Edmx>"#;

#[tokio::test]
async fn parses_entity_type_without_keys_without_panicking() {
    let meta = common::fetch_parsed_metadata(SERVICE_PATH, KEYLESS_V4).await;
    let summary = meta
        .entity_types
        .iter()
        .find(|e| e.name == "Summary")
        .expect("Summary entity type");
    assert!(
        summary.keys.is_empty(),
        "keyless EntityType must yield empty keys, got {:?}",
        summary.keys
    );
    assert_eq!(summary.properties.len(), 2);
}

// ── Function imports ──────────────────────────────────────────────────────

const V2_FUNCTION_IMPORT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<edmx:Edmx Version="1.0" xmlns:edmx="http://schemas.microsoft.com/ado/2007/06/edmx">
  <edmx:DataServices m:DataServiceVersion="2.0"
                     xmlns:m="http://schemas.microsoft.com/ado/2007/08/dataservices/metadata">
    <Schema Namespace="ZF" xmlns="http://schemas.microsoft.com/ado/2008/09/edm"
            xmlns:sap="http://www.sap.com/Protocols/SAPData">
      <EntityType Name="Order">
        <Key><PropertyRef Name="ID"/></Key>
        <Property Name="ID" Type="Edm.String" Nullable="false"/>
      </EntityType>
      <EntityContainer Name="C" m:IsDefaultEntityContainer="true">
        <EntitySet Name="OrderSet" EntityType="ZF.Order"/>
        <FunctionImport Name="GetTopOrders" m:HttpMethod="GET" ReturnType="Collection(ZF.Order)">
          <Parameter Name="TopN" Type="Edm.Int32" Mode="In"/>
          <Parameter Name="MinAmount" Type="Edm.Decimal" Mode="In" Nullable="true"/>
        </FunctionImport>
      </EntityContainer>
    </Schema>
  </edmx:DataServices>
</edmx:Edmx>"#;

#[tokio::test]
async fn parses_v2_function_import_with_parameters() {
    let meta = common::fetch_parsed_metadata(SERVICE_PATH, V2_FUNCTION_IMPORT).await;
    assert_eq!(meta.function_imports.len(), 1);
    let fi = &meta.function_imports[0];
    assert_eq!(fi.name, "GetTopOrders");
    assert_eq!(fi.http_method, "GET");
    assert_eq!(fi.return_type.as_deref(), Some("Collection(ZF.Order)"));
    assert_eq!(fi.parameters.len(), 2);
    assert_eq!(fi.parameters[0].name, "TopN");
    assert_eq!(fi.parameters[1].name, "MinAmount");
}

// ── Timeouts and transport errors ─────────────────────────────────────────

#[tokio::test]
async fn hung_server_hits_the_read_timeout_with_a_clear_message() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(5)))
        .mount(&server)
        .await;

    let client = sap_odata_core::client::SapClient::with_read_timeout(
        common::basic_connection(&server),
        Some(std::time::Duration::from_millis(200)),
    )
    .unwrap();
    let started = std::time::Instant::now();
    let err = client
        .fetch_metadata(SERVICE_PATH)
        .await
        .expect_err("a server that never answers must time out");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(4),
        "read timeout did not fire: {:?}",
        started.elapsed()
    );
    let msg = err.to_string();
    assert!(
        msg.contains("no response from the server in time"),
        "got: {msg}"
    );
    assert!(msg.contains("SAP_ODATA_READ_TIMEOUT_SECS"), "got: {msg}");
}

#[tokio::test]
async fn transport_errors_include_the_root_cause() {
    // Bind and drop a listener so nothing accepts on that port.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let conn = sap_odata_core::auth::SapConnection {
        base_url: format!("http://127.0.0.1:{port}"),
        client: "100".to_string(),
        language: "EN".to_string(),
        auth: sap_odata_core::auth::AuthConfig::Basic {
            username: "u".to_string(),
            password: "p".to_string(),
        },
        insecure_tls: false,
        sso_delegate: false,
    };
    let client = sap_odata_core::client::SapClient::new(conn).unwrap();
    let err = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();
    let msg = err.to_string();
    // reqwest alone stops at "error sending request for url (…)"; the
    // OS-level reason must follow it.
    let tail = msg.split("): ").nth(1).unwrap_or("");
    assert!(!tail.trim().is_empty(), "missing root cause: {msg}");
}

#[tokio::test]
async fn gateway_403_no_service_found_is_reported_as_service_not_found() {
    // SAP Gateway answers an unregistered service path with 403 — not an
    // auth problem, so it must not get the "check password / SU53" hint.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(403).set_body_raw(
            r#"{"error":{"code":"/IWFND/MED/170","message":{"lang":"en","value":"No service found for namespace '', name 'ZSAMPLE_ORDERS_SRV', version '0001'"}}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();
    assert!(matches!(err, ODataError::ServiceNotFound(_)), "got {err:?}");
    let msg = err.to_string();
    assert!(msg.contains("No service found for namespace"), "{msg}");
    assert!(msg.contains("not an authorization problem"), "{msg}");
    assert!(
        !msg.contains("SU53"),
        "must not blame authorizations: {msg}"
    );
}

#[tokio::test]
async fn gateway_403_no_service_found_on_the_session_request() {
    // Same SAP answer, but already on the session-establishing GET of the
    // service root (the usual case for a mistyped path).
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(403).set_body_raw(
            r#"{"error":{"code":"/IWFND/MED/170","message":{"lang":"en","value":"No service found for namespace '', name 'X', version '0001'"}}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();
    assert!(matches!(err, ODataError::ServiceNotFound(_)), "got {err:?}");
}

// ── 403 is not "authentication failed" ────────────────────────────────────

#[tokio::test]
async fn forbidden_with_sap_message_is_not_reported_as_an_auth_failure() {
    // A RAP service's answer to a direct read of a navigation-only entity
    // set — observed with a SAP_ALL user, so the 403 is about the access
    // path, not the user's roles.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(403).set_body_raw(
            r#"{"error":{"code":"SADL_GW/012","message":"The entity I_DRAFTADMINISTRATIVEDATA can only be accessed by navigation or expand","@SAP__common.ExceptionCategory":"Authorization_Error"}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();
    assert!(
        !matches!(err, ODataError::AuthFailed(_)),
        "403 with a SAP message must not read as a failed logon: {err:?}"
    );
    let msg = err.to_string();
    assert!(msg.starts_with("server returned 403 Forbidden"), "{msg}");
    assert!(
        msg.contains("can only be accessed by navigation or expand"),
        "{msg}"
    );
    assert!(msg.contains("not an authorization problem"), "{msg}");
    assert!(!msg.contains("SU53"), "{msg}");
    assert!(!msg.contains("authentication failed"), "{msg}");
}

#[tokio::test]
async fn forbidden_on_the_session_request_keeps_sap_message() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(403).set_body_raw(
            r#"{"error":{"code":"ZCM_ORDERS/042","message":{"lang":"en","value":"Some reason"}}}"#,
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();
    assert!(!matches!(err, ODataError::AuthFailed(_)), "{err:?}");
    let msg = err.to_string();
    assert!(msg.contains("SAP error: Some reason"), "{msg}");
    assert!(!msg.contains("SU53") && !msg.contains("password"), "{msg}");
}

#[tokio::test]
async fn unauthorized_is_still_an_auth_failure() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();
    assert!(matches!(err, ODataError::AuthFailed(_)), "{err:?}");
    assert!(err.to_string().contains("password"), "{err}");
}

#[tokio::test]
async fn browser_sso_login_page_on_403_is_an_auth_failure() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_raw("<html><body>Sign in</body></html>", "text/html"),
        )
        .mount(&server)
        .await;

    let client = common::browser_client(&server);
    let err = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();
    assert!(matches!(err, ODataError::AuthFailed(_)), "{err:?}");
    assert!(err.to_string().contains("signout"), "{err}");
}

// ── trace redaction of cookie-jar cookies ─────────────────────────────────

#[tokio::test]
async fn trace_scrubs_jar_cookies_and_shows_their_names() {
    // The SAP logon ticket arrives via Set-Cookie and reqwest re-sends it
    // from its jar. A body that echoes the bare value must not leak it
    // into the trace, and the trace should show the cookie went out.
    const TICKET: &str = "AjQxMDMBABhLAFQAUwBJAE8AIAAgACAAIAAgACAAIAACAAYwADAAMQADABA";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(SERVICE_PATH))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("set-cookie", format!("MYSAPSSO2={TICKET}; Path=/").as_str()),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{SERVICE_PATH}/$metadata")))
        .respond_with(ResponseTemplate::new(400).set_body_raw(
            format!(r#"{{"error":{{"code":"ZX/001","message":{{"value":"echo {TICKET}"}}}}}}"#),
            "application/json",
        ))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let _ = client.fetch_metadata(SERVICE_PATH).await.unwrap_err();
    let trace = client.diagnostics_snapshot();
    let metadata_call = trace
        .iter()
        .find(|e| e.url.contains("$metadata"))
        .expect("metadata request traced");

    let preview = metadata_call.response_body_preview.as_deref().unwrap_or("");
    assert!(preview.contains("echo <redacted>"), "{preview}");
    assert!(
        !preview.contains(TICKET),
        "ticket leaked into the trace: {preview}"
    );

    let cookie_row = metadata_call
        .request_headers
        .iter()
        .find(|h| h.name == "cookie")
        .expect("jar cookie shown in the trace");
    assert!(
        cookie_row.value.contains("MYSAPSSO2"),
        "{}",
        cookie_row.value
    );
    assert!(!cookie_row.value.contains(TICKET), "{}", cookie_row.value);
}
