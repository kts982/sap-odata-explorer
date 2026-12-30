#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use sap_odata_core::{
    auth::{AuthConfig, SapConnection},
    catalog,
    client::SapClient,
    config,
    diagnostics::HttpTraceEntry,
    error::ODataError,
    lint::{self, LintFinding},
    metadata::{
        self, AnnotationSummary, Criticality, FieldControl, HeaderInfo, LineItemField,
        RawAnnotation, SelectionVariant, SortOrder, TextArrangement, ValueList,
    },
    offline::{self, SaveOptions, SaveOutcome, auto_offline_profile_name, current_iso8601},
    query::ODataQuery,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{
    Manager, Url, WebviewUrl, WindowEvent,
    webview::{Cookie, WebviewWindowBuilder},
};

// ── Types for frontend communication ──

#[derive(Serialize)]
struct ProfileInfo {
    name: String,
    /// `"connected"` (live SAP profile) or `"offline"` (offline-mode
    /// EDMX bucket). The frontend's profile picker uses this to render
    /// the `OFFLINE` badge and to disable execute buttons when the
    /// active profile is offline. Backward-compatible: existing JS
    /// that doesn't read `kind` still sees normal profile entries.
    kind: String,
    base_url: String,
    client: String,
    language: String,
    username: String,
    password_source: String,
    auth_mode: String,
    sso_delegate: bool,
    aliases: Vec<AliasInfo>,
    /// Offline-profile attribution: which connected SAP system the
    /// bucket was originally captured from. `None` for connected
    /// profiles and for the catch-all `Imported` bucket.
    #[serde(skip_serializing_if = "Option::is_none")]
    source_profile: Option<String>,
    /// Landscape tier (`DEV` / `QAS` / `PRD`) of a connected profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    environment: Option<String>,
    /// UTC ISO-8601 timestamp when the offline bucket was created.
    /// `None` for connected profiles.
    #[serde(skip_serializing_if = "Option::is_none")]
    created_at: Option<String>,
}

#[derive(Serialize)]
struct AliasInfo {
    name: String,
    path: String,
}

#[derive(Serialize)]
struct ServiceInfo {
    technical_name: String,
    title: String,
    description: String,
    service_url: String,
    version: String,
}

#[derive(Serialize)]
struct EntitySetInfo {
    name: String,
    entity_type: String,
    keys: Vec<String>,
}

/// Shape returned by `get_entities`. Bundles the entity-set list with the
/// service-wide annotation summary so the frontend can render the footer
/// badge without a second metadata fetch.
#[derive(Serialize)]
struct EntityListResponse {
    entity_sets: Vec<EntitySetInfo>,
    annotation_summary: AnnotationSummary,
    /// "V2" or "V4", from the parsed `$metadata`. The frontend needs it to
    /// format filter literals, and a pasted service path has no catalog
    /// entry to take it from.
    odata_version: &'static str,
}

#[derive(Serialize)]
struct EntityTypeInfo {
    name: String,
    keys: Vec<String>,
    properties: Vec<PropertyInfo>,
    nav_properties: Vec<NavPropertyInfo>,
    header_info: Option<HeaderInfo>,
    selection_fields: Vec<String>,
    line_item: Vec<LineItemField>,
    request_at_least: Vec<String>,
    sort_order: Vec<SortOrder>,
    selection_variants: Vec<SelectionVariant>,
    searchable: Option<bool>,
    countable: Option<bool>,
    top_supported: Option<bool>,
    skip_supported: Option<bool>,
    expandable: Option<bool>,
    non_expandable_properties: Vec<String>,
    semantic_keys: Vec<String>,
    fiori_readiness: Vec<LintFinding>,
}

#[derive(Serialize)]
struct PropertyInfo {
    name: String,
    edm_type: String,
    nullable: bool,
    max_length: Option<u32>,
    label: Option<String>,
    is_key: bool,
    text_path: Option<String>,
    unit_path: Option<String>,
    iso_currency_path: Option<String>,
    filterable: Option<bool>,
    sortable: Option<bool>,
    creatable: Option<bool>,
    updatable: Option<bool>,
    required_in_filter: Option<bool>,
    criticality: Option<Criticality>,
    value_list: Option<ValueList>,
    value_list_variants: Vec<ValueList>,
    value_list_references: Vec<String>,
    value_list_fixed: bool,
    text_arrangement: Option<TextArrangement>,
    field_control: Option<FieldControl>,
    hidden: bool,
    hidden_filter: bool,
    display_format: Option<String>,
    sap_value_list: Option<String>,
    semantic_object: Option<String>,
    masked: bool,
}

#[derive(Serialize)]
struct NavPropertyInfo {
    name: String,
    target_type: String,
    multiplicity: String,
}

#[derive(Deserialize)]
struct QueryParams {
    entity_set: String,
    select: Option<String>,
    filter: Option<String>,
    expand: Option<String>,
    orderby: Option<String>,
    top: Option<u32>,
    skip: Option<u32>,
    key: Option<String>,
    count: Option<bool>,
    search: Option<String>,
    /// Continuation token from a server-driven next link (`$skiptoken`).
    skiptoken: Option<String>,
    /// Navigation property to follow from the keyed entity
    /// (`Set(key)/Navigation`); only used together with `key`.
    navigation: Option<String>,
}

#[derive(Clone)]
struct BrowserSession {
    request_url: String,
    cookies: Vec<String>,
}

#[derive(Default)]
struct AppState {
    browser_sessions: Mutex<HashMap<String, BrowserSession>>,
    run_as_passwords: RunAsPasswords,
}

/// "Run as" passwords typed in this session, by profile and upper-case
/// user name. They stay on this side of the IPC boundary: the webview
/// sends a password once (`set_run_as_user`) and from then on only names
/// the user, so no tab state, history entry or DOM snapshot ever holds one.
#[derive(Default)]
struct RunAsPasswords(Mutex<HashMap<(String, String), String>>);

impl RunAsPasswords {
    fn key(profile_name: &str, user: &str) -> (String, String) {
        (
            profile_name.to_string(),
            config::normalize_run_as_user(user),
        )
    }

    fn get(&self, profile_name: &str, user: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .get(&Self::key(profile_name, user))
            .cloned()
    }

    fn set(&self, profile_name: &str, user: &str, password: &str) {
        self.0
            .lock()
            .unwrap()
            .insert(Self::key(profile_name, user), password.to_string());
    }

    fn forget(&self, profile_name: &str, user: &str) {
        self.0
            .lock()
            .unwrap()
            .remove(&Self::key(profile_name, user));
    }

    /// A removed or re-saved profile: its system may be another one now.
    fn forget_profile(&self, profile_name: &str) {
        self.0
            .lock()
            .unwrap()
            .retain(|(profile, _), _| profile != profile_name);
    }

    /// Users of this profile with a password typed this session, sorted.
    fn users(&self, profile_name: &str) -> Vec<String> {
        let mut users: Vec<String> = self
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|(profile, _)| profile == profile_name)
            .map(|(_, user)| user.clone())
            .collect();
        users.sort();
        users
    }
}

/// Successful command result bundled with the HTTP trace captured while it ran.
#[derive(Serialize)]
struct CommandOk<T: Serialize> {
    data: T,
    trace: Vec<HttpTraceEntry>,
}

/// Error result that still carries the trace — failures are exactly when the
/// inspector matters most.
#[derive(Serialize)]
struct CommandError {
    message: String,
    trace: Vec<HttpTraceEntry>,
}

impl CommandError {
    fn msg(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            trace: Vec::new(),
        }
    }

    fn with_client(client: &SapClient, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            trace: client.diagnostics_snapshot(),
        }
    }
}

type CmdResult<T> = std::result::Result<CommandOk<T>, CommandError>;

fn auth_mode_for_profile(profile: &config::ConnectionProfile) -> &'static str {
    if profile.browser_sso {
        "browser"
    } else if profile.sso {
        "sso"
    } else {
        "basic"
    }
}

fn browser_session_key(base_url: &str, client: &str, language: &str) -> String {
    format!(
        "{}|{}|{}",
        base_url.trim_end_matches('/').to_lowercase(),
        client.trim(),
        language.trim().to_uppercase()
    )
}

fn browser_probe_path() -> &'static str {
    "/sap/opu/odata/IWFND/CATALOGSERVICE;v=2"
}

fn build_browser_probe_url(base_url: &str, client: &str, language: &str) -> String {
    let base = base_url.trim_end_matches('/');
    format!(
        "{base}{}?sap-client={}&sap-language={}",
        browser_probe_path(),
        client,
        language
    )
}

// IMF-fixdate (RFC 7231) — the only `Expires=` format the `cookie` crate parser
// reliably round-trips. `time::Rfc2822` emits "+0000" which the parser rejects.
const IMF_FIXDATE: &[time::format_description::FormatItem<'_>] = time::macros::format_description!(
    "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT"
);

/// Probe URLs for well-known federated-SSO IdPs. Used during sign-out so we
/// don't leave Azure AD / Okta / Auth0 / SAP IAS session cookies behind that
/// would silently re-authenticate the user on the next sign-in.
///
/// This is only a *seed* list — the sign-out flow also walks the entire cookie
/// store and deletes any cookie whose domain matches `session::is_idp_host`,
/// which catches tenant-specific subdomains these fixed URLs would miss.
const IDP_PROBE_URLS: &[&str] = &[
    "https://login.microsoftonline.com/",
    "https://login.microsoft.com/",
    "https://login.windows.net/",
    "https://login.okta.com/",
    "https://login.auth0.com/",
    "https://accounts.sap.com/", // SAP IAS
];

fn is_browser_auth_complete(url: &Url, expected: &Url) -> bool {
    url.scheme() == expected.scheme()
        && url.host_str() == expected.host_str()
        && url.port_or_known_default() == expected.port_or_known_default()
        && url.path().starts_with(expected.path())
}

