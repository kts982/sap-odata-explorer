use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{debug, warn};

use crate::auth::{AuthConfig, SapConnection};
use crate::offline::{OfflineProfile, OfflineService};

/// Why a keyring read failed. Distinguishes "the user can fix this by
/// unlocking the OS credential store" from "the credential blob is broken"
/// from "something else went wrong" — the catch-all `Backend` is honest
/// about cases the underlying crate can't classify cleanly.
///
/// `NoEntry` is *not* an error in this enum: missing entries surface as
/// `Ok(None)` from `try_get_password_from_keyring` so the call site can
/// keep the existing "no password found" guidance for fresh profiles.
#[derive(Debug, Error)]
pub enum KeyringReadError {
    /// The OS credential store is reachable but refused access — typically
    /// a locked Windows Credential Manager / macOS Keychain, or a Linux
    /// session without a running secret service. User-actionable: unlock
    /// or sign in to the credential store.
    #[error("keyring is locked or access was denied: {0}")]
    Locked(String),
    /// The stored credential blob exists but is corrupt (not valid UTF-8).
    /// Re-saving the password will overwrite it.
    #[error("stored credential is corrupt: {0}")]
    Corrupt(String),
    /// Catch-all for platform-runtime errors and credential-attribute
    /// validation failures (TooLong / Invalid / Ambiguous). The underlying
    /// message is preserved for diagnostics.
    #[error("keyring backend failure: {0}")]
    Backend(String),
}

fn classify_keyring_error(err: keyring::Error) -> KeyringReadError {
    match err {
        keyring::Error::NoStorageAccess(inner) => KeyringReadError::Locked(inner.to_string()),
        keyring::Error::BadEncoding(_) => {
            KeyringReadError::Corrupt("stored bytes are not valid UTF-8".to_string())
        }
        // PlatformFailure, TooLong, Invalid, Ambiguous, and any future
        // variants fold into Backend with the crate's own Display string
        // so operators still see the underlying reason in trace output.
        other => KeyringReadError::Backend(other.to_string()),
    }
}

/// File name of the profile + offline-index config inside the config directory.
pub const CONFIG_FILENAME: &str = "connections.toml";
const KEYRING_SERVICE: &str = "sap-odata-explorer";

/// A named connection profile stored in connections.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub base_url: String,
    #[serde(default = "default_client")]
    pub client: String,
    #[serde(default = "default_language")]
    pub language: String,
    /// Username (empty for SSO profiles).
    #[serde(default)]
    pub username: String,
    /// Password stored in plaintext (not recommended).
    /// If absent, the tool will try the OS keyring. Not used for SSO.
    pub password: Option<String>,
    /// Use Windows SSO (SPNEGO/Kerberos) instead of basic auth.
    #[serde(default)]
    pub sso: bool,
    /// Use browser-based SSO (Azure AD / SAP IAS / SAML).
    #[serde(default)]
    pub browser_sso: bool,
    /// Disable TLS certificate verification (for self-signed certs). Default: false.
    #[serde(default)]
    pub insecure_tls: bool,
    /// Opt-in to Kerberos delegation when `sso = true`. The SAP server can then
    /// authenticate as the user to further backends (constrained delegation).
    /// Only enable for landscapes that actually need multi-hop auth.
    #[serde(default)]
    pub sso_delegate: bool,
    /// Service path aliases: short name → full OData service path.
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
    /// Landscape tier label — `DEV`, `QAS` or `PRD` (see
    /// [`ENVIRONMENTS`]). The desktop marks PRD / QAS profiles visually
    /// and the CLI notes PRD on stderr; nothing else depends on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    /// Other users of this system that the desktop's "Run as" remembers.
    /// Their passwords are in the OS keyring under profile + user, the same
    /// key shape as the profile's own password; the keyring can't be listed,
    /// so this list is what lets a profile removal or a re-point to another
    /// system find and delete them. Names are stored in upper case (see
    /// [`normalize_run_as_user`]) and never include the profile's own user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_as_users: Vec<String>,
}

/// Recognised [`ConnectionProfile::environment`] values.
pub const ENVIRONMENTS: &[&str] = &["DEV", "QAS", "PRD"];

/// Normalise a user-supplied environment label: case-insensitive match
/// against [`ENVIRONMENTS`] (plus a few common aliases); empty → None.
pub fn normalize_environment(value: &str) -> Result<Option<String>, String> {
    let v = value.trim().to_ascii_uppercase();
    let canonical = match v.as_str() {
        "" | "NONE" => return Ok(None),
        "DEV" | "DEVELOPMENT" => "DEV",
        "QAS" | "QA" | "TEST" | "TST" => "QAS",
        "PRD" | "PROD" | "PRODUCTION" => "PRD",
        _ => {
            return Err(format!(
                "unknown environment '{value}' — use one of {}",
                ENVIRONMENTS.join(", ")
            ));
        }
    };
    Ok(Some(canonical.to_string()))
}

fn default_client() -> String {
    "100".to_string()
}

fn default_language() -> String {
    "EN".to_string()
}

