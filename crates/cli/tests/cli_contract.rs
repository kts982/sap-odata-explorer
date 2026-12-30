//! Output-contract tests for the `sap-odata` binary.
//!
//! The CLI is consumed by scripts and AI agents (see
//! `skills/sap-odata-cli/SKILL.md`), so stdout/stderr separation, exit
//! codes and JSON shapes are a public contract. These tests execute the
//! compiled binary against an isolated config directory
//! (`SAP_ODATA_CONFIG_DIR`) and never touch the network or the OS keyring.
//! Where a test needs a server, it is a listener on the loopback address
//! inside the test process.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Environment variables that could leak the developer's real setup into
/// a test run.
const SCRUBBED_ENV: &[&str] = &[
    "SAP_BASE_URL",
    "SAP_CLIENT",
    "SAP_LANGUAGE",
    "SAP_USER",
    "SAP_PASSWORD",
    "RUST_LOG",
];

/// Minimal V4 EDMX that passes the offline import validation pipeline.
const MINIMAL_V4_EDMX: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx">
  <edmx:DataServices>
    <Schema Namespace="com.sap.gateway.srvd.zcontract_test.v0001" xmlns="http://docs.oasis-open.org/odata/ns/edm">
      <EntityType Name="ItemType">
        <Key><PropertyRef Name="ID"/></Key>
        <Property Name="ID" Type="Edm.String" Nullable="false"/>
      </EntityType>
      <EntityContainer Name="Container">
        <EntitySet Name="Item" EntityType="com.sap.gateway.srvd.zcontract_test.v0001.ItemType"/>
      </EntityContainer>
    </Schema>
  </edmx:DataServices>
</edmx:Edmx>
"#;

/// An isolated config directory, removed on drop.
struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "sap_odata_cli_contract_{label}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sap-odata"));
        for var in SCRUBBED_ENV {
            cmd.env_remove(var);
        }
        cmd.env("SAP_ODATA_CONFIG_DIR", &self.dir);
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd()
            .args(args)
            .output()
            .expect("failed to spawn sap-odata")
    }

    fn write_file(&self, name: &str, content: &str) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A local URL nothing listens on, so every request fails fast with
/// "connection refused" — exercises error paths without a SAP system.
fn closed_local_url() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

// ── stdout / stderr separation ──