fn serialize_webview_cookie(cookie: &Cookie<'_>) -> String {
    let mut value = format!("{}={}", cookie.name(), cookie.value());
    if let Some(domain) = cookie.domain() {
        value.push_str(&format!("; Domain={domain}"));
    }
    if let Some(path) = cookie.path() {
        value.push_str(&format!("; Path={path}"));
    }
    // Preserve expiry — otherwise reqwest treats cookies as session-only and
    // client-side expiration is effectively disabled. Must use IMF-fixdate with
    // literal "GMT": the `cookie` crate's parser rejects RFC 2822 "+0000".
    if let Some(expires) = cookie.expires_datetime() {
        let expires_utc = expires.to_offset(time::UtcOffset::UTC);
        if let Ok(formatted) = expires_utc.format(&IMF_FIXDATE) {
            value.push_str(&format!("; Expires={formatted}"));
        }
    }
    if let Some(max_age) = cookie.max_age() {
        value.push_str(&format!("; Max-Age={}", max_age.whole_seconds()));
    }
    if let Some(same_site) = cookie.same_site() {
        value.push_str(&format!("; SameSite={same_site}"));
    }
    if cookie.secure().unwrap_or(false) {
        value.push_str("; Secure");
    }
    if cookie.http_only().unwrap_or(false) {
        value.push_str("; HttpOnly");
    }
    value
}

// ── Helper: create SapClient from profile name ──

fn client_from_profile(profile_name: &str, state: &AppState) -> Result<SapClient, String> {
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    let profile = cfg
        .connections
        .get(profile_name)
        .ok_or_else(|| format!("Profile '{}' not found", profile_name))?;
    let connection = config::resolve_connection(profile_name, profile)
        .map_err(|e| format!("Connection error: {e}"))?;
    let client = SapClient::new(connection.clone()).map_err(|e| format!("Client error: {e}"))?;

    if matches!(connection.auth, AuthConfig::Browser) {
        let key = browser_session_key(
            &connection.base_url,
            &connection.client,
            &connection.language,
        );
        if let Some(session) = state.browser_sessions.lock().unwrap().get(&key).cloned() {
            client
                .import_cookie_strings(&session.request_url, &session.cookies)
                .map_err(|e| format!("Cookie import error: {e}"))?;
        }
    }

    Ok(client)
}

// ── "Run as": data requests as another user of the profile's system ──

/// Prefix of the error a "Run as" request returns when the user's password
/// is not available (not typed this session, no saved copy). The frontend
/// asks for it instead of showing a plain error.
const RUN_AS_PASSWORD_NEEDED: &str = "RUN_AS_PASSWORD_NEEDED: ";
/// Prefix of the error for a refused logon (HTTP 401) of a "Run as" user.
const RUN_AS_LOGON_REFUSED: &str = "RUN_AS_LOGON_REFUSED: ";

#[derive(Serialize)]
struct RunAsUser {
    username: String,
    /// The password is saved in the OS keyring and survives a restart.
    remembered: bool,
}

#[derive(Serialize)]
struct RunAsOutcome {
    username: String,
    remembered: bool,
    /// The user is set for this session, but saving (or un-saving) the
    /// password did not work.
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

fn connected_profile<'a>(
    cfg: &'a config::ConfigFile,
    profile_name: &str,
) -> Result<&'a config::ConnectionProfile, String> {
    cfg.connections
        .get(profile_name)
        .ok_or_else(|| format!("Profile '{profile_name}' not found"))
}

/// Whether `user` (normalized) is on the profile's remembered list.
fn is_remembered_run_as_user(profile: &config::ConnectionProfile, user: &str) -> bool {
    profile
        .run_as_users
        .iter()
        .any(|listed| config::normalize_run_as_user(listed) == user)
}

/// Held while [`save_run_as_membership`] reads, changes and writes the list.
/// The two requests of a comparison can be refused at the same moment, and
/// the second write would put the user back that the first one took off.
static RUN_AS_LIST: Mutex<()> = Mutex::new(());

/// Put `user` (normalized) on the profile's remembered "Run as" list, or
/// take it off, and write the config. No write when nothing changes.
fn save_run_as_membership(profile_name: &str, user: &str, remembered: bool) -> Result<(), String> {
    let _list = RUN_AS_LIST.lock().unwrap_or_else(|e| e.into_inner());
    let (mut cfg, config_dir) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    let profile = cfg
        .connections
        .get_mut(profile_name)
        .ok_or_else(|| format!("Profile '{profile_name}' not found"))?;
    if is_remembered_run_as_user(profile, user) == remembered {
        return Ok(());
    }
    if remembered {
        profile.run_as_users.push(user.to_string());
        profile.run_as_users.sort();
    } else {
        profile
            .run_as_users
            .retain(|listed| config::normalize_run_as_user(listed) != user);
    }
    config::save_connections(&cfg, &config_dir.path)
        .map(|_| ())
        .map_err(|e| format!("Save error: {e}"))
}

/// Delete a remembered "Run as" user's saved password and list row. The
/// keyring entry goes first: a list row without a password only asks for
/// it again, a password without its list row would never be cleaned up.
fn forget_saved_run_as_password(profile_name: &str, user: &str) -> Result<(), String> {
    config::delete_password_from_keyring(profile_name, user).map_err(|e| e.to_string())?;
    save_run_as_membership(profile_name, user, false)
}

/// The password already held for a "Run as" user: this session's, or the
/// saved one of a remembered user. The error says what is missing.
fn held_run_as_password(
    state: &AppState,
    profile_name: &str,
    profile: &config::ConnectionProfile,
    user: &str,
) -> Result<String, String> {
    if let Some(password) = state.run_as_passwords.get(profile_name, user) {
        return Ok(password);
    }
    if !is_remembered_run_as_user(profile, user) {
        return Err(format!("Enter the password for {user}."));
    }
    match config::try_get_password_from_keyring(profile_name, user) {
        Ok(Some(password)) => Ok(password),
        Ok(None) => Err(format!(
            "The saved password for {user} is no longer in the OS keyring. Enter it again."
        )),
        Err(e) => Err(format!(
            "The saved password for {user} could not be read from the OS keyring: {e}"
        )),
    }
}

/// Client for a data request, as the profile's user or as `run_as`. The
/// returned name is set only for a real override (not for None, a blank
/// name or the profile's own user); the caller needs it for
/// [`run_as_logon_refused`].
fn client_for_data_request(
    profile_name: &str,
    run_as: Option<&str>,
    state: &AppState,
) -> Result<(SapClient, Option<String>), String> {
    let Some(user) = run_as
        .map(config::normalize_run_as_user)
        .filter(|user| !user.is_empty())
    else {
        return client_from_profile(profile_name, state).map(|client| (client, None));
    };
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    let profile = connected_profile(&cfg, profile_name)?;
    if config::is_profile_user(profile, &user) {
        return client_from_profile(profile_name, state).map(|client| (client, None));
    }

    let password = held_run_as_password(state, profile_name, profile, &user)
        .map_err(|needed| format!("{RUN_AS_PASSWORD_NEEDED}{needed}"))?;

    let connection = config::run_as_connection(profile, &user, &password);
    let client = SapClient::new(connection).map_err(|e| format!("Client error: {e}"))?;
    Ok((client, Some(user)))
}

/// SAP refused the logon of a "Run as" user (HTTP 401). Forget the
/// password that was sent, in this session and in the keyring, and return
/// the message for the user.
///
/// SAP counts failed logons and locks a user after a few
/// (`login/fails_to_user_lock`). A password kept after a 401 would be sent
/// again on every Run, page turn and value-help fetch, so one wrong or
/// expired password must stay one failed logon.
fn run_as_logon_refused(
    state: &AppState,
    profile_name: &str,
    user: &str,
    error: &ODataError,
) -> String {
    state.run_as_passwords.forget(profile_name, user);
    let remembered = config::load_config()
        .ok()
        .and_then(|(cfg, _)| {
            cfg.connections
                .get(profile_name)
                .map(|profile| is_remembered_run_as_user(profile, user))
        })
        .unwrap_or(false);
    let saved_copy = if remembered {
        Some(forget_saved_run_as_password(profile_name, user))
    } else {
        None
    };
    run_as_refused_message(user, &error.to_string(), saved_copy)
}

/// `saved_copy`: None when no password was saved for the user, otherwise
/// how deleting the saved one went.
fn run_as_refused_message(
    user: &str,
    error: &str,
    saved_copy: Option<Result<(), String>>,
) -> String {
    // The error's own hint is about the profile's password; this request
    // did not use it.
    let detail = sap_odata_core::client::strip_hint(error);
    let dropped = match saved_copy {
        None => format!("The password for {user} was discarded"),
        Some(Ok(())) => format!(
            "The password for {user} was discarded, and its saved copy deleted from the OS keyring,"
        ),
        Some(Err(e)) => format!(
            "The password for {user} was discarded for this session (its saved copy could not be deleted from the OS keyring: {e}; use \"forget\" in the Run as dialog)"
        ),
    };
    format!(
        "{RUN_AS_LOGON_REFUSED}SAP refused the logon as {user}.\n{detail}\n  {dropped} so that it is not sent again: repeated failed logons lock a user. Check the password and the client, and that the user is not locked, then enter the password again."
    )
}

/// The users "Run as" offers for a profile besides its own: the remembered
/// ones (password in the OS keyring), then those typed in this session.
#[tauri::command]
fn list_run_as_users(
    state: tauri::State<'_, AppState>,
    profile_name: String,
) -> Result<Vec<RunAsUser>, String> {
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    let profile = connected_profile(&cfg, &profile_name)?;
    let mut remembered: Vec<String> = profile
        .run_as_users
        .iter()
        .map(|user| config::normalize_run_as_user(user))
        .filter(|user| !user.is_empty() && !config::is_profile_user(profile, user))
        .collect();
    remembered.sort();
    remembered.dedup();
    let session_only: Vec<String> = state
        .run_as_passwords
        .users(&profile_name)
        .into_iter()
        .filter(|user| !remembered.contains(user) && !config::is_profile_user(profile, user))
        .collect();
    Ok(remembered
        .into_iter()
        .map(|username| RunAsUser {
            username,
            remembered: true,
        })
        .chain(session_only.into_iter().map(|username| RunAsUser {
            username,
            remembered: false,
        }))
        .collect())
}