/// Top-level config file structure.
///
/// Offline-mode adds two top-level tables alongside `connections`:
/// - `[offline_profiles.<name>]` — bucket metadata (one per offline profile).
/// - `[[offline_services]]` — flat array of cached/imported service entries.
///
/// Profile names are globally unique across `connections` and
/// `offline_profiles`; uniqueness is enforced at add-time in both directions
/// so that internal dispatch by name is unambiguous without threading a
/// `kind` discriminator through every Tauri command, tab cache, history
/// key, and trace context.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConfigFile {
    #[serde(default)]
    pub connections: BTreeMap<String, ConnectionProfile>,
    #[serde(default)]
    pub offline_profiles: BTreeMap<String, OfflineProfile>,
    #[serde(default)]
    pub offline_services: Vec<OfflineService>,
}

/// Resolved config directory location.
#[derive(Debug)]
pub struct ConfigDir {
    pub path: PathBuf,
    pub is_portable: bool,
}

/// Environment variable that pins the config directory explicitly.
/// Takes precedence over portable and OS-standard locations. Useful for
/// CI, for keeping separate configs side by side, and for tests.
pub const CONFIG_DIR_ENV: &str = "SAP_ODATA_CONFIG_DIR";

fn config_dir_from_env() -> Option<PathBuf> {
    std::env::var_os(CONFIG_DIR_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Determine the config directory:
/// 1. `SAP_ODATA_CONFIG_DIR`, if set
/// 2. connections.toml next to the executable (portable)
/// 3. OS-standard config dir (~/.config/sap-odata-explorer or AppData)
pub fn find_config_dir() -> Option<ConfigDir> {
    if let Some(path) = config_dir_from_env() {
        debug!("Using config dir from {CONFIG_DIR_ENV}: {}", path.display());
        return Some(ConfigDir {
            path,
            is_portable: false,
        });
    }

    // Try portable: next to the executable
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let portable_config = exe_dir.join(CONFIG_FILENAME);
        if portable_config.exists() {
            debug!("Using portable config at {}", exe_dir.display());
            return Some(ConfigDir {
                path: exe_dir.to_path_buf(),
                is_portable: true,
            });
        }
    }

    // Fall back to OS config directory
    if let Some(proj_dirs) = directories::ProjectDirs::from("", "", "sap-odata-explorer") {
        let config_dir = proj_dirs.config_dir().to_path_buf();
        debug!("Using config dir at {}", config_dir.display());
        return Some(ConfigDir {
            path: config_dir,
            is_portable: false,
        });
    }

    None
}

/// Get the config directory, creating it if it doesn't exist.
/// If portable config exists next to exe, use that. Otherwise use OS config dir.
pub fn get_or_create_config_dir() -> anyhow::Result<ConfigDir> {
    if let Some(path) = config_dir_from_env() {
        std::fs::create_dir_all(&path)?;
        return Ok(ConfigDir {
            path,
            is_portable: false,
        });
    }

    // Check portable first
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let portable_config = exe_dir.join(CONFIG_FILENAME);
        if portable_config.exists() {
            return Ok(ConfigDir {
                path: exe_dir.to_path_buf(),
                is_portable: true,
            });
        }
    }

    // Use OS config dir
    let proj_dirs = directories::ProjectDirs::from("", "", "sap-odata-explorer")
        .ok_or_else(|| anyhow::anyhow!("could not determine config directory"))?;

    let config_dir = proj_dirs.config_dir();
    std::fs::create_dir_all(config_dir)?;

    Ok(ConfigDir {
        path: config_dir.to_path_buf(),
        is_portable: false,
    })
}

/// Load the config file from the resolved config directory.
pub fn load_config() -> anyhow::Result<(ConfigFile, ConfigDir)> {
    let config_dir = match find_config_dir() {
        Some(dir) => dir,
        None => {
            return Ok((
                ConfigFile::default(),
                ConfigDir {
                    path: PathBuf::new(),
                    is_portable: false,
                },
            ));
        }
    };

    let config_path = config_dir.path.join(CONFIG_FILENAME);
    if !config_path.exists() {
        return Ok((ConfigFile::default(), config_dir));
    }

    let content = std::fs::read_to_string(&config_path)?;
    let config: ConfigFile = toml::from_str(&content)?;
    debug!(
        "Loaded {} connection(s) from {}",
        config.connections.len(),
        config_path.display()
    );

    Ok((config, config_dir))
}

/// Save the config file to the given directory.
///
/// Writes via the same temp-file + rename + parent-dir-sync helper the
/// offline store uses, so a crash mid-write can never leave a truncated
/// `connections.toml` behind (the offline transaction paths already write
/// atomically under `SaveLock`; this closes the connected-profile / CLI /
/// portable-init writes too).
pub fn save_config(config: &ConfigFile, config_dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(config_dir)?;
    let content = toml::to_string_pretty(config)?;
    let config_path = crate::offline::write_toml_atomically(config_dir, CONFIG_FILENAME, &content)?;
    Ok(config_path)
}