#[test]
fn verbose_logs_never_reach_stdout() {
    let sb = Sandbox::new("verbose_stdout");
    let out = sb.run(&["-v", "--json", "offline", "list"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(&stdout(&out));
    assert!(
        parsed.is_ok(),
        "stdout must be pure JSON with -v, got:\n{}",
        stdout(&out)
    );
    assert!(
        stderr(&out).contains("DEBUG"),
        "debug logs belong on stderr"
    );
}

#[test]
fn services_fails_when_every_catalog_fails() {
    // Both catalogs unreachable must not look like "no services exist".
    let sb = Sandbox::new("services_fail");
    let url = closed_local_url();
    let out = sb.run(&[
        "--url",
        &url,
        "--user",
        "u",
        "--password",
        "p",
        "--json",
        "services",
    ]);
    assert!(!out.status.success(), "must exit non-zero");
    assert!(
        stdout(&out).trim().is_empty(),
        "no data on stdout, got:\n{}",
        stdout(&out)
    );
    assert!(
        stderr(&out).contains("could not fetch the service catalog"),
        "{}",
        stderr(&out)
    );
}

// ── --json on local (no-network) commands ──

/// Browser SSO profile: no keyring lookup happens for it, so listing it
/// never touches the developer's OS credential store.
const BROWSER_SSO_CONFIG: &str = r#"
[connections.DEV]
base_url = "https://dev.example.com:44301"
client = "100"
language = "DE"
browser_sso = true

[connections.DEV.aliases]
wo = "/sap/opu/odata/sap/ZWAREHOUSE_ORDER_SRV"
"#;

#[test]
fn profile_list_json_on_empty_config_is_an_empty_array() {
    let sb = Sandbox::new("profile_list_empty");
    let out = sb.run(&["--json", "profile", "list"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    assert_eq!(v, serde_json::json!([]));
}

#[test]
fn profile_list_json_shape() {
    let sb = Sandbox::new("profile_list_json");
    sb.write_file("connections.toml", BROWSER_SSO_CONFIG);
    let out = sb.run(&["--json", "profile", "list"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    let p = &v[0];
    assert_eq!(p["name"], "DEV");
    assert_eq!(p["base_url"], "https://dev.example.com:44301");
    assert_eq!(p["client"], "100");
    assert_eq!(p["language"], "DE");
    assert_eq!(p["auth"], "browser_sso");
    assert_eq!(p["password_source"], "browser_sso");
    assert_eq!(
        p["aliases"]["wo"],
        "/sap/opu/odata/sap/ZWAREHOUSE_ORDER_SRV"
    );
    assert!(p.get("password").is_none(), "never emit a password field");
}

#[test]
fn profile_where_json_reports_the_active_dir() {
    let sb = Sandbox::new("profile_where_json");
    sb.write_file("connections.toml", BROWSER_SSO_CONFIG);
    let out = sb.run(&["--json", "profile", "where"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    assert_eq!(v["portable"], false);
    assert_eq!(v["config_file_exists"], true);
    let reported = std::path::PathBuf::from(v["path"].as_str().unwrap());
    assert_eq!(reported, sb.path());
}

#[test]
fn alias_list_json_shape() {
    let sb = Sandbox::new("alias_list_json");
    sb.write_file("connections.toml", BROWSER_SSO_CONFIG);
    let out = sb.run(&["-p", "DEV", "--json", "alias", "list"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    assert_eq!(
        v,
        serde_json::json!([{ "name": "wo", "path": "/sap/opu/odata/sap/ZWAREHOUSE_ORDER_SRV" }])
    );
}

#[test]
fn missing_profile_fails_with_stderr_only() {
    let sb = Sandbox::new("missing_profile");
    let out = sb.run(&[
        "-p",
        "NOPE",
        "--json",
        "-s",
        "/sap/opu/odata/sap/X",
        "entities",
    ]);
    assert!(!out.status.success());
    assert!(stdout(&out).trim().is_empty(), "stdout: {}", stdout(&out));
    assert!(stderr(&out).contains("NOPE"), "{}", stderr(&out));
}

#[test]
fn global_profile_flag_on_offline_list_explains_the_clash() {
    let sb = Sandbox::new("offline_p_clash");
    sb.write_file("connections.toml", BROWSER_SSO_CONFIG);
    let edmx = sb.write_file("contract.edmx", MINIMAL_V4_EDMX);
    assert!(
        sb.run(&["offline", "import", edmx.to_str().unwrap()])
            .status
            .success()
    );

    let out = sb.run(&["-p", "DEV", "offline", "list"]);
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(
        err.contains("is a connected profile, not an offline bucket"),
        "{err}"
    );
    assert!(
        err.contains("Imported"),
        "should list available buckets: {err}"
    );
}

// ── help output ──

#[test]
fn help_never_prints_credential_env_values() {
    let sb = Sandbox::new("help_env");
    let out = sb
        .cmd()
        .env("SAP_USER", "canary-user-7f3a")
        .env("SAP_PASSWORD", "canary-secret-7f3a")
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success());
    let help = stdout(&out);
    // The variable names stay documented …
    assert!(
        help.contains("SAP_PASSWORD"),
        "help should name the env var"
    );
    assert!(help.contains("SAP_USER"), "help should name the env var");
    // … but their values never appear.
    assert!(
        !help.contains("canary-secret-7f3a"),
        "password leaked:\n{help}"
    );
    assert!(
        !help.contains("canary-user-7f3a"),
        "username leaked:\n{help}"
    );
}

// ── config isolation ──

#[test]
fn config_dir_env_override_isolates_the_offline_library() {
    let sb = Sandbox::new("config_env");
    let edmx = sb.write_file("contract.edmx", MINIMAL_V4_EDMX);

    let out = sb.run(&["--json", "offline", "import", edmx.to_str().unwrap()]);
    assert!(out.status.success(), "import failed: {}", stderr(&out));
    let imported: serde_json::Value =
        serde_json::from_str(&stdout(&out)).expect("import --json stdout must be JSON");
    assert_eq!(imported["offline_profile_name"], "Imported");
    let edmx_file = imported["edmx_file"].as_str().unwrap();
    assert!(
        sb.path().join("offline").join(edmx_file).is_file(),
        "EDMX must land under SAP_ODATA_CONFIG_DIR"
    );
    assert!(sb.path().join("connections.toml").is_file());

    let out = sb.run(&["--json", "offline", "list"]);
    assert!(out.status.success(), "list failed: {}", stderr(&out));
    let buckets: serde_json::Value =
        serde_json::from_str(&stdout(&out)).expect("list --json stdout must be JSON");
    assert_eq!(buckets.as_array().unwrap().len(), 1);
    assert_eq!(buckets[0]["name"], "Imported");
    assert_eq!(buckets[0]["service_count"], 1);
}

// ── build ──

/// `build` with a full service path sends no request at all, so a
/// closed local URL is enough.
fn build_url(sb: &Sandbox, service: &str, extra: &[&str]) -> String {
    let url = closed_local_url();
    let mut args = vec![
        "--url",
        &url,
        "--user",
        "u",
        "--password",
        "p",
        "-s",
        service,
        "build",
        "Items",
    ];
    args.extend_from_slice(extra);
    let out = sb.run(&args);
    assert!(out.status.success(), "{}", stderr(&out));
    stdout(&out).trim().to_string()
}

#[test]
fn build_count_uses_the_version_of_the_service_path() {
    let sb = Sandbox::new("build_count");
    let v4 = build_url(
        &sb,
        "/sap/opu/odata4/sap/zsrv/srvd/sap/zsrv/0001",
        &["--count"],
    );
    assert!(v4.contains("$count=true"), "{v4}");
    assert!(!v4.contains("inlinecount"), "{v4}");
    let v2 = build_url(&sb, "/sap/opu/odata/sap/ZSRV", &["--count"]);
    assert!(v2.contains("$inlinecount=allpages"), "{v2}");
}

#[test]
fn build_json_is_a_json_string() {
    let sb = Sandbox::new("build_json");
    let url = closed_local_url();
    let out = sb.run(&[
        "--url",
        &url,
        "--user",
        "u",
        "--password",
        "p",
        "--json",
        "-s",
        "/sap/opu/odata/sap/ZSRV",
        "build",
        "Items",
        "--top",
        "5",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    assert!(
        v.as_str()
            .unwrap()
            .starts_with("/sap/opu/odata/sap/ZSRV/Items?"),
        "{v}"
    );
}

// ── profile add re-runs (no keyring writes) ──
//
// Profile names are deliberately unusual: session / keyring cleanup is
// keyed by profile name in the real OS keyring, which a config-dir
// sandbox doesn't isolate. None of these cases writes a credential.

fn profile_json(sb: &Sandbox, name: &str) -> serde_json::Value {
    let out = sb.run(&["--json", "profile", "list"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let all: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    all.as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .cloned()
        .expect("profile listed")
}

#[test]
fn profile_add_rerun_keeps_browser_sso_mode() {
    let sb = Sandbox::new("rerun_browser");
    sb.write_file(
        "connections.toml",
        "[connections.ZZ_CONTRACT_BROWSER_7F3A]\nbase_url = \"https://old.example.com\"\nbrowser_sso = true\n",
    );
    let out = sb.run(&[
        "profile",
        "add",
        "ZZ_CONTRACT_BROWSER_7F3A",
        "--url",
        "https://new.example.com",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let p = profile_json(&sb, "ZZ_CONTRACT_BROWSER_7F3A");
    assert_eq!(p["auth"], "browser_sso", "{p}");
    assert_eq!(p["base_url"], "https://new.example.com");
}

#[test]
fn profile_add_blank_password_keeps_plaintext_password_and_insecure_tls() {
    let sb = Sandbox::new("rerun_plaintext");
    sb.write_file(
        "connections.toml",
        "[connections.ZZ_CONTRACT_PLAIN_7F3A]\nbase_url = \"https://dev.example.com\"\nusername = \"u\"\npassword = \"secret\"\ninsecure_tls = true\n",
    );
    let out = sb.run(&[
        "profile",
        "add",
        "ZZ_CONTRACT_PLAIN_7F3A",
        "--url",
        "https://dev.example.com",
        "--user",
        "u",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("Password unchanged"),
        "{}",
        stdout(&out)
    );
    let p = profile_json(&sb, "ZZ_CONTRACT_PLAIN_7F3A");
    assert_eq!(p["password_source"], "plaintext", "{p}");
    assert_eq!(p["insecure_tls"], true, "{p}");
}

#[test]
fn profile_add_without_password_does_not_claim_a_keyring_write() {
    let sb = Sandbox::new("add_no_password");
    let out = sb.run(&[
        "profile",
        "add",
        "ZZ_CONTRACT_NOPW_7F3A",
        "--url",
        "https://dev.example.com",
        "--user",
        "u",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(!text.contains("stored in OS keyring"), "{text}");
    assert!(text.contains("No password stored"), "{text}");
}

// ── environment labels (SSO profile: no keyring involvement) ──

#[test]
fn profile_env_is_set_kept_cleared_and_validated() {
    let sb = Sandbox::new("profile_env");
    let name = "ZZ_CONTRACT_ENV_7F3A";
    let add = |extra: &[&str]| {
        let mut args = vec![
            "profile",
            "add",
            name,
            "--url",
            "https://prd.example.com",
            "--sso",
        ];
        args.extend_from_slice(extra);
        sb.run(&args)
    };
    let env_of = || profile_json(&sb, name)["environment"].clone();

    assert!(add(&["--env", "prod"]).status.success());
    assert_eq!(env_of(), "PRD");
    // Re-run without --env keeps it.
    assert!(add(&[]).status.success());
    assert_eq!(env_of(), "PRD");

    // A PRD profile is noted on stderr (build sends no request).
    let out = sb.run(&[
        "-p",
        name,
        "-s",
        "/sap/opu/odata/sap/ZSRV",
        "build",
        "Items",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("production (PRD)"),
        "{}",
        stderr(&out)
    );
    assert!(!stdout(&out).contains("PRD"), "notice must stay off stdout");

    // Unknown value: rejected, nothing changed.
    let out = add(&["--env", "banana"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("unknown environment"),
        "{}",
        stderr(&out)
    );
    assert_eq!(env_of(), "PRD");

    assert!(add(&["--env", "none"]).status.success());
    assert_eq!(env_of(), serde_json::Value::Null);
}

// ── browsing an offline bucket (no network) ──

#[test]
fn metadata_commands_work_against_an_offline_bucket() {
    let sb = Sandbox::new("offline_browse");
    let edmx = sb.write_file("contract.edmx", MINIMAL_V4_EDMX);
    let out = sb.run(&["--json", "offline", "import", edmx.to_str().unwrap()]);
    assert!(out.status.success(), "{}", stderr(&out));
    let imported: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let id = imported["service_id"].as_str().unwrap().to_string();

    // services lists the bucket's cached services.
    let out = sb.run(&["-p", "Imported", "--json", "services"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let services: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let label = services[0]["label"].as_str().unwrap().to_string();

    // entities by id, describe by label.
    let out = sb.run(&["-p", "Imported", "-s", &id, "--json", "entities"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let sets: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(sets[0]["name"], "Item");

    let out = sb.run(&[
        "-p",
        "Imported",
        "-s",
        &label.to_lowercase(),
        "--json",
        "describe",
        "Item",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    let described: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(described["keys"][0], "ID", "{described}");

    // metadata prints the cached XML; lint evaluates it.
    let out = sb.run(&["-p", "Imported", "-s", &id, "metadata"]);
    assert!(stdout(&out).contains("zcontract_test"), "{}", stdout(&out));
    let out = sb.run(&["-p", "Imported", "-s", &id, "--json", "lint"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(serde_json::from_str::<serde_json::Value>(&stdout(&out)).is_ok());

    // Anything that would query SAP is refused, clearly.
    let out = sb.run(&["-p", "Imported", "-s", &id, "run", "Item"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("offline profile"), "{}", stderr(&out));

    // Unknown service: points at `offline list`.
    let out = sb.run(&["-p", "Imported", "-s", "nope", "entities"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("offline list"), "{}", stderr(&out));
}

// ── a refused logon: one command, one request ──
//
// SAP locks a user after a few refused password logons, so no command may
// spend two of them. The "SAP system" here is a listener inside the test
// process that records what it gets.

/// A local server that records the target (path and query) of every request.
struct CountingServer {
    url: String,
    targets: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl CountingServer {
    /// Refuses every logon with 401, as SAP does for a wrong password.
    fn refusing() -> Self {
        Self::start(|_| (401, String::new()))
    }

    /// Accepts every request with an empty 200.
    fn accepting() -> Self {
        Self::start(|_| (200, String::new()))
    }

    /// Serves a V4 service with the entity sets First, Second and Third
    /// below any path. The logon is refused from `Second` on if asked for.
    fn service(refuse_second: bool) -> Self {
        Self::start(move |target| {
            let path = target.split('?').next().unwrap_or(target);
            if path.ends_with("/$metadata") {
                (200, THREE_SETS_EDMX.to_string())
            } else if refuse_second && path.ends_with("/Second") {
                (401, String::new())
            } else {
                (200, r#"{"value":[{"ID":"1"}]}"#.to_string())
            }
        })
    }

    fn start(respond: impl Fn(&str) -> (u16, String) + Send + 'static) -> Self {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let targets = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let received = targets.clone();
        // Detached: it ends with the test process.
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                if head.is_empty() {
                    // A connection that sent nothing is not a logon attempt.
                    continue;
                }
                let head = String::from_utf8_lossy(&head);
                let target = head.split(' ').nth(1).unwrap_or("").to_string();
                let (status, body) = respond(&target);
                received.lock().unwrap().push(target);
                let challenge = if status == 401 {
                    "WWW-Authenticate: Basic realm=\"SAP NetWeaver\"\r\n"
                } else {
                    ""
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Status\r\n{challenge}\
                     Content-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { url, targets }
    }

    fn requests(&self) -> usize {
        self.targets.lock().unwrap().len()
    }

    /// The requests below `service`, relative to it.
    fn requests_below(&self, service: &str) -> Vec<String> {
        let targets = self.targets.lock().unwrap();
        targets
            .iter()
            .filter_map(|t| t.strip_prefix(service)?.strip_prefix('/'))
            .filter(|rest| !rest.is_empty() && !rest.starts_with('?'))
            .map(str::to_string)
            .collect()
    }
}

/// Run against the local server, never through a proxy from the environment.
fn run_direct(sb: &Sandbox, args: &[&str]) -> Output {
    sb.cmd()
        .env("NO_PROXY", "127.0.0.1")
        .args(args)
        .output()
        .expect("failed to spawn sap-odata")
}

const REFUSED_LOGON: &str = "authentication failed: server returned 401 Unauthorized";

#[test]
fn services_stops_after_one_refused_logon() {
    let sb = Sandbox::new("services_401");
    let server = CountingServer::refusing();
    let out = run_direct(
        &sb,
        &[
            "--url",
            &server.url,
            "--user",
            "u",
            "--password",
            "p",
            "--json",
            "services",
        ],
    );
    let err = stderr(&out);
    assert!(!out.status.success(), "must exit non-zero");
    assert!(stdout(&out).trim().is_empty(), "{}", stdout(&out));
    assert!(err.contains(REFUSED_LOGON), "{err}");
    // The V4 catalog was not asked with the same credentials.
    assert!(!err.contains("V4 catalog"), "{err}");
    assert_eq!(server.requests(), 1, "{err}");
}

#[test]
fn service_name_lookup_stops_after_one_refused_logon() {
    let sb = Sandbox::new("lookup_401");
    let server = CountingServer::refusing();
    let out = run_direct(
        &sb,
        &[
            "--url",
            &server.url,
            "--user",
            "u",
            "--password",
            "p",
            "-s",
            "ZCONTRACT_SRV",
            "entities",
        ],
    );
    let err = stderr(&out);
    assert!(!out.status.success(), "must exit non-zero");
    assert!(err.contains(REFUSED_LOGON), "{err}");
    // Reported as the refused logon it is: nothing was learned about the
    // service, and advice to try a full path would only repeat the logon.
    assert!(!err.contains("not found"), "{err}");
    assert!(!err.contains("Use a full path"), "{err}");
    assert_eq!(server.requests(), 1, "{err}");
}

// ── verify ──

const V4_SERVICE: &str = "/sap/opu/odata4/sap/zsrv/srvd/sap/zsrv/0001";

const THREE_SETS_EDMX: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<edmx:Edmx Version="4.0" xmlns:edmx="http://docs.oasis-open.org/odata/ns/edmx">
  <edmx:DataServices>
    <Schema Namespace="zsrv" xmlns="http://docs.oasis-open.org/odata/ns/edm">
      <EntityType Name="T">
        <Key><PropertyRef Name="ID"/></Key>
        <Property Name="ID" Type="Edm.String" Nullable="false"/>
      </EntityType>
      <EntityContainer Name="Container">
        <EntitySet Name="First" EntityType="zsrv.T"/>
        <EntitySet Name="Second" EntityType="zsrv.T"/>
        <EntitySet Name="Third" EntityType="zsrv.T"/>
      </EntityContainer>
    </Schema>
  </edmx:DataServices>
</edmx:Edmx>
"#;

/// Run a command on a service of the local server.
fn run_on(sb: &Sandbox, server: &CountingServer, service: &str, args: &[&str]) -> Output {
    let mut all = vec!["--url", &server.url, "--user", "u", "--password", "p"];
    all.extend_from_slice(&["-s", service]);
    all.extend_from_slice(args);
    run_direct(sb, &all)
}

/// `(set, status)` of every entry `verify --json` printed.
fn verify_statuses(out: &Output) -> Vec<(String, String)> {
    let entries: Vec<serde_json::Value> = serde_json::from_str(&stdout(out)).unwrap();
    let text = |e: &serde_json::Value, key: &str| e[key].as_str().unwrap().to_string();
    entries
        .iter()
        .map(|e| (text(e, "set"), text(e, "status")))
        .collect()
}

fn statuses(expected: [&str; 3]) -> Vec<(String, String)> {
    ["First", "Second", "Third"]
        .iter()
        .zip(expected)
        .map(|(set, status)| (set.to_string(), status.to_string()))
        .collect()
}

#[test]
fn verify_probes_every_set() {
    let sb = Sandbox::new("verify_ok");
    let server = CountingServer::service(false);
    let out = run_on(&sb, &server, V4_SERVICE, &["verify", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(verify_statuses(&out), statuses(["ok", "ok", "ok"]));
}

#[test]
fn verify_stops_after_a_refused_logon() {
    let sb = Sandbox::new("verify_401");
    let server = CountingServer::service(true);
    let out = run_on(&sb, &server, V4_SERVICE, &["verify", "--json"]);
    assert!(!out.status.success(), "must exit non-zero");
    assert_eq!(
        verify_statuses(&out),
        statuses(["ok", "fail", "not_probed"])
    );
    assert!(
        stderr(&out).contains("refused the logon"),
        "{}",
        stderr(&out)
    );
    let requests = server.requests_below(V4_SERVICE);
    assert!(
        !requests.iter().any(|r| r.starts_with("Third")),
        "{requests:?}"
    );
}

#[test]
fn verify_quick_does_not_claim_the_sets_work() {
    let sb = Sandbox::new("verify_quick");
    let server = CountingServer::service(true);
    let out = run_on(&sb, &server, V4_SERVICE, &["verify", "--quick", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(verify_statuses(&out), statuses(["not_probed"; 3]));
    let requests = server.requests_below(V4_SERVICE);
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].starts_with("$metadata"), "{requests:?}");

    let out = run_on(&sb, &server, V4_SERVICE, &["verify", "--quick"]);
    assert!(
        stderr(&out).contains("0 OK · 0 FAIL · 3 not probed (0 sets probed)"),
        "{}",
        stderr(&out)
    );
}

// ── run ──

#[test]
fn run_reads_metadata_only_when_the_syntax_depends_on_it() {
    let sb = Sandbox::new("run_metadata");
    let requests = |service: &str, extra: &[&str]| {
        let server = CountingServer::service(false);
        let mut args = vec!["--json", "run", "First", "--top", "0"];
        args.extend_from_slice(extra);
        let out = run_on(&sb, &server, service, &args);
        assert!(out.status.success(), "{}", stderr(&out));
        server.requests_below(service)
    };

    let plain = requests(V4_SERVICE, &[]);
    assert_eq!(plain.len(), 1, "{plain:?}");
    assert!(plain[0].contains("top=0"), "{plain:?}");

    // The count is spelled per version, which SAP's service paths tell.
    let v4 = requests(V4_SERVICE, &["--count"]);
    assert_eq!(v4.len(), 1, "{v4:?}");
    assert!(v4[0].contains("count=true"), "{v4:?}");
    let v2 = requests("/sap/opu/odata/sap/ZSRV", &["--count"]);
    assert_eq!(v2.len(), 1, "{v2:?}");
    assert!(v2[0].contains("inlinecount=allpages"), "{v2:?}");

    // Any other path: $metadata decides.
    let other = requests("/sap/zcustom/service", &["--count"]);
    assert_eq!(other.len(), 2, "{other:?}");
    assert!(other[0].starts_with("$metadata"), "{other:?}");
    assert!(other[1].contains("count=true"), "{other:?}");
}

// ── a profile without a saved password ──
//
// `profile add` without `--password` says "pass --password, or set
// SAP_PASSWORD when running commands". A given password must then be all
// that is needed: the saved one is not looked up (so these cases do not
// reach the OS keyring either).

const NO_PASSWORD_PROFILE: &str = "ZZ_CONTRACT_NOPW_5D21";

fn write_profile_without_password(sb: &Sandbox, base_url: &str) {
    sb.write_file(
        "connections.toml",
        &format!(
            "[connections.{NO_PASSWORD_PROFILE}]\n\
             base_url = \"{base_url}\"\n\
             client = \"100\"\n\
             language = \"EN\"\n\
             username = \"DEVELOPER\"\n"
        ),
    );
}

#[test]
fn profile_without_saved_password_works_with_sap_password() {
    let sb = Sandbox::new("nopw_env");
    let server = CountingServer::refusing();
    write_profile_without_password(&sb, &server.url);
    let out = sb
        .cmd()
        .env("NO_PROXY", "127.0.0.1")
        .env("SAP_PASSWORD", "from-env")
        .args(["-p", NO_PASSWORD_PROFILE, "services"])
        .output()
        .expect("failed to spawn sap-odata");
    let err = stderr(&out);
    // The logon was sent (and refused by the test server): the missing
    // saved password did not stop the command first.
    assert!(!err.contains("no password found for profile"), "{err}");
    assert!(err.contains(REFUSED_LOGON), "{err}");
    assert_eq!(server.requests(), 1, "{err}");
}

#[test]
fn profile_without_saved_password_works_with_password_flag_and_other_user() {
    let sb = Sandbox::new("nopw_flag");
    let server = CountingServer::refusing();
    write_profile_without_password(&sb, &server.url);
    let out = run_direct(
        &sb,
        &[
            "-p",
            NO_PASSWORD_PROFILE,
            "--user",
            "BIZ_USER",
            "--password",
            "from-flag",
            "services",
        ],
    );
    let err = stderr(&out);
    assert!(!err.contains("no password found for profile"), "{err}");
    assert!(err.contains(REFUSED_LOGON), "{err}");
    assert_eq!(server.requests(), 1, "{err}");
}

#[test]
fn other_user_without_password_sends_nothing() {
    let sb = Sandbox::new("nopw_other_user");
    let server = CountingServer::refusing();
    write_profile_without_password(&sb, &server.url);
    let out = run_direct(
        &sb,
        &["-p", NO_PASSWORD_PROFILE, "--user", "BIZ_USER", "services"],
    );
    let err = stderr(&out);
    assert!(!out.status.success(), "must exit non-zero");
    assert!(err.contains("no password for user 'BIZ_USER'"), "{err}");
    assert_eq!(server.requests(), 0, "{err}");
}

/// `profile test` takes the global flags and env vars like every other
/// command, so a profile without a stored password can be tested.
#[test]
fn profile_test_uses_a_given_password() {
    let sb = Sandbox::new("nopw_profile_test");
    let server = CountingServer::accepting();
    write_profile_without_password(&sb, &server.url);

    let out = sb
        .cmd()
        .env("NO_PROXY", "127.0.0.1")
        .env("SAP_PASSWORD", "from-env")
        .args(["profile", "test", NO_PASSWORD_PROFILE])
        .output()
        .expect("failed to spawn sap-odata");
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("as DEVELOPER"), "{text}");
    assert!(text.contains("Connection successful"), "{text}");
    assert_eq!(server.requests(), 1, "{}", stderr(&out));

    // The flag works too, and `--user` tests that user's logon.
    let out = run_direct(
        &sb,
        &[
            "--user",
            "BIZ_USER",
            "--password",
            "from-flag",
            "profile",
            "test",
            NO_PASSWORD_PROFILE,
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("as BIZ_USER"), "{}", stdout(&out));
    assert_eq!(server.requests(), 2, "{}", stderr(&out));
}

#[test]
fn profile_test_reports_a_refused_logon_after_one_request() {
    let sb = Sandbox::new("profile_test_401");
    let server = CountingServer::refusing();
    write_profile_without_password(&sb, &server.url);
    let out = run_direct(
        &sb,
        &[
            "--password",
            "from-flag",
            "profile",
            "test",
            NO_PASSWORD_PROFILE,
        ],
    );
    let err = stderr(&out);
    assert!(!out.status.success(), "must exit non-zero");
    assert!(err.contains(REFUSED_LOGON), "{err}");
    assert!(!stdout(&out).contains("Connection successful"), "{err}");
    assert_eq!(server.requests(), 1, "{err}");

    // Another user without a password is refused before anything is sent.
    let out = run_direct(
        &sb,
        &["--user", "BIZ_USER", "profile", "test", NO_PASSWORD_PROFILE],
    );
    assert!(!out.status.success(), "must exit non-zero");
    assert!(
        stderr(&out).contains("no password for user 'BIZ_USER'"),
        "{}",
        stderr(&out)
    );
    assert_eq!(server.requests(), 1, "nothing more was sent");
}