/// Take a "Run as" user's password for this session and, when `remember`
/// is set, save it in the OS keyring. `remember = false` for a user that
/// was remembered deletes the saved copy: the checkbox is the truth. An
/// empty `password` keeps the one already held and changes only that.
/// Nothing is sent to SAP here; the next data request is the logon.
#[tauri::command]
fn set_run_as_user(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    username: String,
    password: String,
    remember: bool,
) -> Result<RunAsOutcome, String> {
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    let profile = connected_profile(&cfg, &profile_name)?;
    let user = config::normalize_run_as_user(&username);
    if user.is_empty() {
        return Err("Enter a user name.".to_string());
    }
    if config::is_profile_user(profile, &user) {
        return Err(format!(
            "{user} is this profile's own user — pick it from the list instead."
        ));
    }
    // No password typed: the user is already known, and only whether its
    // password is remembered changes.
    let password = if password.is_empty() {
        held_run_as_password(&state, &profile_name, profile, &user)?
    } else {
        password
    };

    state.run_as_passwords.set(&profile_name, &user, &password);

    let was_remembered = is_remembered_run_as_user(profile, &user);
    let mut remembered = was_remembered;
    let mut warning = None;
    if remember {
        match config::set_password_in_keyring(&profile_name, &user, &password) {
            Ok(()) => match save_run_as_membership(&profile_name, &user, true) {
                Ok(()) => remembered = true,
                Err(e) => {
                    // Without its list row a profile removal would not
                    // find this keyring entry: take it back out.
                    let _ = config::delete_password_from_keyring(&profile_name, &user);
                    warning = Some(format!(
                        "{user} is set for this session, but could not be remembered: {e}"
                    ));
                }
            },
            Err(e) => {
                warning = Some(format!(
                    "{user} is set for this session, but the password could not be saved in the OS keyring: {e}"
                ));
            }
        }
    } else if was_remembered {
        match forget_saved_run_as_password(&profile_name, &user) {
            Ok(()) => remembered = false,
            Err(e) => {
                warning = Some(format!(
                    "{user} is set for this session, but the saved password could not be deleted: {e}"
                ));
            }
        }
    }

    Ok(RunAsOutcome {
        username: user,
        remembered,
        warning,
    })
}

/// Drop a "Run as" user: the session password and, if remembered, the
/// saved one with its list row.
#[tauri::command]
fn forget_run_as_user(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    username: String,
) -> Result<String, String> {
    let user = config::normalize_run_as_user(&username);
    state.run_as_passwords.forget(&profile_name, &user);
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    let profile = connected_profile(&cfg, &profile_name)?;
    // The profile's own password has the same keyring key shape; it is
    // never deleted from here.
    if config::is_profile_user(profile, &user) {
        return Err(format!(
            "{user} is this profile's own user; its password belongs to the profile."
        ));
    }
    if is_remembered_run_as_user(profile, &user) {
        forget_saved_run_as_password(&profile_name, &user)
            .map_err(|e| format!("Could not forget {user}: {e}"))?;
    }
    Ok(format!("Forgot {user}"))
}

/// Dispatch a `(profile_name, service_identifier)` pair to the right
/// metadata source — live HTTP for connected profiles, on-disk EDMX
/// read for offline profiles — and return parsed `ServiceMetadata`
/// plus a captured HTTP trace.
///
/// The trace is always returned (empty `Vec` for the offline branch)
/// so callers can keep wrapping the response in `CommandOk { data,
/// trace }` without conditional logic. Offline reads have no HTTP
/// exchanges to report; the inspector panel sees an empty trace and
/// can render a "no live activity — offline source" placeholder.
///
/// Profile-name globally unique across `connections` and
/// `offline_profiles` (enforced at add-time) means the dispatch is
/// unambiguous. If neither map contains the name, returns a typed
/// "profile not found" error.
async fn fetch_service_metadata(
    profile_name: &str,
    service_identifier: &str,
    state: &AppState,
) -> Result<(metadata::ServiceMetadata, Vec<HttpTraceEntry>), CommandError> {
    let (cfg, config_dir) =
        config::load_config().map_err(|e| CommandError::msg(format!("Config error: {e}")))?;
    let source =
        sap_odata_core::offline::MetadataSource::resolve(profile_name, service_identifier, &cfg)
            .map_err(|e| CommandError::msg(e.to_string()))?;

    match source {
        sap_odata_core::offline::MetadataSource::Connected { .. } => {
            let client = client_from_profile(profile_name, state).map_err(CommandError::msg)?;
            let meta = client
                .fetch_metadata(service_identifier)
                .await
                .map_err(|e| CommandError::with_client(&client, format!("Metadata error: {e}")))?;
            let trace = client.diagnostics_snapshot();
            Ok((meta, trace))
        }
        sap_odata_core::offline::MetadataSource::Offline { service_id, .. } => {
            let xml = sap_odata_core::offline::read_offline_metadata(
                &cfg,
                &config_dir.path,
                profile_name,
                &service_id,
            )
            .map_err(|e| CommandError::msg(format!("Offline read error: {e}")))?;
            let meta = metadata::parse_metadata(&xml)
                .map_err(|e| CommandError::msg(format!("Offline metadata parse error: {e}")))?;
            Ok((meta, Vec::new()))
        }
    }
}

fn resolve_service_for_profile(profile_name: &str, service: &str) -> Result<String, String> {
    // Only treat as a literal service path when it's rooted at `/sap/`. SAP
    // catalog technical names in a customer namespace (e.g.
    // `/NAMESPACE/SERVICE_NAME`) also start with `/` and would otherwise
    // bypass catalog resolution.
    if service.starts_with("/sap/") {
        return Ok(service.to_string());
    }
    // Check aliases
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    if let Some(profile) = cfg.connections.get(profile_name) {
        let svc_lower = service.to_lowercase();
        for (alias_name, alias_path) in &profile.aliases {
            if alias_name.to_lowercase() == svc_lower {
                return Ok(alias_path.clone());
            }
        }
    }
    // Return as-is for catalog resolution (will be done async)
    Err(format!("Service '{}' needs catalog resolution", service))
}

async fn browser_sign_in_for_connection(
    app: tauri::AppHandle,
    state: &AppState,
    base_url: String,
    client: String,
    language: String,
    insecure_tls: bool,
    profile_name: Option<String>,
) -> CmdResult<String> {
    let request_url = build_browser_probe_url(&base_url, &client, &language);
    let request_url_parsed = Url::parse(&request_url)
        .map_err(|e| CommandError::msg(format!("Invalid sign-in URL: {e}")))?;
    let label = "browser-auth";

    if let Some(existing) = app.get_webview_window(label) {
        let _ = existing.close();
    }

    let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let expected_url = request_url_parsed.clone();

    // Track whether we've left the SAP host (visited an IdP).
    // Only signal completion when we come BACK to SAP after visiting an IdP.
    let visited_idp = Arc::new(Mutex::new(false));

    let auth_window = WebviewWindowBuilder::new(
        &app,
        label,
        WebviewUrl::External(request_url_parsed.clone()),
    )
    .title("Sign In")
    .inner_size(980.0, 760.0)
    .resizable(true)
    .on_navigation({
        let tx = tx.clone();
        let visited_idp = visited_idp.clone();
        move |url| {
            let host = url.host_str().unwrap_or("");
            // Detect IdP domains — shared list with sign-out cookie sweep and
            // expired-session redirect detection so all three stay aligned.
            if sap_odata_core::session::is_idp_host(host) {
                *visited_idp.lock().unwrap() = true;
            }

            // Only signal completion if we've visited an IdP and returned to SAP
            let was_at_idp = *visited_idp.lock().unwrap();
            if was_at_idp
                && is_browser_auth_complete(url, &expected_url)
                && let Some(tx) = tx.lock().unwrap().take()
            {
                let _ = tx.send(Ok(()));
            }
            true
        }
    })
    .build()
    .map_err(|e| CommandError::msg(format!("Failed to open sign-in window: {e}")))?;

    auth_window.on_window_event({
        let tx = tx.clone();
        move |event| {
            if matches!(
                event,
                WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed
            ) && let Some(tx) = tx.lock().unwrap().take()
            {
                let _ = tx.send(Err("Sign-in cancelled".to_string()));
            }
        }
    });

    let outcome = rx
        .await
        .map_err(|_| CommandError::msg("Sign-in window closed unexpectedly"))?;
    outcome.map_err(CommandError::msg)?;

    // Wait for cookies to be fully written by the webview
    tokio::time::sleep(Duration::from_millis(1000)).await;

    // Try reading cookies for the base URL (SAP sets cookies at the root)
    let base_url_parsed = Url::parse(&format!("{}/", base_url.trim_end_matches('/')))
        .unwrap_or_else(|_| request_url_parsed.clone());

    // Try both the base URL and the probe URL to capture all cookies
    let mut all_cookies = Vec::new();
    for url in [&base_url_parsed, &request_url_parsed] {
        if let Ok(cookies) = auth_window.cookies_for_url(url.clone()) {
            for c in &cookies {
                let s = serialize_webview_cookie(c);
                if !all_cookies.contains(&s) {
                    all_cookies.push(s);
                }
            }
        }
    }

    let cookie_strings = all_cookies;
    if cookie_strings.is_empty() {
        let _ = auth_window.close();
        return Err(CommandError::msg(format!(
            "Sign-in finished, but no SAP session cookies were found.\n\
             Tried URLs: {} and {}\n\
             The SAP system may set cookies on a different domain or path.",
            base_url_parsed, request_url_parsed
        )));
    }

    let key = browser_session_key(&base_url, &client, &language);
    state.browser_sessions.lock().unwrap().insert(
        key.clone(),
        BrowserSession {
            request_url: request_url.clone(),
            cookies: cookie_strings.clone(),
        },
    );

    // Persist to OS keyring if we know the profile name (so the CLI can
    // reuse it). A failure doesn't fail the sign-in — the desktop session
    // works — but the user has to hear about it: release builds have no
    // console, and otherwise the CLI keeps saying "no active session".
    let mut persist_warning: Option<String> = None;
    if let Some(ref pname) = profile_name {
        let fingerprint =
            sap_odata_core::session::connection_fingerprint(&base_url, &client, &language);
        if let Err(e) =
            sap_odata_core::session::save(pname, &request_url, &fingerprint, &cookie_strings)
        {
            tracing::warn!("could not persist browser session for '{pname}': {e}");
            persist_warning = Some(format!(
                " — but the session could not be saved for CLI reuse: {e}"
            ));
        }
    }

    let _ = auth_window.close();

    let sap_client = SapClient::new(SapConnection {
        base_url,
        client,
        language,
        auth: AuthConfig::Browser,
        insecure_tls,
        sso_delegate: false,
    })
    .map_err(|e| CommandError::msg(format!("Client error: {e}")))?;

    if let Some(session) = state.browser_sessions.lock().unwrap().get(&key).cloned() {
        sap_client
            .import_cookie_strings(&session.request_url, &session.cookies)
            .map_err(|e| CommandError::msg(format!("Cookie import error: {e}")))?;
    }

    match sap_client.ensure_session(browser_probe_path()).await {
        Ok(()) => Ok(CommandOk {
            data: format!(
                "Browser sign-in successful{}",
                persist_warning.unwrap_or_default()
            ),
            trace: sap_client.diagnostics_snapshot(),
        }),
        Err(e) => Err(CommandError::with_client(
            &sap_client,
            format!("Browser sign-in succeeded, but SAP session validation failed: {e}"),
        )),
    }
}