/// Persist `config.connections` for the connected-profile writers (profile
/// and alias add / remove, the setup wizard, the desktop profile dialog).
///
/// Those callers load the config, change `connections`, then write. The
/// offline library changes `offline_profiles` / `offline_services` in the
/// same file under `SaveLock` — from another process, or an async desktop
/// command running meanwhile. Writing the caller's whole (stale)
/// `ConfigFile` back could drop a just-saved offline service or resurrect
/// a deleted one. This takes the same lock, reloads the file, replaces only
/// the `connections` table, and re-checks that no connected profile name
/// collides with an offline bucket created in the meantime.
pub fn save_connections(config: &ConfigFile, config_dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(config_dir)?;
    let _lock = crate::offline::save::SaveLock::acquire(config_dir)?;
    let path = config_dir.join(CONFIG_FILENAME);
    let mut on_disk: ConfigFile = if path.exists() {
        toml::from_str(&std::fs::read_to_string(&path)?)?
    } else {
        ConfigFile::default()
    };
    if let Some(name) = config
        .connections
        .keys()
        .find(|name| on_disk.offline_profiles.contains_key(*name))
    {
        anyhow::bail!(
            "profile name '{name}' is now used by an offline bucket — choose another name"
        );
    }
    on_disk.connections = config.connections.clone();
    let content = toml::to_string_pretty(&on_disk)?;
    let config_path = crate::offline::write_toml_atomically(config_dir, CONFIG_FILENAME, &content)?;
    Ok(config_path)
}

/// Given the previous and new connection parameters for a profile, clear any
/// persisted Browser SSO session if the connection fingerprint has changed.
/// This prevents replaying cookies to a different SAP target after a profile
/// is edited in place. No-op when fingerprints match or no old profile exists.
///
/// Returns `Ok(true)` if a clear was attempted and succeeded, `Ok(false)` if
/// no clear was needed, and `Err(_)` if the clear was attempted but failed —
/// in which case the caller should warn the user that a stale session may
/// survive on the next sign-in.
pub fn clear_session_if_connection_changed(
    profile_name: &str,
    old_profile: Option<&ConnectionProfile>,
    new_base_url: &str,
    new_client: &str,
    new_language: &str,
) -> anyhow::Result<bool> {
    let new_fp = crate::session::connection_fingerprint(new_base_url, new_client, new_language);
    let should_clear = match old_profile {
        None => false, // brand-new profile — nothing to clear
        Some(old) => {
            let old_fp =
                crate::session::connection_fingerprint(&old.base_url, &old.client, &old.language);
            // A language change alone keeps the session (see
            // `same_session_target`).
            !crate::session::same_session_target(&old_fp, &new_fp)
        }
    };
    if should_clear {
        crate::session::clear(profile_name)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// What re-saving an existing profile must keep, or clean up, for state
/// the edit surfaces (desktop edit dialog, `profile add` re-run) don't
/// carry. Both rebuild the profile from their inputs; without this they
/// silently dropped `insecure_tls`, a plaintext password, and orphaned the
/// keyring entry on an auth-mode or username change.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProfileCarryOver {
    /// The existing profile's `insecure_tls` (neither surface edits it).
    pub insecure_tls: bool,
    /// Plaintext password to keep: still Basic, same username, no new
    /// password given ("blank keeps the current password").
    pub plaintext_password: Option<String>,
    /// Username whose keyring entry the re-save makes unreachable (the
    /// keyring key is profile + username): the profile leaves Basic auth or
    /// changes username. Delete it once the new config is saved.
    pub orphaned_keyring_user: Option<String>,
}

/// Decide the carry-over for re-saving profile `old` (None = new profile)
/// as a Basic (`new_is_basic`) or SSO / Browser SSO profile.
pub fn profile_carry_over(
    old: Option<&ConnectionProfile>,
    new_is_basic: bool,
    new_username: &str,
    new_password_given: bool,
) -> ProfileCarryOver {
    let Some(old) = old else {
        return ProfileCarryOver::default();
    };
    let old_is_basic = !old.sso && !old.browser_sso;
    let same_basic_user = old_is_basic && new_is_basic && old.username == new_username;
    ProfileCarryOver {
        insecure_tls: old.insecure_tls,
        plaintext_password: if same_basic_user && !new_password_given {
            old.password.clone()
        } else {
            None
        },
        orphaned_keyring_user: if old_is_basic && !old.username.is_empty() && !same_basic_user {
            Some(old.username.clone())
        } else {
            None
        },
    }
}

/// Canonical form of a "Run as" user name. SAP user names are
/// case-insensitive and stored in upper case, so `biz_user` and `BIZ_USER`
/// are one user: one keyring entry, one row in the list.
pub fn normalize_run_as_user(name: &str) -> String {
    name.trim().to_uppercase()
}

/// Whether `name` is the profile's own user, for whom "Run as" is no
/// override at all. Never true for an SSO profile (no user name).
pub fn is_profile_user(profile: &ConnectionProfile, name: &str) -> bool {
    let own = normalize_run_as_user(&profile.username);
    !own.is_empty() && own == normalize_run_as_user(name)
}

/// Connection to the profile's system as another user: the profile's URL,
/// client, language and TLS setting, with Basic credentials for `username`.
/// Whatever the profile's own logon is (password, Windows SSO, Browser
/// SSO), the other user logs on with user and password, as the CLI's
/// `--user` / `--password` do.
pub fn run_as_connection(
    profile: &ConnectionProfile,
    username: &str,
    password: &str,
) -> SapConnection {
    SapConnection {
        base_url: profile.base_url.clone(),
        client: profile.client.clone(),
        language: profile.language.clone(),
        auth: AuthConfig::Basic {
            username: username.to_string(),
            password: password.to_string(),
        },
        insecure_tls: profile.insecure_tls,
        sso_delegate: false,
    }
}

/// What re-saving a profile does to its remembered "Run as" users
/// ([`ConnectionProfile::run_as_users`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RunAsCarryOver {
    /// Users the re-saved profile keeps.
    pub keep: Vec<String>,
    /// Users whose keyring entries to delete once the new config is saved.
    pub orphaned: Vec<String>,
}

