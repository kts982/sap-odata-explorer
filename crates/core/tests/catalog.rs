//! Catalog resolution against mocked SAP Gateway catalogs: resolving a
//! service by technical name through the V2 and V4 catalogs.

mod common;

use sap_odata_core::catalog::{fetch_service_catalog, resolve_service_by_name};
use sap_odata_core::error::ODataError;
use wiremock::matchers::{any, method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

const V2_CATALOG: &str = "/sap/opu/odata/IWFND/CATALOGSERVICE;v=2";
const V4_CATALOG: &str = "/sap/opu/odata4/iwfnd/config/default/iwfnd/catalog/0002";
const ORDERS_PATH: &str = "/sap/opu/odata4/zns/ui_orders_o4/srvd/zns/ui_orders_o4/0001";

async fn mount_json(server: &MockServer, at: String, body: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

/// Session probes for both catalogs plus an empty V2 service list.
async fn mount_catalog_roots(server: &MockServer) {
    for root in [V2_CATALOG, V4_CATALOG] {
        Mock::given(method("GET"))
            .and(path(root))
            .respond_with(ResponseTemplate::new(200))
            .mount(server)
            .await;
    }
    mount_json(
        server,
        format!("{V2_CATALOG}/ServiceCollection"),
        serde_json::json!({ "d": { "results": [] } }),
    )
    .await;
}

#[tokio::test]
async fn resolves_namespaced_v4_group_from_the_expanded_catalog() {
    let server = MockServer::start().await;
    mount_catalog_roots(&server).await;
    mount_json(
        &server,
        format!("{V4_CATALOG}/ServiceGroups"),
        serde_json::json!({ "value": [{
            "GroupId": "/ZNS/UI_ORDERS_O4",
            "Description": "Orders",
            "DefaultSystem": { "Services": [{ "ServiceUrl": format!("{ORDERS_PATH}/") }] }
        }]}),
    )
    .await;

    let client = common::basic_client(&server);
    let resolved = resolve_service_by_name(&client, "/zns/ui_orders_o4")
        .await
        .expect("namespaced V4 group must resolve");
    assert_eq!(resolved, ORDERS_PATH);
}

#[tokio::test]
async fn per_group_lookup_percent_encodes_the_namespaced_key() {
    // Catalog entry without an expanded ServiceUrl forces the per-group
    // request. Before the fix it sent `ServiceGroups('/ZNS/…')` raw, which
    // SAP rejected with 400.
    let server = MockServer::start().await;
    mount_catalog_roots(&server).await;
    mount_json(
        &server,
        format!("{V4_CATALOG}/ServiceGroups"),
        serde_json::json!({ "value": [{
            "GroupId": "/ZNS/UI_ORDERS_O4",
            "Description": "Orders",
            "DefaultSystem": { "Services": [] }
        }]}),
    )
    .await;
    mount_json(
        &server,
        format!("{V4_CATALOG}/ServiceGroups('%2FZNS%2FUI_ORDERS_O4')/DefaultSystem/Services"),
        serde_json::json!({ "value": [{ "ServiceUrl": ORDERS_PATH }] }),
    )
    .await;

    let client = common::basic_client(&server);
    let resolved = resolve_service_by_name(&client, "/ZNS/UI_ORDERS_O4")
        .await
        .expect("encoded per-group lookup must resolve");
    assert_eq!(resolved, ORDERS_PATH);
}

#[tokio::test]
async fn failed_group_lookup_is_reported_not_swallowed() {
    let server = MockServer::start().await;
    mount_catalog_roots(&server).await;
    mount_json(
        &server,
        format!("{V4_CATALOG}/ServiceGroups"),
        serde_json::json!({ "value": [{
            "GroupId": "ZGROUP",
            "Description": "x",
            "DefaultSystem": { "Services": [] }
        }]}),
    )
    .await;
    // No mock for the per-group request → wiremock answers 404.

    let client = common::basic_client(&server);
    let err = resolve_service_by_name(&client, "ZGROUP")
        .await
        .expect_err("no URL anywhere must fail");
    let msg = err.to_string();
    assert!(
        msg.contains("V4 group 'ZGROUP'"),
        "lookup failure must be named: {msg}"
    );
}

#[tokio::test]
async fn catalog_listing_survives_multibyte_text() {
    // Localized descriptions with multi-byte characters around the
    // debug-log truncation point must not panic the listing.
    let server = MockServer::start().await;
    for root in [V2_CATALOG, V4_CATALOG] {
        Mock::given(method("GET"))
            .and(path(root))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
    }
    let long_title = format!("{}ß Lagerverwaltung", "a".repeat(450));
    mount_json(
        &server,
        format!("{V2_CATALOG}/ServiceCollection"),
        serde_json::json!({ "d": { "results": [{
            "Title": long_title,
            "TechnicalServiceName": "ZLAGER_SRV",
            "TechnicalServiceVersion": "1",
            "Description": "Übersicht",
            "ServiceUrl": "/sap/opu/odata/sap/ZLAGER_SRV"
        }]}}),
    )
    .await;

    let client = common::basic_client(&server);
    let result = fetch_service_catalog(&client).await.unwrap();
    assert_eq!(result.entries.len(), 1);
    assert_eq!(result.entries[0].description, "Übersicht");
}

#[tokio::test]
async fn v2_catalog_reads_numeric_service_version() {
    // `TechnicalServiceVersion` is Edm.Int16, so SAP Gateway sends it as
    // a JSON number. A string is accepted too.
    let server = MockServer::start().await;
    for root in [V2_CATALOG, V4_CATALOG] {
        Mock::given(method("GET"))
            .and(path(root))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
    }
    mount_json(
        &server,
        format!("{V2_CATALOG}/ServiceCollection"),
        serde_json::json!({ "d": { "results": [
            {
                "Title": "ZORDERS_SRV",
                "TechnicalServiceName": "ZORDERS_SRV",
                "TechnicalServiceVersion": 2,
                "Description": "Orders",
                "ServiceUrl": "/sap/opu/odata/sap/ZORDERS_SRV;v=2"
            },
            {
                "Title": "ZLAGER_SRV",
                "TechnicalServiceName": "ZLAGER_SRV",
                "TechnicalServiceVersion": "1",
                "Description": "Lager",
                "ServiceUrl": "/sap/opu/odata/sap/ZLAGER_SRV"
            }
        ]}}),
    )
    .await;

    let client = common::basic_client(&server);
    let result = fetch_service_catalog(&client).await.unwrap();
    let version_of = |name: &str| {
        result
            .entries
            .iter()
            .find(|e| e.technical_name == name)
            .map(|e| e.version.as_str())
    };
    assert_eq!(version_of("ZORDERS_SRV"), Some("2"));
    assert_eq!(version_of("ZLAGER_SRV"), Some("1"));
}

// ── refused logon ──
//
// SAP counts every refused password logon and locks the user after a few
// (`login/fails_to_user_lock`). The second catalog would be asked with the
// same credentials, so a lookup stops at the first refusal: one command,
// one refused logon.

/// Every request is answered 401, as SAP does for a wrong password.
async fn mount_refused_logon(server: &MockServer) {
    Mock::given(any())
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("WWW-Authenticate", r#"Basic realm="SAP NetWeaver""#),
        )
        .mount(server)
        .await;
}

/// The V2 catalog fails for a reason that is not a refused logon (here
/// every request to it is answered 403), so the V4 catalog is still worth
/// asking.
async fn mount_forbidden_v2_catalog(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path_regex("^/sap/opu/odata/IWFND/CATALOGSERVICE;v=2"))
        .respond_with(ResponseTemplate::new(403))
        .mount(server)
        .await;
}

async fn requested_paths(server: &MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .expect("request recording is on by default")
        .iter()
        .map(|r| r.url.path().to_string())
        .collect()
}

#[tokio::test]
async fn refused_logon_stops_the_catalog_listing_after_one_request() {
    let server = MockServer::start().await;
    mount_refused_logon(&server).await;

    let client = common::basic_client(&server);
    let err = fetch_service_catalog(&client)
        .await
        .err()
        .expect("a refused logon is an error, not an empty catalog with warnings");
    assert!(matches!(err, ODataError::AuthFailed(_)), "{err:?}");
    assert_eq!(requested_paths(&server).await, [V2_CATALOG]);
}

#[tokio::test]
async fn refused_logon_stops_the_name_lookup_after_one_request() {
    let server = MockServer::start().await;
    mount_refused_logon(&server).await;

    let client = common::basic_client(&server);
    let err = resolve_service_by_name(&client, "ZORDERS_SRV")
        .await
        .expect_err("the name cannot be looked up");
    // Not "service not found": nothing was learned about the service.
    assert!(matches!(err, ODataError::AuthFailed(_)), "{err:?}");
    assert_eq!(requested_paths(&server).await, [V2_CATALOG]);
}

#[tokio::test]
async fn v2_catalog_failure_that_is_no_refused_logon_still_asks_v4() {
    let server = MockServer::start().await;
    mount_forbidden_v2_catalog(&server).await;
    Mock::given(method("GET"))
        .and(path(V4_CATALOG))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    mount_json(
        &server,
        format!("{V4_CATALOG}/ServiceGroups"),
        serde_json::json!({ "value": [{
            "GroupId": "/ZNS/UI_ORDERS_O4",
            "Description": "Orders",
            "DefaultSystem": { "Services": [{ "ServiceUrl": format!("{ORDERS_PATH}/") }] }
        }]}),
    )
    .await;

    let client = common::basic_client(&server);
    let resolved = resolve_service_by_name(&client, "/zns/ui_orders_o4")
        .await
        .expect("the V4 catalog must still be asked");
    assert_eq!(resolved, ORDERS_PATH);

    let listing = fetch_service_catalog(&client)
        .await
        .expect("a partial listing, not an error");
    assert_eq!(listing.entries.len(), 1, "{:?}", listing.warnings);
    assert_eq!(listing.warnings.len(), 1, "{:?}", listing.warnings);
    assert!(
        listing.warnings[0].starts_with("V2 catalog: server returned 403"),
        "{:?}",
        listing.warnings
    );
}

#[tokio::test]
async fn refused_logon_on_the_v4_catalog_is_not_a_missing_service() {
    let server = MockServer::start().await;
    mount_forbidden_v2_catalog(&server).await;
    Mock::given(method("GET"))
        .and(path(V4_CATALOG))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;

    let client = common::basic_client(&server);
    let err = resolve_service_by_name(&client, "ZORDERS_SRV")
        .await
        .expect_err("the name cannot be looked up");
    assert!(matches!(err, ODataError::AuthFailed(_)), "{err:?}");
    assert_eq!(requested_paths(&server).await, [V2_CATALOG, V4_CATALOG]);
}