// ── App info, feedback, update check ──

const REPO_URL: &str = "https://github.com/kts982/sap-odata-explorer";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/kts982/sap-odata-explorer/releases/latest";

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
    }
}

/// Open one of the project's fixed pages in the system browser. The
/// webview names a page, never a URL, so this can't open arbitrary links.
#[tauri::command]
fn open_project_page(page: String) -> Result<(), String> {
    let url = match page.as_str() {
        "feedback" => format!("{REPO_URL}/issues/new/choose"),
        "releases" => format!("{REPO_URL}/releases/latest"),
        _ => return Err(format!("unknown page '{page}'")),
    };
    open_in_system_browser(&url).map_err(|e| format!("could not open the browser: {e}"))
}

/// Hand a fixed URL to the OS URL handler — no shell in between, so
/// nothing in the URL is interpreted.
fn open_in_system_browser(url: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.spawn().map(|_| ())
}

#[derive(Serialize)]
struct UpdateInfo {
    current: &'static str,
    latest: String,
    newer: bool,
}

/// `major.minor.patch` of a version or tag (`v0.2.0`, `0.1.1-rc.1`), for
/// ordering. Pre-release suffixes are ignored.
fn version_triple(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((
        parts.next()??,
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
    ))
}

/// User-initiated: ask GitHub for the latest release. Nothing is sent but
/// the request itself; it never runs on its own.
#[tauri::command]
async fn check_for_update() -> Result<UpdateInfo, String> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("sap-odata-explorer/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(15));
    let http = sap_odata_core::proxy::apply_system_proxy(builder, LATEST_RELEASE_API)
        .build()
        .map_err(|e| format!("update check failed: {e}"))?;
    let release: serde_json::Value = http
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("update check failed: {e}"))?
        .json()
        .await
        .map_err(|e| format!("update check failed: {e}"))?;
    let tag = release
        .get("tag_name")
        .and_then(|t| t.as_str())
        .ok_or("update check failed: no tag_name in the GitHub response")?;
    let current = env!("CARGO_PKG_VERSION");
    let newer = matches!(
        (version_triple(tag), version_triple(current)),
        (Some(latest), Some(cur)) if latest > cur
    );
    Ok(UpdateInfo {
        current,
        latest: tag.trim_start_matches('v').to_string(),
        newer,
    })
}

// ── Tauri commands ──

#[tauri::command]
fn get_profiles() -> Result<Vec<ProfileInfo>, String> {
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;

    let connected = cfg.connections.iter().map(|(name, profile)| {
        let password_source = if profile.browser_sso {
            "browser".to_string()
        } else if profile.sso {
            "none".to_string()
        } else if profile.password.is_some() {
            "config".to_string()
        } else {
            match config::try_get_password_from_keyring(name, &profile.username) {
                Ok(Some(_)) => "keyring".to_string(),
                Ok(None) => "none".to_string(),
                // Distinct states so the frontend (now or later) can
                // tell users to unlock the credential store rather than
                // re-add the profile.
                Err(config::KeyringReadError::Locked(_)) => "keyring_locked".to_string(),
                Err(config::KeyringReadError::Corrupt(_)) => "keyring_corrupt".to_string(),
                Err(config::KeyringReadError::Backend(_)) => "keyring_error".to_string(),
            }
        };

        let aliases = profile
            .aliases
            .iter()
            .map(|(n, p)| AliasInfo {
                name: n.clone(),
                path: p.clone(),
            })
            .collect();

        ProfileInfo {
            name: name.clone(),
            kind: "connected".to_string(),
            base_url: profile.base_url.clone(),
            client: profile.client.clone(),
            language: profile.language.clone(),
            username: profile.username.clone(),
            password_source,
            auth_mode: auth_mode_for_profile(profile).to_string(),
            sso_delegate: profile.sso_delegate,
            aliases,
            source_profile: None,
            created_at: None,
            environment: profile.environment.clone(),
        }
    });

    // Offline profiles share the picker with connected ones. The fields
    // that don't apply (base_url, client, language, ...) are populated
    // with empty strings so the JSON shape stays stable for the
    // frontend — `kind = "offline"` is the discriminator that tells the
    // UI to render the badge and disable execute affordances.
    let offline = cfg
        .offline_profiles
        .iter()
        .map(|(name, bucket)| ProfileInfo {
            name: name.clone(),
            kind: "offline".to_string(),
            base_url: String::new(),
            client: String::new(),
            language: String::new(),
            username: String::new(),
            password_source: "none".to_string(),
            auth_mode: "offline".to_string(),
            sso_delegate: false,
            aliases: Vec::new(),
            source_profile: if bucket.source_profile.is_empty() {
                None
            } else {
                Some(bucket.source_profile.clone())
            },
            created_at: Some(bucket.created_at.clone()),
            environment: None,
        });

    Ok(connected.chain(offline).collect())
}

#[derive(Serialize)]
struct ServicesResponse {
    services: Vec<ServiceInfo>,
    // Per-version catalog failures (e.g., "V4 catalog: 403 Forbidden") — surfaced so
    // the UI can render a context-specific hint (paste full path) when V4 is down.
    warnings: Vec<String>,
}

#[tauri::command]
async fn get_services(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    search: Option<String>,
    v4_only: bool,
) -> CmdResult<ServicesResponse> {
    // Dispatch on profile kind. Offline profiles serve a fixed
    // services list from the TOML index rather than hitting the
    // gateway catalog; same response shape so the frontend's
    // services-rendering code path is unchanged.
    let (cfg, _) =
        config::load_config().map_err(|e| CommandError::msg(format!("Config error: {e}")))?;

    // **Fail-closed on name collisions** before branching. If the name
    // is in both `connections` and `offline_profiles`, the previous
    // "prefer offline" precedence here masked the corrupt state — the
    // picker would render cached services, but the very next call
    // (`get_entities`, `describe_entity`, etc.) would fail with
    // `MetadataSource::NameCollision` and the user would see a
    // confusing two-step error. Surface the collision at the same
    // chokepoint as the dispatcher so the picker is the place where
    // the user is told to fix `connections.toml`.
    if cfg.connections.contains_key(&profile_name)
        && cfg.offline_profiles.contains_key(&profile_name)
    {
        return Err(CommandError::msg(format!(
            "Profile name '{profile_name}' is present in BOTH connections and offline_profiles — dispatch is ambiguous. Rename or remove one of them in connections.toml."
        )));
    }

    if cfg.offline_profiles.contains_key(&profile_name) {
        let services = cfg
            .offline_services
            .iter()
            .filter(|s| s.profile == profile_name)
            .filter(|s| {
                if v4_only && s.odata_version != "V4" {
                    return false;
                }
                if let Some(ref needle) = search {
                    let needle_lc = needle.to_lowercase();
                    let hay = format!(
                        "{} {} {}",
                        s.label,
                        s.source_service_path.as_deref().unwrap_or(""),
                        s.original_filename.as_deref().unwrap_or(""),
                    )
                    .to_lowercase();
                    if !hay.contains(&needle_lc) {
                        return false;
                    }
                }
                true
            })
            .map(|s| ServiceInfo {
                // technical_name = the stable id, which is what the
                // frontend round-trips back to commands like
                // get_entities / describe_entity. `MetadataSource::resolve`
                // accepts id directly (and also accepts
                // source_service_path as a fallback for path-A rows).
                technical_name: s.id.clone(),
                title: s.label.clone(),
                description: s.note.clone(),
                service_url: s.source_service_path.clone().unwrap_or_default(),
                version: s.odata_version.clone(),
            })
            .collect();
        return Ok(CommandOk {
            data: ServicesResponse {
                services,
                warnings: Vec::new(),
            },
            trace: Vec::new(),
        });
    }

    let client = client_from_profile(&profile_name, &state).map_err(CommandError::msg)?;
    let result = catalog::fetch_service_catalog(&client)
        .await
        .map_err(|e| CommandError::with_client(&client, format!("Catalog error: {e}")))?;

    if result.entries.is_empty() && !result.warnings.is_empty() {
        return Err(CommandError::with_client(
            &client,
            format!(
                "No services found. Warnings: {}",
                result.warnings.join("; ")
            ),
        ));
    }

    let services = result
        .entries
        .iter()
        .filter(|e| {
            if v4_only && !e.is_v4 {
                return false;
            }
            if let Some(ref s) = search {
                return e.matches(s);
            }
            true
        })
        .map(|e| ServiceInfo {
            technical_name: e.technical_name.clone(),
            title: e.title.clone(),
            description: e.description.clone(),
            service_url: e.service_url.clone(),
            version: e.version_label().to_string(),
        })
        .collect();
    Ok(CommandOk {
        data: ServicesResponse {
            services,
            warnings: result.warnings,
        },
        trace: client.diagnostics_snapshot(),
    })
}