/// Decide the fate of a profile's remembered "Run as" users on a re-save
/// (`old` = None for a new profile). They are users of one system and
/// client: once the profile points at another base URL or client their
/// passwords must not be sent there, so they are dropped and their keyring
/// entries deleted. A language change keeps them.
///
/// A user who becomes the profile's own user leaves the list but is not
/// reported as orphaned: its keyring key is the one the profile's password
/// is now stored under.
pub fn run_as_carry_over(
    old: Option<&ConnectionProfile>,
    new_base_url: &str,
    new_client: &str,
    new_username: &str,
) -> RunAsCarryOver {
    let Some(old) = old else {
        return RunAsCarryOver::default();
    };
    let new_own = normalize_run_as_user(new_username);
    let others = old
        .run_as_users
        .iter()
        .filter(|user| normalize_run_as_user(user) != new_own)
        .cloned()
        .collect();
    let same_target = crate::session::same_session_target(
        &crate::session::connection_fingerprint(&old.base_url, &old.client, ""),
        &crate::session::connection_fingerprint(new_base_url, new_client, ""),
    );
    if same_target {
        RunAsCarryOver {
            keep: others,
            orphaned: Vec::new(),
        }
    } else {
        RunAsCarryOver {
            keep: Vec::new(),
            orphaned: others,
        }
    }
}

/// Read a password from the OS keyring, distinguishing missing entries from
/// real failures.
///
/// - `Ok(Some(pw))` — entry found.
/// - `Ok(None)` — no entry stored. Normal for a fresh profile or a basic-auth
///   profile whose password lives in `connections.toml` instead.
/// - `Err(KeyringReadError)` — the credential store rejected the read.
///   Callers should surface a category-specific message rather than treating
///   this as "no password" (which would prompt the user to re-add the
///   profile when the real fix is to unlock the OS credential store).
pub fn try_get_password_from_keyring(
    profile_name: &str,
    username: &str,
) -> Result<Option<String>, KeyringReadError> {
    let target = format!("{KEYRING_SERVICE}:{profile_name}:{username}");
    let entry = keyring::Entry::new(&target, username).map_err(classify_keyring_error)?;
    match entry.get_password() {
        Ok(pw) => Ok(Some(pw)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(classify_keyring_error(e)),
    }
}

/// Compatibility wrapper that collapses any failure to `None` and emits a
/// `tracing::warn!` so trace logs still distinguish "no entry" (silent) from
/// real backend errors. New callers should prefer `try_get_password_from_keyring`
/// so they can show users the difference.
pub fn get_password_from_keyring(profile_name: &str, username: &str) -> Option<String> {
    match try_get_password_from_keyring(profile_name, username) {
        Ok(value) => value,
        Err(e) => {
            warn!(
                profile = profile_name,
                error = %e,
                "keyring read failed (treating as no password)",
            );
            None
        }
    }
}

/// Whether this build's credential store keeps secrets after the process
/// exits. On a target with no store enabled in `Cargo.toml`, keyring falls
/// back to its in-memory mock: writes succeed, but every later
/// `Entry::new` starts empty, so the secret is gone on the next read.
fn keyring_store_is_persistent() -> bool {
    use keyring::credential::CredentialPersistence;
    matches!(
        keyring::default::default_credential_builder().persistence(),
        CredentialPersistence::UntilDelete
    )
}

/// Refuse a keyring write the store would drop when the process exits, so
/// callers take their fail-closed path (`--plaintext`, the desktop
/// plaintext prompt) instead of reporting a password as stored.
pub(crate) fn ensure_persistent_keyring_store() -> anyhow::Result<()> {
    if keyring_store_is_persistent() {
        return Ok(());
    }
    anyhow::bail!(
        "this build has no OS credential store for {}; the keyring would \
         only hold it in memory until the program exits",
        std::env::consts::OS
    )
}

/// Store a password in the OS keyring.
pub fn set_password_in_keyring(
    profile_name: &str,
    username: &str,
    password: &str,
) -> anyhow::Result<()> {
    ensure_persistent_keyring_store()?;
    let target = format!("{KEYRING_SERVICE}:{profile_name}:{username}");
    let entry = keyring::Entry::new(&target, username)
        .map_err(|e| anyhow::anyhow!("keyring error: {e}"))?;
    entry
        .set_password(password)
        .map_err(|e| anyhow::anyhow!("failed to store password in keyring: {e}"))?;
    Ok(())
}

/// Delete a password from the OS keyring. Idempotent: a missing entry is
/// treated as success, since callers don't always know whether the password
/// was stored in keyring vs. plaintext config.
pub fn delete_password_from_keyring(profile_name: &str, username: &str) -> anyhow::Result<()> {
    let target = format!("{KEYRING_SERVICE}:{profile_name}:{username}");
    let entry = keyring::Entry::new(&target, username)
        .map_err(|e| anyhow::anyhow!("keyring error: {e}"))?;
    match entry.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(anyhow::anyhow!("failed to delete from keyring: {e}")),
    }
}