#[tauri::command]
async fn resolve_service(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    service: String,
) -> CmdResult<String> {
    // Aliases bypass the network entirely, so no trace to report.
    if let Ok(path) = resolve_service_for_profile(&profile_name, &service) {
        return Ok(CommandOk {
            data: path,
            trace: Vec::new(),
        });
    }

    // **Offline-profile branch.** For an offline source, "resolving" a
    // service identifier means looking it up in the indexed
    // `offline_services` rows and returning the canonical `service_id`
    // — never building a `SapClient` or hitting the gateway catalog.
    // The frontend passes either an `id` or a `source_service_path`
    // for path-A rows; `MetadataSource::resolve` handles both forms
    // and always returns the canonical id. Name collisions surface
    // here as a hard error (same wording as the dispatcher) so the
    // user fixes `connections.toml` before any read happens.
    let (cfg, _) =
        config::load_config().map_err(|e| CommandError::msg(format!("Config error: {e}")))?;
    if cfg.offline_profiles.contains_key(&profile_name)
        || cfg.connections.contains_key(&profile_name)
    {
        // Run dispatcher unconditionally for both kinds — it's the
        // single chokepoint for the collision check too. Only the
        // offline branch returns here; connected falls through to the
        // existing live-catalog resolution below.
        match sap_odata_core::offline::MetadataSource::resolve(&profile_name, &service, &cfg) {
            Ok(sap_odata_core::offline::MetadataSource::Offline { service_id, .. }) => {
                return Ok(CommandOk {
                    data: service_id,
                    trace: Vec::new(),
                });
            }
            Ok(sap_odata_core::offline::MetadataSource::Connected { .. }) => {
                // Fall through to the live-catalog resolution.
            }
            Err(sap_odata_core::offline::MetadataSourceError::OfflineServiceNotFound {
                ..
            }) => {
                // Offline profile but the identifier doesn't match
                // any indexed row. Surface the error directly — the
                // user picked a stale/wrong identifier.
                return Err(CommandError::msg(format!(
                    "Service '{service}' is not present in offline profile '{profile_name}'."
                )));
            }
            Err(sap_odata_core::offline::MetadataSourceError::NameCollision(_)) => {
                return Err(CommandError::msg(format!(
                    "Profile name '{profile_name}' is present in BOTH connections and offline_profiles — dispatch is ambiguous. Rename or remove one of them in connections.toml."
                )));
            }
            Err(sap_odata_core::offline::MetadataSourceError::ProfileNotFound(_)) => {
                // Shouldn't happen — we just checked containment.
                // Fall through to the live-catalog path which will
                // return its own profile-not-found error.
            }
        }
    }

    let client = client_from_profile(&profile_name, &state).map_err(CommandError::msg)?;
    match catalog::resolve_service_by_name(&client, &service).await {
        Ok(path) => Ok(CommandOk {
            data: path,
            trace: client.diagnostics_snapshot(),
        }),
        Err(e) => Err(CommandError::with_client(
            &client,
            format!("Resolution error: {e}"),
        )),
    }
}

/// Return the full raw annotation list for a service. Fetched lazily by
/// the desktop app's annotation inspector panel so a service with
/// hundreds of annotations doesn't bloat every catalog/entities response.
#[tauri::command]
async fn get_annotations(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    service_path: String,
) -> CmdResult<Vec<RawAnnotation>> {
    let (meta, trace) = fetch_service_metadata(&profile_name, &service_path, &state).await?;
    Ok(CommandOk {
        data: meta.annotations,
        trace,
    })
}

#[tauri::command]
async fn get_entities(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    service_path: String,
) -> CmdResult<EntityListResponse> {
    let (meta, trace) = fetch_service_metadata(&profile_name, &service_path, &state).await?;

    let entity_sets = meta
        .entity_sets
        .iter()
        .map(|es| {
            let keys = meta
                .entity_type_for_set(&es.name)
                .map(|et| et.keys.clone())
                .unwrap_or_default();
            EntitySetInfo {
                name: es.name.clone(),
                entity_type: es.entity_type.clone(),
                keys,
            }
        })
        .collect();
    let annotation_summary = meta.annotation_summary();
    Ok(CommandOk {
        data: EntityListResponse {
            entity_sets,
            annotation_summary,
            odata_version: match meta.version {
                sap_odata_core::metadata::ODataVersion::V2 => "V2",
                sap_odata_core::metadata::ODataVersion::V4 => "V4",
            },
        },
        trace,
    })
}

#[tauri::command]
async fn describe_entity(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    service_path: String,
    entity_set: String,
) -> CmdResult<EntityTypeInfo> {
    let (meta, trace) = fetch_service_metadata(&profile_name, &service_path, &state).await?;

    let et = meta
        .entity_type_for_set(&entity_set)
        .ok_or_else(|| CommandError {
            message: format!("Entity set '{}' not found", entity_set),
            trace: trace.clone(),
        })?;

    let nav_targets = meta.nav_targets(et);

    let data = EntityTypeInfo {
        name: et.name.clone(),
        keys: et.keys.clone(),
        header_info: et.header_info.clone(),
        selection_fields: et.selection_fields.clone(),
        line_item: et.line_item.clone(),
        request_at_least: et.request_at_least.clone(),
        sort_order: et.sort_order.clone(),
        selection_variants: et.selection_variants.clone(),
        searchable: et.searchable,
        countable: et.countable,
        top_supported: et.top_supported,
        skip_supported: et.skip_supported,
        expandable: et.expandable,
        non_expandable_properties: et.non_expandable_properties.clone(),
        semantic_keys: et.semantic_keys.clone(),
        fiori_readiness: lint::evaluate_entity_type(et),
        properties: et
            .properties
            .iter()
            .map(|p| PropertyInfo {
                name: p.name.clone(),
                edm_type: p.edm_type.clone(),
                nullable: p.nullable,
                max_length: p.max_length,
                label: p.label.clone(),
                is_key: et.keys.contains(&p.name),
                text_path: p.text_path.clone(),
                unit_path: p.unit_path.clone(),
                iso_currency_path: p.iso_currency_path.clone(),
                filterable: p.filterable,
                sortable: p.sortable,
                creatable: p.creatable,
                updatable: p.updatable,
                required_in_filter: p.required_in_filter,
                criticality: p.criticality.clone(),
                value_list: p.value_list.clone(),
                value_list_variants: p.value_list_variants.clone(),
                value_list_references: p.value_list_references.clone(),
                value_list_fixed: p.value_list_fixed,
                text_arrangement: p.text_arrangement,
                field_control: p.field_control.clone(),
                hidden: p.hidden,
                hidden_filter: p.hidden_filter,
                display_format: p.display_format.clone(),
                sap_value_list: p.sap_value_list.clone(),
                semantic_object: p.semantic_object.clone(),
                masked: p.masked,
            })
            .collect(),
        nav_properties: nav_targets
            .iter()
            .map(|(name, target, mult)| NavPropertyInfo {
                name: name.clone(),
                target_type: target.clone(),
                multiplicity: mult.clone(),
            })
            .collect(),
    };
    Ok(CommandOk { data, trace })
}

#[tauri::command]
async fn run_query(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    service_path: String,
    params: QueryParams,
    // "Run as": another user of the profile's system for this request.
    // None, blank or the profile's own user = the profile's logon. Option
    // so callers that don't pass it keep working.
    run_as: Option<String>,
) -> CmdResult<serde_json::Value> {
    // Query execution always requires the network. Reject early with a
    // friendly message rather than letting the offline-source caller
    // hit `client_from_profile` and get a profile-not-found error.
    let (cfg, _) =
        config::load_config().map_err(|e| CommandError::msg(format!("Config error: {e}")))?;
    let source =
        sap_odata_core::offline::MetadataSource::resolve(&profile_name, &service_path, &cfg)
            .map_err(|e| CommandError::msg(e.to_string()))?;
    source
        .assert_network_allowed()
        .map_err(|e| CommandError::msg(e.to_string()))?;

    let (client, run_as_user) = client_for_data_request(&profile_name, run_as.as_deref(), &state)
        .map_err(CommandError::msg)?;
    // A refused logon of the "Run as" user gets its own handling and
    // message; every other failure reads as before.
    let failed = |context: &str, e: ODataError| -> CommandError {
        let message = match (&run_as_user, &e) {
            (Some(user), ODataError::AuthFailed(_)) => {
                run_as_logon_refused(&state, &profile_name, user, &e)
            }
            _ => format!("{context}: {e}"),
        };
        CommandError::with_client(&client, message)
    };

    let mut q = ODataQuery::new(&params.entity_set).format("json");

    if let Some(ref s) = params.select {
        let fields: Vec<&str> = s.split(',').map(str::trim).collect();
        q = q.select(&fields);
    }
    if let Some(ref f) = params.filter {
        q = q.filter(f);
    }
    if let Some(ref e) = params.expand {
        let navs: Vec<&str> = e.split(',').map(str::trim).collect();
        q = q.expand(&navs);
    }
    if let Some(ref o) = params.orderby {
        let clauses: Vec<&str> = o.split(',').map(str::trim).collect();
        q = q.orderby(&clauses);
    }
    if let Some(t) = params.top {
        q = q.top(t);
    }
    if let Some(s) = params.skip {
        q = q.skip(s);
    }
    if let Some(ref k) = params.key {
        q = q.key(k);
    }
    if let Some(ref nav) = params.navigation
        && !nav.is_empty()
    {
        q = q.navigate(nav);
    }
    if params.count.unwrap_or(false) {
        q = q.count();
    }
    if let Some(ref token) = params.skiptoken
        && !token.is_empty()
    {
        q = q.skiptoken(token);
    }
    if let Some(ref term) = params.search {
        let trimmed = term.trim();
        if !trimmed.is_empty() {
            q = q.search(trimmed);
        }
    }

    let q = client
        .with_version(&service_path, q)
        .await
        .map_err(|e| failed("Metadata error", e))?;
    match client.query_json(&service_path, &q).await {
        Ok(value) => Ok(CommandOk {
            data: value,
            trace: client.diagnostics_snapshot(),
        }),
        Err(e) => Err(failed("Query error", e)),
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn add_profile(
    state: tauri::State<'_, AppState>,
    name: String,
    base_url: String,
    client: String,
    language: String,
    auth_mode: String,
    username: String,
    password: String,
    // When true, allow falling back to plaintext-in-config if the OS keyring
    // rejects the password. The UI only sets this after the user explicitly
    // confirms a "store in config file instead" dialog; default false so that
    // a keyring failure surfaces an actionable error rather than silently
    // downgrading credential protection.
    #[allow(non_snake_case)] allow_plaintext_fallback: Option<bool>,
    // Opt-in to Kerberos delegation when auth_mode == "sso". Mirrors the CLI's
    // --sso-delegate flag. Option<bool> so older callers that don't pass it
    // continue to work; treated as false when absent.
    #[allow(non_snake_case)] allow_sso_delegate: Option<bool>,
    // `DEV` / `QAS` / `PRD`; None or "" = no label. Option so older
    // callers that don't pass it keep working.
    environment: Option<String>,
) -> Result<String, String> {
    let environment = config::normalize_environment(environment.as_deref().unwrap_or(""))?;
    let (mut cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;

    // **Global name uniqueness across connections + offline_profiles.**
    // Shared check via `offline::check_connected_profile_name_available`
    // so all three connected-add paths (this one, the CLI
    // `cmd_profile_add`, and the CLI `cmd_setup_wizard`) go through one
    // source of truth. The reverse direction is enforced inline by
    // `save_service_offline_from_bytes` / `import_edmx_bytes`. Upsert
    // (re-saving an existing connected profile with new settings) is
    // permitted; only cross-map collisions are rejected.
    sap_odata_core::offline::check_connected_profile_name_available(&name, &cfg)?;

    let existing_aliases = cfg
        .connections
        .get(&name)
        .map(|p| p.aliases.clone())
        .unwrap_or_default();

    // If the connection fingerprint changed (url/client/language), discard any
    // persisted Browser SSO session so we don't replay cookies to a different target.
    let old_profile = cfg.connections.get(&name).cloned();
    let mut fp_warning: Option<String> = None;
    match config::clear_session_if_connection_changed(
        &name,
        old_profile.as_ref(),
        &base_url,
        &client,
        &language,
    ) {
        Ok(_) => {}
        Err(e) => {
            fp_warning = Some(format!(
                "connection changed but could not clear stale Browser SSO session: {e}"
            ));
        }
    }

    let sso = auth_mode == "sso";
    let browser_sso = auth_mode == "browser";
    // The edit dialog rebuilds the profile from its fields; keep what it
    // doesn't show (insecure_tls, a plaintext password on a blank-password
    // edit) and note the keyring entry an auth/username change orphans.
    let carry = config::profile_carry_over(
        old_profile.as_ref(),
        auth_mode == "basic",
        &username,
        !password.is_empty(),
    );
    // Remembered "Run as" users belong to one system and client: they stay
    // while the edit keeps both, and go (with their saved passwords) when
    // the profile is pointed somewhere else.
    let run_as = config::run_as_carry_over(
        old_profile.as_ref(),
        &base_url,
        &client,
        if browser_sso { "" } else { &username },
    );
    let profile = config::ConnectionProfile {
        base_url,
        client,
        language,
        username: if browser_sso {
            String::new()
        } else {
            username.clone()
        },
        password: carry.plaintext_password.clone(),
        sso,
        browser_sso,
        insecure_tls: carry.insecure_tls,
        sso_delegate: sso && allow_sso_delegate.unwrap_or(false),
        aliases: existing_aliases,
        environment,
        run_as_users: run_as.keep.clone(),
    };
    // Runs after the new config is saved, so a failed save never loses the
    // old credential.
    let remove_orphaned_keyring_entry = || -> Option<String> {
        // Passwords typed this session were for the profile as it was.
        state.run_as_passwords.forget_profile(&name);
        let run_as_warnings = config::delete_run_as_passwords(&name, &run_as.orphaned);
        let own = carry.orphaned_keyring_user.as_deref().and_then(|user| {
            config::delete_password_from_keyring(&name, user)
                .err()
                .map(|e| format!("the old keyring entry (user: {user}) — {e}"))
        });
        let failed: Vec<String> = own.into_iter().chain(run_as_warnings).collect();
        (!failed.is_empty()).then(|| format!("could not remove {}", failed.join("; ")))
    };
    let with_warnings = |base: String, orphan_warning: Option<String>| -> String {
        let base = if run_as.orphaned.is_empty() {
            base
        } else {
            format!(
                "{base}. System or client changed: forgot the remembered \"Run as\" user(s) {}",
                run_as.orphaned.join(", ")
            )
        };
        let warnings: Vec<String> = fp_warning.iter().cloned().chain(orphan_warning).collect();
        if warnings.is_empty() {
            base
        } else {
            format!("{base}. Warning: {}", warnings.join("; "))
        }
    };

    if auth_mode == "basic" && !password.is_empty() {
        // Try the OS keyring first. On failure, fail closed unless the UI
        // explicitly signalled that the user confirmed plaintext fallback.
        if let Err(e) = config::set_password_in_keyring(&name, &username, &password) {
            if allow_plaintext_fallback.unwrap_or(false) {
                let mut profile_with_pw = profile.clone();
                profile_with_pw.password = Some(password);
                cfg.connections.insert(name.clone(), profile_with_pw);
                let dir = config::get_or_create_config_dir()
                    .map_err(|e| format!("Config dir error: {e}"))?;
                config::save_connections(&cfg, &dir.path)
                    .map_err(|e| format!("Save error: {e}"))?;
                let base = format!("Profile '{}' saved (password in config file)", name);
                return Ok(with_warnings(base, remove_orphaned_keyring_entry()));
            }
            return Err(format!(
                "KEYRING_FAILED: could not store password in OS keyring: {e}"
            ));
        }
    }

    cfg.connections.insert(name.clone(), profile);
    let dir = config::get_or_create_config_dir().map_err(|e| format!("Config dir error: {e}"))?;
    config::save_connections(&cfg, &dir.path).map_err(|e| format!("Save error: {e}"))?;
    let mode = match auth_mode.as_str() {
        "sso" => " with Windows SSO",
        "browser" => " with browser SSO",
        _ => "",
    };
    let base = format!("Profile '{}' saved{mode}", name);
    Ok(with_warnings(base, remove_orphaned_keyring_entry()))
}

/// Path A: capture the bytes of a connected service's `$metadata` to the
/// offline library. Resolves the connected profile, builds a client,
/// fetches metadata, validates it, atomically writes the bytes + TOML
/// index. Returns the `SaveOutcome` describing what landed.
#[tauri::command]
async fn save_service_offline(
    state: tauri::State<'_, AppState>,
    connected_profile_name: String,
    service_path: String,
    offline_profile_name: Option<String>,
    label_override: Option<String>,
    note: Option<String>,
) -> CmdResult<SaveOutcome> {
    let client = client_from_profile(&connected_profile_name, &state).map_err(CommandError::msg)?;
    let (mut cfg, config_dir) =
        config::load_config().map_err(|e| CommandError::msg(format!("Config error: {e}")))?;

    // Source URL for attribution: connected profile's base + service +
    // `/$metadata`. `strip_userinfo` runs inside the core fn at save
    // time so credentials never land in the offline index even if the
    // user pasted them into the connection form.
    let base_url = cfg
        .connections
        .get(&connected_profile_name)
        .map(|p| p.base_url.clone())
        .ok_or_else(|| {
            CommandError::msg(format!("Profile '{connected_profile_name}' not found"))
        })?;
    let svc = service_path.trim_start_matches('/').trim_end_matches('/');
    let source_url = format!("{}/{}/$metadata", base_url.trim_end_matches('/'), svc);

    let opts = SaveOptions {
        offline_profile_name: offline_profile_name
            .or_else(|| Some(auto_offline_profile_name(&connected_profile_name))),
        source_profile_for_new_bucket: Some(connected_profile_name.clone()),
        label_override,
        note,
        now_iso: current_iso8601(),
    };

    let outcome = offline::save_service_offline(
        &client,
        &service_path,
        source_url,
        &mut cfg,
        &config_dir.path,
        opts,
    )
    .await
    .map_err(|e| CommandError::with_client(&client, format!("Save error: {e}")))?;

    Ok(CommandOk {
        data: outcome,
        trace: client.diagnostics_snapshot(),
    })
}

/// The bundled synthetic sample service — written for this app, no SAP
/// system or customer data behind it. Compiled in, so "Try the sample
/// service" needs no file access and no network.
const SAMPLE_SERVICE_EDMX: &str = include_str!("../resources/sample-service.edmx");

/// "Try the sample service": import the bundled EDMX into the `Sample`
/// offline bucket. Idempotent — re-importing identical bytes is a no-op
/// that returns the existing entry.
#[tauri::command]
fn import_sample_service() -> Result<SaveOutcome, String> {
    let (mut cfg, config_dir) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    offline::import_edmx_from_bytes(
        &mut cfg,
        &config_dir.path,
        SAMPLE_SERVICE_EDMX.as_bytes(),
        Some("sample-service.edmx".to_string()),
        Some("Sample".to_string()),
        Some("SAMPLE_WAREHOUSE".to_string()),
        Some("Bundled sample — synthetic metadata, no SAP system behind it".to_string()),
        current_iso8601(),
    )
    .map_err(|e| format!("Sample import error: {e}"))
}

/// Bytes-based path-B import for the webview's `<input type="file">`
/// flow. The browser's file picker hands JS a `File` object whose
/// content is readable via `arrayBuffer()` but whose filesystem path
/// is not exposed (Tauri sandbox + browser policy). The frontend
/// reads the bytes and forwards them here along with the basename
/// for the `original_filename` field.
#[tauri::command]
fn import_edmx_bytes(
    bytes: Vec<u8>,
    original_filename: Option<String>,
    target_offline_profile: Option<String>,
    label_override: Option<String>,
    note: Option<String>,
) -> Result<SaveOutcome, String> {
    let (mut cfg, config_dir) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    offline::import_edmx_from_bytes(
        &mut cfg,
        &config_dir.path,
        &bytes,
        original_filename,
        target_offline_profile,
        label_override,
        note,
        current_iso8601(),
    )
    .map_err(|e| format!("Import error: {e}"))
}

/// Shape returned by `list_offline_services`. Carries more attribution
/// detail than the generic `ServiceInfo` because the offline UI needs
/// to render the source profile, timestamps, original filename, etc.
/// `get_services` returns the leaner `ServiceInfo` so the existing
/// services-list rendering stays compatible.
#[derive(Serialize)]
struct OfflineServiceListEntry {
    id: String,
    profile: String,
    label: String,
    label_at_creation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_service_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fetched_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    imported_at: Option<String>,
    sha256: String,
    size_bytes: u64,
    odata_version: String,
    note: String,
}

/// List all services in an offline profile bucket. Distinct from
/// `get_services` (which dispatches on profile kind and returns the
/// generic `ServiceInfo`) — this command returns the full
/// attribution shape the offline-library UI needs for rendering the
/// per-service detail panel.
#[tauri::command]
fn list_offline_services(profile_name: String) -> Result<Vec<OfflineServiceListEntry>, String> {
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    if !cfg.offline_profiles.contains_key(&profile_name) {
        return Err(format!(
            "Offline profile '{profile_name}' not found. Use `list_offline_profiles` (or `get_profiles`, filtering by `kind = \"offline\"`) to see what's available."
        ));
    }
    let entries = cfg
        .offline_services
        .iter()
        .filter(|s| s.profile == profile_name)
        .map(|s| OfflineServiceListEntry {
            id: s.id.clone(),
            profile: s.profile.clone(),
            label: s.label.clone(),
            label_at_creation: s.label_at_creation.clone(),
            source_service_path: s.source_service_path.clone(),
            source_url: s.source_url.clone(),
            original_filename: s.original_filename.clone(),
            fetched_at: s.fetched_at.clone(),
            imported_at: s.imported_at.clone(),
            sha256: s.sha256.clone(),
            size_bytes: s.size_bytes,
            odata_version: s.odata_version.clone(),
            note: s.note.clone(),
        })
        .collect();
    Ok(entries)
}

/// Dispatches on profile kind. Connected profiles go through the
/// existing keyring + session cleanup; offline profiles delegate to
/// `offline::delete_offline_profile` which removes the bucket dir +
/// every indexed service + the bucket entry, all under the shared
/// `SaveLock`. The single command keeps the frontend's Remove button
/// path-agnostic.
#[tauri::command]
fn remove_profile(state: tauri::State<'_, AppState>, name: String) -> Result<String, String> {
    let (mut cfg, config_dir) = config::load_config().map_err(|e| format!("Config error: {e}"))?;

    // Offline-profile branch.
    if cfg.offline_profiles.contains_key(&name) {
        let outcome = offline::delete_offline_profile(&mut cfg, &config_dir.path, &name)
            .map_err(|e| format!("Delete offline profile error: {e}"))?;
        return Ok(format!(
            "Offline profile '{}' removed ({} service(s), {} file(s){})",
            outcome.profile,
            outcome.services_removed,
            outcome.files_removed,
            if outcome.directory_removed {
                ", bucket dir removed"
            } else {
                ""
            },
        ));
    }

    // Connected-profile branch (existing logic).
    let profile = cfg
        .connections
        .remove(&name)
        .ok_or_else(|| format!("Profile '{}' not found", name))?;

    let mut warnings: Vec<String> = Vec::new();
    if !profile.sso
        && !profile.browser_sso
        && !profile.username.is_empty()
        && let Err(e) = config::delete_password_from_keyring(&name, &profile.username)
    {
        warnings.push(format!("password (user: {}) — {e}", profile.username));
    }
    // "Run as": the saved passwords of other users, and the ones typed
    // this session.
    warnings.extend(config::delete_run_as_passwords(
        &name,
        &profile.run_as_users,
    ));
    state.run_as_passwords.forget_profile(&name);
    let key = browser_session_key(&profile.base_url, &profile.client, &profile.language);
    state.browser_sessions.lock().unwrap().remove(&key);
    // Also clear persisted browser session from keyring
    if let Err(e) = sap_odata_core::session::clear(&name) {
        warnings.push(format!("Browser SSO session — {e}"));
    }
    config::save_connections(&cfg, &config_dir.path).map_err(|e| format!("Save error: {e}"))?;
    if warnings.is_empty() {
        Ok(format!("Profile '{}' removed", name))
    } else {
        Ok(format!(
            "Profile '{}' removed from config, but these items could NOT be cleared: {}. You may need to remove them manually from the OS credential store.",
            name,
            warnings.join("; ")
        ))
    }
}

/// Delete a single offline service (one row + its EDMX file).
/// `remove_profile` handles the whole-bucket case; this is the
/// finer-grained variant the UI uses for per-row deletes from the
/// offline-services list.
#[tauri::command]
fn delete_offline_service(profile_name: String, service_id: String) -> Result<String, String> {
    let (mut cfg, config_dir) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    let outcome =
        offline::delete_offline_service(&mut cfg, &config_dir.path, &profile_name, &service_id)
            .map_err(|e| format!("Delete offline service error: {e}"))?;
    Ok(format!(
        "Offline service '{}' removed from profile '{}' (file {})",
        outcome.service_id,
        outcome.profile,
        if outcome.file_removed {
            "removed"
        } else {
            "already gone"
        },
    ))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn test_connection(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    base_url: String,
    client: String,
    language: String,
    auth_mode: String,
    username: String,
    password: String,
    allow_sso_delegate: Option<bool>,
) -> CmdResult<String> {
    if auth_mode == "browser" {
        return browser_sign_in_for_connection(
            app, &state, base_url, client, language, false,
            None, // pre-save test — no profile name yet
        )
        .await;
    }

    let auth = if auth_mode == "sso" {
        AuthConfig::Sso
    } else {
        AuthConfig::Basic { username, password }
    };

    let connection = SapConnection {
        base_url,
        client,
        language,
        auth,
        insecure_tls: false,
        sso_delegate: auth_mode == "sso" && allow_sso_delegate.unwrap_or(false),
    };

    let sap_client =
        SapClient::new(connection).map_err(|e| CommandError::msg(format!("Client error: {e}")))?;
    match sap_client
        .ensure_session("/sap/opu/odata/IWFND/CATALOGSERVICE;v=2")
        .await
    {
        Ok(()) => Ok(CommandOk {
            data: "Connection successful".to_string(),
            trace: sap_client.diagnostics_snapshot(),
        }),
        Err(e) => Err(CommandError::with_client(
            &sap_client,
            format!("Connection failed: {e}"),
        )),
    }
}

#[tauri::command]
async fn browser_sign_in_profile(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    profile_name: String,
) -> CmdResult<String> {
    let (cfg, _) =
        config::load_config().map_err(|e| CommandError::msg(format!("Config error: {e}")))?;
    let profile = cfg
        .connections
        .get(&profile_name)
        .ok_or_else(|| CommandError::msg(format!("Profile '{}' not found", profile_name)))?;

    if !profile.browser_sso {
        return Err(CommandError::msg(format!(
            "Profile '{}' is not configured for browser SSO",
            profile_name
        )));
    }

    browser_sign_in_for_connection(
        app,
        &state,
        profile.base_url.clone(),
        profile.client.clone(),
        profile.language.clone(),
        profile.insecure_tls,
        Some(profile_name),
    )
    .await
}

#[tauri::command]
async fn sign_out_profile(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    profile_name: String,
) -> Result<String, String> {
    let (cfg, _) = config::load_config().map_err(|e| format!("Config error: {e}"))?;
    let profile = cfg
        .connections
        .get(&profile_name)
        .ok_or_else(|| format!("Profile '{}' not found", profile_name))?;

    let base_url = profile.base_url.clone();
    let client = profile.client.clone();
    let language = profile.language.clone();

    // 1. Clear in-memory session
    let key = browser_session_key(&base_url, &client, &language);
    state.browser_sessions.lock().unwrap().remove(&key);

    // 2. Clear persisted session from keyring. Don't bail if this fails — we
    //    still want to attempt to clear browser-level cookies so an immediate
    //    re-sign-in still prompts for credentials. Report the partial failure.
    let persisted_err = sap_odata_core::session::clear(&profile_name).err();

    // 3. Clear cookies from the webview store itself. Covers:
    //      - SAP base URL + catalog probe URL (first-party session cookies)
    //      - Federated IdP hosts (Azure AD / Okta / Auth0 / SAP IAS). Without
    //        these, the IdP will silently re-authenticate on next sign-in.
    //    Also walks every cookie the webview currently holds and deletes any
    //    whose domain matches an IdP — catches tenant-specific subdomains
    //    (e.g. login.microsoftonline.com/<tenant-id>) that a fixed URL list
    //    would otherwise miss.
    let mut attempted = 0usize;
    let mut deleted = 0usize;
    if let Some(main_window) = app.get_webview_window("main") {
        let probe_url_str = build_browser_probe_url(&base_url, &client, &language);
        let mut probe_urls: Vec<Url> = Vec::new();
        if let Ok(u) = Url::parse(&probe_url_str) {
            probe_urls.push(u);
        }
        if let Ok(u) = Url::parse(&format!("{}/", base_url.trim_end_matches('/'))) {
            probe_urls.push(u);
        }
        for raw in IDP_PROBE_URLS {
            if let Ok(u) = Url::parse(raw) {
                probe_urls.push(u);
            }
        }

        let mut to_delete: Vec<Cookie<'static>> = Vec::new();
        for url in &probe_urls {
            if let Ok(cookies) = main_window.cookies_for_url(url.clone()) {
                for c in cookies {
                    to_delete.push(c);
                }
            }
        }
        // Also sweep the full cookie store for IdP-hosted cookies whose domain
        // we can't guess (e.g. tenant-scoped Azure AD subdomains).
        if let Ok(all) = main_window.cookies() {
            for c in all {
                if let Some(domain) = c.domain()
                    && sap_odata_core::session::is_idp_host(domain)
                {
                    to_delete.push(c);
                }
            }
        }

        attempted = to_delete.len();
        for c in to_delete {
            match main_window.delete_cookie(c) {
                Ok(()) => deleted += 1,
                Err(e) => {
                    eprintln!("sign_out: failed to delete cookie: {e}");
                }
            }
        }
    }

    let persisted_note = match &persisted_err {
        Some(e) => format!(
            " Warning: persisted session could NOT be cleared from keyring ({e}) — the CLI may keep reusing it until it expires."
        ),
        None => String::new(),
    };
    let msg = if attempted == 0 {
        format!(
            "Signed out of '{}'. No webview cookies were present.{persisted_note}",
            profile_name
        )
    } else if deleted == attempted {
        format!(
            "Signed out of '{}'. Cleared {deleted} webview cookie(s); next sign-in will prompt for credentials.{persisted_note}",
            profile_name
        )
    } else {
        format!(
            "Signed out of '{}'. Cleared {deleted}/{attempted} webview cookies — {} may remain and could allow silent re-authentication.{persisted_note}",
            profile_name,
            attempted - deleted
        )
    };
    Ok(msg)
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_triple_orders_release_tags() {
        assert_eq!(version_triple("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(version_triple("0.1.1-rc.1"), Some((0, 1, 1)));
        assert_eq!(version_triple("1.4"), Some((1, 4, 0)));
        assert!(version_triple("v0.2.0") > version_triple("0.1.9"));
        assert_eq!(version_triple("latest"), None);
    }

    use super::*;
    use tauri::webview::cookie;

    #[test]
    fn run_as_passwords_are_per_profile_and_ignore_user_case() {
        let store = RunAsPasswords::default();
        store.set("DEV", "biz_user", "pw-dev");
        store.set("QAS", "BIZ_USER", "pw-qas");
        store.set("DEV", "Other", "pw-other");
        assert_eq!(store.get("DEV", "BIZ_USER").as_deref(), Some("pw-dev"));
        assert_eq!(store.get("DEV", " Biz_User ").as_deref(), Some("pw-dev"));
        assert_eq!(store.get("QAS", "biz_user").as_deref(), Some("pw-qas"));
        assert_eq!(store.get("PRD", "BIZ_USER"), None);
        assert_eq!(store.users("DEV"), ["BIZ_USER", "OTHER"]);

        store.forget("DEV", "biz_user");
        assert_eq!(store.get("DEV", "BIZ_USER"), None);
        assert_eq!(store.get("QAS", "BIZ_USER").as_deref(), Some("pw-qas"));

        store.forget_profile("DEV");
        assert!(store.users("DEV").is_empty());
        assert_eq!(store.users("QAS"), ["BIZ_USER"]);
    }

    #[test]
    fn refused_run_as_logon_says_what_happened_to_the_password() {
        let error = "authentication failed: server returned 401 Unauthorized\n  SAP error: Anmeldung fehlgeschlagen\n  Hint: SAP refused the logon. Check the user, password and client (`profile add` stores a new password for the profile's user), and that the user is not locked in that client.";

        let session_only = run_as_refused_message("BIZ_USER", error, None);
        assert!(session_only.starts_with(RUN_AS_LOGON_REFUSED));
        assert!(session_only.contains("SAP refused the logon as BIZ_USER."));
        // SAP's own message stays; the hint about the profile's password
        // does not apply to another user.
        assert!(session_only.contains("SAP error: Anmeldung fehlgeschlagen"));
        assert!(!session_only.contains("profile add"), "{session_only}");
        assert!(!session_only.contains("Hint:"), "{session_only}");
        assert!(session_only.contains("was discarded so that it is not sent again"));
        assert!(!session_only.contains("keyring"), "{session_only}");

        let saved = run_as_refused_message("BIZ_USER", error, Some(Ok(())));
        assert!(saved.contains("its saved copy deleted from the OS keyring"));

        let stuck = run_as_refused_message("BIZ_USER", error, Some(Err("locked".into())));
        assert!(stuck.contains("could not be deleted from the OS keyring: locked"));
    }

    #[test]
    fn serialize_cookie_expires_roundtrips_through_parser() {
        // Build a cookie with a concrete Expires timestamp, serialize it with
        // our serializer, then parse it back with the same `cookie` crate
        // reqwest uses — the Expires must survive the round-trip. Previously
        // time::Rfc2822 emitted "+0000" which the parser rejects, silently
        // turning persistent cookies into session-only cookies.
        let expires = time::OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();
        let built: cookie::Cookie<'static> = cookie::Cookie::build(("MYSAPSSO2", "abc"))
            .domain("sap.corp")
            .path("/")
            .expires(expires)
            .secure(true)
            .http_only(true)
            .build();

        let serialized = serialize_webview_cookie(&built);
        assert!(
            serialized.contains("GMT"),
            "Expires must use literal 'GMT' (not +0000); got: {serialized}"
        );

        let parsed = cookie::Cookie::parse(serialized.as_str())
            .expect("serialized cookie must be parseable by cookie crate");
        let parsed_expires = parsed
            .expires_datetime()
            .expect("parsed cookie must have an Expires datetime");
        assert_eq!(
            parsed_expires.unix_timestamp(),
            expires.unix_timestamp(),
            "Expires must round-trip to the same instant"
        );
    }
}

#[derive(Serialize)]
struct ResolvedValueList {
    /// Service path to pass to `run_query` when fetching rows from the
    /// F4 service. Matrix parameters (`;ps=...;va=...`) are preserved
    /// verbatim — SAP's F4 services require them.
    resolved_service_path: String,
    /// Parsed mapping extracted from the F4 service's `$metadata`. Same
    /// shape as an inline `Common.ValueList`, so the frontend picker can
    /// drive it with the existing code path.
    value_list: ValueList,
}

/// Resolve a `Common.ValueListReferences` URL (relative to the current
/// service path) to its F4 service's `ValueListMapping`. Used by the
/// desktop picker when a property's value help is not inline but lives
/// in a separate F4 service (the S/4HANA pattern).
#[tauri::command]
async fn resolve_value_list_reference(
    state: tauri::State<'_, AppState>,
    profile_name: String,
    service_path: String,
    reference_url: String,
    local_property: String,
) -> CmdResult<ResolvedValueList> {
    // **Fail-closed for offline sources.** The reviewer's HIGH finding
    // from earlier review passes: this command silently builds a live
    // `SapClient` for any profile name it's given, which would defeat
    // the entire offline-mode guarantee. Resolve the source first and
    // assert network is allowed before doing anything else. For v0.2
    // we return a "value-help not available offline" error; future
    // versions can grow cross-EDMX F4 resolution against another
    // cached service in the same offline profile.
    let (cfg, _) =
        config::load_config().map_err(|e| CommandError::msg(format!("Config error: {e}")))?;
    let source =
        sap_odata_core::offline::MetadataSource::resolve(&profile_name, &service_path, &cfg)
            .map_err(|e| CommandError::msg(e.to_string()))?;
    if source.assert_network_allowed().is_err() {
        return Err(CommandError::msg(format!(
            "Value-help (F4) is not available offline for profile '{profile_name}'. The referenced service '{reference_url}' would require a live fetch; cross-EDMX resolution against another cached service is planned for a future release."
        )));
    }

    let client = client_from_profile(&profile_name, &state).map_err(CommandError::msg)?;
    let resolved_service_path = resolve_reference_path(&service_path, &reference_url);
    let xml = client
        .fetch_metadata_xml(&resolved_service_path)
        .await
        .map_err(|e| CommandError::with_client(&client, format!("F4 metadata fetch error: {e}")))?;
    let mut vl = metadata::parse_value_list_mapping_xml(&xml, &local_property).ok_or_else(|| {
        CommandError::with_client(
            &client,
            format!(
                "No Common.ValueListMapping targeting '{local_property}' found in referenced service '{resolved_service_path}'"
            ),
        )
    })?;
    // SAP F4 services don't put `SearchSupported` on the ValueListMapping
    // record itself — they declare `Capabilities.SearchRestrictions.
    // Searchable` at the entity-set level on the F4 service. Parse the
    // F4 metadata once more to lift that flag onto the returned
    // `ValueList.search_supported` so the picker's $search input
    // visibility check works uniformly for both shapes. Parse errors
    // here are swallowed — they don't invalidate the mapping we already
    // parsed successfully.
    if vl.search_supported.is_none()
        && let Ok(f4_meta) = metadata::parse_metadata(&xml)
        && let Some(et) = f4_meta.entity_type_for_set(&vl.collection_path)
        && et.searchable == Some(true)
    {
        vl.search_supported = Some(true);
    }
    Ok(CommandOk {
        data: ResolvedValueList {
            resolved_service_path,
            value_list: vl,
        },
        trace: client.diagnostics_snapshot(),
    })
}

/// Resolve a relative reference URL (from `Common.ValueListReferences`)
/// against the current service path. Works on the path component only —
/// no percent-encoding so SAP's matrix parameters (`;ps='...'`) survive
/// intact. The trailing `/$metadata` is stripped so the result can be
/// passed to `fetch_metadata_xml` (which re-appends it).
fn resolve_reference_path(base: &str, relative: &str) -> String {
    let resolved = if relative.starts_with('/') {
        // Absolute path — take as-is.
        relative.to_string()
    } else {
        // Treat the base path as a directory; walk `..` up from there.
        let mut parts: Vec<&str> = base.trim_end_matches('/').split('/').collect();
        for seg in relative.split('/') {
            match seg {
                "." | "" => {}
                ".." => {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
        parts.join("/")
    };
    resolved
        .strip_suffix("/$metadata")
        .unwrap_or(&resolved)
        .to_string()
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("sap_odata=warn".parse().unwrap()),
        )
        .with_target(false)
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .manage(AppState::default())
        .setup(|_app| {
            // Non-destructive integrity sweep of the offline library at
            // boot: reports orphaned EDMX files (on disk, not indexed) and
            // indexed services whose file is gone, so a crash-interrupted
            // or hand-edited store surfaces in diagnostics instead of as a
            // confusing "service won't open" later. Runs off the main
            // thread — startup never blocks on filesystem walking. The
            // explicit `sap_odata` target matches the subscriber directive
            // above; a bare warn! from this binary would be filtered out.
            std::thread::spawn(|| match config::load_config() {
                Ok((cfg, config_dir)) => {
                    let offline_root = config_dir.path.join("offline");
                    match offline::sweep_offline_dir(&offline_root, &cfg.offline_services) {
                        Ok(report) => {
                            for orphan in &report.orphan_files {
                                tracing::warn!(
                                    target: "sap_odata",
                                    "offline sweep: EDMX file has no index entry (safe to delete manually): {}",
                                    orphan.display()
                                );
                            }
                            for missing in &report.missing_files {
                                tracing::warn!(
                                    target: "sap_odata",
                                    "offline sweep: service '{}' in profile '{}' is missing its EDMX file (expected {}); re-save or delete the service",
                                    missing.id,
                                    missing.profile,
                                    missing.expected_path.display()
                                );
                            }
                        }
                        Err(e) => {
                            tracing::warn!(target: "sap_odata", "offline sweep failed: {e}")
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(target: "sap_odata", "offline sweep skipped, config load failed: {e}")
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            open_project_page,
            check_for_update,
            get_profiles,
            get_services,
            resolve_service,
            get_entities,
            get_annotations,
            describe_entity,
            run_query,
            list_run_as_users,
            set_run_as_user,
            forget_run_as_user,
            resolve_value_list_reference,
            add_profile,
            save_service_offline,
            import_edmx_bytes,
            import_sample_service,
            list_offline_services,
            delete_offline_service,
            remove_profile,
            test_connection,
            browser_sign_in_profile,
            sign_out_profile,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