/// Delete the keyring passwords of "Run as" users a profile no longer has:
/// the profile was removed, or re-pointed at another system (see
/// [`run_as_carry_over`]). Returns one warning per entry that could not be
/// deleted, for the caller to show; a missing entry is not a failure.
pub fn delete_run_as_passwords(profile_name: &str, users: &[String]) -> Vec<String> {
    users
        .iter()
        .filter_map(|user| {
            delete_password_from_keyring(profile_name, user)
                .err()
                .map(|e| format!("\"Run as\" password (user: {user}) — {e}"))
        })
        .collect()
}

/// Resolve a connection profile into a SapConnection.
/// For SSO profiles, no password is needed.
/// For basic auth: plaintext in config → OS keyring → error.
pub fn resolve_connection(
    profile_name: &str,
    profile: &ConnectionProfile,
) -> anyhow::Result<SapConnection> {
    if profile.browser_sso {
        return Ok(SapConnection {
            base_url: profile.base_url.clone(),
            client: profile.client.clone(),
            language: profile.language.clone(),
            auth: AuthConfig::Browser,
            insecure_tls: profile.insecure_tls,
            sso_delegate: false,
        });
    }

    if profile.sso {
        return Ok(SapConnection {
            base_url: profile.base_url.clone(),
            client: profile.client.clone(),
            language: profile.language.clone(),
            auth: AuthConfig::Sso,
            insecure_tls: profile.insecure_tls,
            sso_delegate: profile.sso_delegate,
        });
    }

    let password = saved_password(profile_name, profile)?;

    Ok(SapConnection {
        base_url: profile.base_url.clone(),
        client: profile.client.clone(),
        language: profile.language.clone(),
        auth: AuthConfig::Basic {
            username: profile.username.clone(),
            password,
        },
        insecure_tls: profile.insecure_tls,
        sso_delegate: false,
    })
}

/// The password saved for a basic-auth profile: plaintext in the config file
/// first, then the OS keyring.
///
/// Separate from [`resolve_connection`] so a caller that was given a password
/// another way (`--password`, `SAP_PASSWORD`) never asks for the saved one,
/// and so does not fail when nothing is stored or the keyring cannot be read.
pub fn saved_password(profile_name: &str, profile: &ConnectionProfile) -> anyhow::Result<String> {
    if let Some(ref pw) = profile.password {
        return Ok(pw.clone());
    }
    match try_get_password_from_keyring(profile_name, &profile.username) {
        Ok(Some(pw)) => Ok(pw),
        Ok(None) => anyhow::bail!(
            "no password found for profile '{}' (user: {}). \
             Use 'sap-odata profile add' to set one, or set SAP_PASSWORD env var.",
            profile_name,
            profile.username
        ),
        // Distinct messaging for read failures: re-adding the profile
        // wouldn't help if the OS credential store itself is unreachable.
        Err(KeyringReadError::Locked(msg)) => anyhow::bail!(
            "cannot read keyring for profile '{}': {}. \
             Unlock your OS credential store (e.g. sign in to the keychain / Credential Manager) and retry.",
            profile_name,
            msg
        ),
        Err(KeyringReadError::Corrupt(msg)) => anyhow::bail!(
            "stored password for profile '{}' is corrupt: {}. \
             Re-save the password with 'sap-odata profile add' to overwrite it.",
            profile_name,
            msg
        ),
        Err(KeyringReadError::Backend(msg)) => anyhow::bail!(
            "keyring backend error for profile '{}': {}. \
             Check the OS credential store status; this is not a missing-password issue.",
            profile_name,
            msg
        ),
    }
}

/// Initialize a portable config next to the executable.
pub fn init_portable_config(config: &ConfigFile) -> anyhow::Result<PathBuf> {
    let exe_path = std::env::current_exe()?;
    let exe_dir = exe_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("cannot determine exe directory"))?;
    save_config(config, exe_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basic(user: &str, password: Option<&str>) -> ConnectionProfile {
        ConnectionProfile {
            base_url: "https://sap.corp".into(),
            client: "100".into(),
            language: "EN".into(),
            username: user.into(),
            password: password.map(String::from),
            sso: false,
            browser_sso: false,
            insecure_tls: true,
            sso_delegate: false,
            aliases: Default::default(),
            environment: None,
            run_as_users: Vec::new(),
        }
    }

    fn temp_config_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sap_odata_cfg_{label}_{:?}",
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn save_connections_keeps_offline_entries_written_meanwhile() {
        let dir = temp_config_dir("save_conn_merge");
        // Caller's snapshot: loaded before an offline save happened.
        let mut snapshot = ConfigFile::default();
        snapshot.connections.insert("DEV".into(), basic("u", None));
        // Meanwhile the offline store wrote a bucket to disk.
        let mut on_disk = snapshot.clone();
        on_disk.offline_profiles.insert(
            "DEV (offline)".into(),
            OfflineProfile {
                source_profile: "DEV".into(),
                created_at: "x".into(),
            },
        );
        save_config(&on_disk, &dir).unwrap();

        // The caller adds a profile and saves its stale snapshot.
        snapshot.connections.insert("QAS".into(), basic("v", None));
        save_connections(&snapshot, &dir).unwrap();

        let content = std::fs::read_to_string(dir.join(CONFIG_FILENAME)).unwrap();
        let back: ConfigFile = toml::from_str(&content).unwrap();
        assert!(back.connections.contains_key("QAS"));
        assert!(
            back.offline_profiles.contains_key("DEV (offline)"),
            "offline bucket written meanwhile must survive"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_connections_rejects_a_name_taken_by_an_offline_bucket_meanwhile() {
        let dir = temp_config_dir("save_conn_collision");
        let mut on_disk = ConfigFile::default();
        on_disk.offline_profiles.insert(
            "PRD".into(),
            OfflineProfile {
                source_profile: String::new(),
                created_at: "x".into(),
            },
        );
        save_config(&on_disk, &dir).unwrap();

        let mut snapshot = ConfigFile::default();
        snapshot.connections.insert("PRD".into(), basic("u", None));
        let err = save_connections(&snapshot, &dir).unwrap_err();
        assert!(err.to_string().contains("offline bucket"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn environment_labels_normalise_and_round_trip() {
        assert_eq!(
            normalize_environment("prod").unwrap().as_deref(),
            Some("PRD")
        );
        assert_eq!(
            normalize_environment(" qa ").unwrap().as_deref(),
            Some("QAS")
        );
        assert_eq!(
            normalize_environment("DEV").unwrap().as_deref(),
            Some("DEV")
        );
        assert_eq!(normalize_environment("").unwrap(), None);
        assert_eq!(normalize_environment("none").unwrap(), None);
        assert!(normalize_environment("banana").is_err());

        // Older configs have no `environment` key; unset values aren't written.
        let legacy: ConfigFile = toml::from_str(
            "[connections.DEV]
base_url = \"https://sap.corp\"
",
        )
        .unwrap();
        assert_eq!(legacy.connections["DEV"].environment, None);
        let written = toml::to_string_pretty(&legacy).unwrap();
        assert!(!written.contains("environment"), "{written}");
        let mut tagged = legacy;
        tagged.connections.get_mut("DEV").unwrap().environment = Some("PRD".into());
        assert!(
            toml::to_string_pretty(&tagged)
                .unwrap()
                .contains("environment = \"PRD\"")
        );
    }

    #[test]
    fn carry_over_for_a_new_profile_is_empty() {
        assert_eq!(
            profile_carry_over(None, true, "u", false),
            ProfileCarryOver::default()
        );
    }

    #[test]
    fn carry_over_keeps_insecure_tls_and_plaintext_password_on_blank_edit() {
        let old = basic("u", Some("secret"));
        let c = profile_carry_over(Some(&old), true, "u", false);
        assert!(c.insecure_tls);
        assert_eq!(c.plaintext_password.as_deref(), Some("secret"));
        assert_eq!(c.orphaned_keyring_user, None);
        // A new password replaces it.
        assert_eq!(
            profile_carry_over(Some(&old), true, "u", true).plaintext_password,
            None
        );
    }

    #[test]
    fn carry_over_flags_the_keyring_entry_an_edit_orphans() {
        let old = basic("u", None);
        // Basic -> SSO / Browser SSO.
        let c = profile_carry_over(Some(&old), false, "", false);
        assert_eq!(c.orphaned_keyring_user.as_deref(), Some("u"));
        assert_eq!(c.plaintext_password, None);
        // Username change.
        let c = profile_carry_over(Some(&old), true, "v", true);
        assert_eq!(c.orphaned_keyring_user.as_deref(), Some("u"));
        // Same user stays reachable.
        assert_eq!(
            profile_carry_over(Some(&old), true, "u", true).orphaned_keyring_user,
            None
        );
        // Leaving SSO orphans nothing (no keyring entry).
        let mut sso = basic("", None);
        sso.sso = true;
        assert_eq!(
            profile_carry_over(Some(&sso), true, "u", true).orphaned_keyring_user,
            None
        );
    }

    #[test]
    fn run_as_user_names_are_one_user_whatever_the_case() {
        assert_eq!(normalize_run_as_user("  biz_User "), "BIZ_USER");
        let profile = basic("Developer", None);
        assert!(is_profile_user(&profile, "DEVELOPER"));
        assert!(is_profile_user(&profile, " developer "));
        assert!(!is_profile_user(&profile, "BIZ_USER"));
        // An SSO profile has no user name; nothing is "its own user".
        let mut sso = basic("", None);
        sso.sso = true;
        assert!(!is_profile_user(&sso, ""));
        assert!(!is_profile_user(&sso, "BIZ_USER"));
    }

    #[test]
    fn run_as_connection_is_the_profiles_system_with_the_other_users_logon() {
        let mut profile = basic("DEVELOPER", Some("dev-pw"));
        profile.sso = true;
        profile.sso_delegate = true;
        let conn = run_as_connection(&profile, "BIZ_USER", "biz-pw");
        assert_eq!(conn.base_url, "https://sap.corp");
        assert_eq!(conn.client, "100");
        assert_eq!(conn.language, "EN");
        assert!(conn.insecure_tls);
        // The other user logs on with user and password, whatever the
        // profile's own logon is; no Kerberos delegation rides along.
        assert!(!conn.sso_delegate);
        match conn.auth {
            AuthConfig::Basic { username, password } => {
                assert_eq!(username, "BIZ_USER");
                assert_eq!(password, "biz-pw");
            }
            other => panic!("expected Basic, got {other:?}"),
        }
    }

    #[test]
    fn run_as_users_stay_with_the_system_they_belong_to() {
        assert_eq!(
            run_as_carry_over(None, "https://sap.corp", "100", "u"),
            RunAsCarryOver::default()
        );
        let mut old = basic("DEVELOPER", None);
        old.run_as_users = vec!["BIZ1".into(), "BIZ2".into()];
        // Same system and client (URL spelling aside): kept.
        let c = run_as_carry_over(Some(&old), "HTTPS://sap.corp/", " 100 ", "DEVELOPER");
        assert_eq!(c.keep, ["BIZ1", "BIZ2"]);
        assert!(c.orphaned.is_empty());
        // Another client or another host: their passwords are not for it.
        let c = run_as_carry_over(Some(&old), "https://sap.corp", "200", "DEVELOPER");
        assert!(c.keep.is_empty());
        assert_eq!(c.orphaned, ["BIZ1", "BIZ2"]);
        let c = run_as_carry_over(Some(&old), "https://qas.corp", "100", "DEVELOPER");
        assert_eq!(c.orphaned, ["BIZ1", "BIZ2"]);
    }

    #[test]
    fn run_as_user_who_becomes_the_profile_user_keeps_the_keyring_entry() {
        let mut old = basic("DEVELOPER", None);
        old.run_as_users = vec!["BIZ1".into(), "BIZ2".into()];
        // The profile's password is saved under this key now: off the
        // list, but never deleted as an orphan.
        let c = run_as_carry_over(Some(&old), "https://sap.corp", "100", "biz1");
        assert_eq!(c.keep, ["BIZ2"]);
        assert!(c.orphaned.is_empty());
        let c = run_as_carry_over(Some(&old), "https://qas.corp", "100", "biz1");
        assert!(c.keep.is_empty());
        assert_eq!(c.orphaned, ["BIZ2"]);
    }

    #[test]
    fn run_as_users_round_trip_and_are_optional() {
        // Configs written before 0.3 have no `run_as_users` key, and a
        // profile without any does not write one.
        let legacy: ConfigFile = toml::from_str(
            "[connections.DEV]
base_url = \"https://sap.corp\"
",
        )
        .unwrap();
        assert!(legacy.connections["DEV"].run_as_users.is_empty());
        let written = toml::to_string_pretty(&legacy).unwrap();
        assert!(!written.contains("run_as_users"), "{written}");

        let mut with_users = legacy;
        with_users.connections.get_mut("DEV").unwrap().run_as_users =
            vec!["BIZ1".into(), "BIZ2".into()];
        let written = toml::to_string_pretty(&with_users).unwrap();
        let reread: ConfigFile = toml::from_str(&written).unwrap();
        assert_eq!(reread.connections["DEV"].run_as_users, ["BIZ1", "BIZ2"]);
    }

    /// Fails when `Cargo.toml` loses this platform's keyring feature and
    /// keyring falls back to its in-memory mock. Until 0.3 only
    /// `windows-native` was enabled, so macOS and Linux "stored" passwords
    /// that were gone on the next run.
    #[test]
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    fn os_credential_store_is_compiled_in() {
        assert!(keyring_store_is_persistent());
        assert!(ensure_persistent_keyring_store().is_ok());
    }

    #[test]
    fn classify_no_storage_access_maps_to_locked() {
        let inner: Box<dyn std::error::Error + Send + Sync> = "credential store is locked".into();
        let classified = classify_keyring_error(keyring::Error::NoStorageAccess(inner));
        match classified {
            KeyringReadError::Locked(msg) => assert!(msg.contains("locked")),
            other => panic!("expected Locked, got {other:?}"),
        }
    }

    #[test]
    fn classify_bad_encoding_maps_to_corrupt() {
        let classified = classify_keyring_error(keyring::Error::BadEncoding(vec![0xff, 0xfe]));
        assert!(matches!(classified, KeyringReadError::Corrupt(_)));
    }

    #[test]
    fn classify_platform_failure_maps_to_backend() {
        let inner: Box<dyn std::error::Error + Send + Sync> = "dbus connect failed".into();
        let classified = classify_keyring_error(keyring::Error::PlatformFailure(inner));
        match classified {
            KeyringReadError::Backend(msg) => assert!(msg.contains("dbus")),
            other => panic!("expected Backend, got {other:?}"),
        }
    }

    #[test]
    fn classify_invalid_attribute_maps_to_backend() {
        // Invalid is a credential-attribute validation error — fold into
        // Backend so users still get the underlying reason without us adding
        // a one-off enum variant that callers would need to handle.
        let classified = classify_keyring_error(keyring::Error::Invalid(
            "username".to_string(),
            "empty".to_string(),
        ));
        assert!(matches!(classified, KeyringReadError::Backend(_)));
    }

    #[test]
    fn classify_too_long_maps_to_backend() {
        let classified =
            classify_keyring_error(keyring::Error::TooLong("password".to_string(), 256));
        assert!(matches!(classified, KeyringReadError::Backend(_)));
    }

    #[test]
    fn keyring_read_error_display_is_actionable() {
        // The Display strings are what end up in user-facing CLI/Tauri text,
        // so they need to point at the OS credential store rather than at
        // the profile, which is the classification's whole point.
        let locked = KeyringReadError::Locked("session timeout".to_string());
        assert!(locked.to_string().contains("locked"));

        let corrupt = KeyringReadError::Corrupt("UTF-8 decode failed".to_string());
        assert!(corrupt.to_string().contains("corrupt"));

        let backend = KeyringReadError::Backend("dbus dropped".to_string());
        assert!(backend.to_string().contains("backend"));
    }

    // ── ConfigFile round-trip with offline tables ──
    //
    // Lock the on-disk shape of the offline-mode extensions so a future
    // unrelated change to `OfflineProfile` / `OfflineService` can't quietly
    // break the TOML schema. Migration of existing user configs is painful
    // once shipped.

    #[test]
    fn config_file_round_trip_with_offline_tables() {
        let mut connections = BTreeMap::new();
        connections.insert(
            "DEV".to_string(),
            ConnectionProfile {
                base_url: "https://sap.example.com".into(),
                client: "100".into(),
                language: "EN".into(),
                username: "alice".into(),
                password: None,
                sso: false,
                browser_sso: true,
                insecure_tls: false,
                sso_delegate: false,
                aliases: BTreeMap::new(),
                environment: None,
                run_as_users: Vec::new(),
            },
        );
        let mut offline_profiles = BTreeMap::new();
        offline_profiles.insert(
            "DEV (offline)".to_string(),
            OfflineProfile {
                source_profile: "DEV".into(),
                created_at: "2026-05-18T08:00:00Z".into(),
            },
        );
        offline_profiles.insert(
            "Imported".to_string(),
            OfflineProfile {
                source_profile: "".into(),
                created_at: "2026-05-18T08:00:00Z".into(),
            },
        );
        let offline_services = vec![
            OfflineService {
                id: "ui_physstockprod_1-ab12cd34".into(),
                profile: "DEV (offline)".into(),
                label: "UI_PHYSSTOCKPROD_1".into(),
                label_at_creation: "UI_PHYSSTOCKPROD_1".into(),
                source_service_path: Some("/sap/opu/odata/sap/UI_PHYSSTOCKPROD_1".into()),
                edmx_file: "dev_offline/ui_physstockprod_1-ab12cd34.edmx".into(),
                fetched_at: Some("2026-05-18T08:00:00Z".into()),
                imported_at: None,
                source_url: Some(
                    "https://sap.example.com/sap/opu/odata/sap/UI_PHYSSTOCKPROD_1/$metadata?sap-client=100".into(),
                ),
                original_filename: None,
                sha256: "ab12cd34".repeat(8),
                size_bytes: 123_456,
                odata_version: "V4".into(),
                note: "".into(),
            },
            OfflineService {
                id: "op_warehouseorder_0001-7f3a91be".into(),
                profile: "Imported".into(),
                label: "OP_WAREHOUSEORDER_0001".into(),
                label_at_creation: "OP_WAREHOUSEORDER_0001".into(),
                source_service_path: None,
                edmx_file: "imported/op_warehouseorder_0001-7f3a91be.edmx".into(),
                fetched_at: None,
                imported_at: Some("2026-05-18T08:00:00Z".into()),
                source_url: None,
                original_filename: Some("gw_client_data_02CC7A66.xml".into()),
                sha256: "7f3a91be".repeat(8),
                size_bytes: 92_671,
                odata_version: "V4".into(),
                note: "From customer X DEV via GW_CLIENT".into(),
            },
        ];

        let original = ConfigFile {
            connections,
            offline_profiles,
            offline_services,
        };
        let s = toml::to_string_pretty(&original).unwrap();
        let back: ConfigFile = toml::from_str(&s).unwrap();

        assert_eq!(back.connections.len(), 1);
        assert!(back.connections.contains_key("DEV"));
        assert_eq!(back.offline_profiles.len(), 2);
        assert_eq!(back.offline_profiles["DEV (offline)"].source_profile, "DEV");
        assert_eq!(back.offline_profiles["Imported"].source_profile, "");
        assert_eq!(back.offline_services.len(), 2);
        let a = &back.offline_services[0];
        let b = &back.offline_services[1];
        assert_eq!(a.id, "ui_physstockprod_1-ab12cd34");
        assert_eq!(
            a.source_service_path.as_deref(),
            Some("/sap/opu/odata/sap/UI_PHYSSTOCKPROD_1")
        );
        assert!(a.imported_at.is_none());
        assert_eq!(b.id, "op_warehouseorder_0001-7f3a91be");
        assert!(b.source_service_path.is_none());
        assert!(b.fetched_at.is_none());
        assert_eq!(
            b.original_filename.as_deref(),
            Some("gw_client_data_02CC7A66.xml")
        );
    }

    #[test]
    fn config_file_backward_compatible_without_offline_tables() {
        // Existing users on alpha.3 have configs without `[offline_profiles]`
        // or `[[offline_services]]`. The `#[serde(default)]` on each field
        // should let those load unchanged. Critical for not breaking on
        // upgrade.
        let legacy = r#"
[connections.DEV]
base_url = "https://sap.example.com"
client = "100"
language = "EN"
username = "alice"
browser_sso = true
"#;
        let cfg: ConfigFile = toml::from_str(legacy).unwrap();
        assert_eq!(cfg.connections.len(), 1);
        assert!(cfg.offline_profiles.is_empty());
        assert!(cfg.offline_services.is_empty());
    }
}
