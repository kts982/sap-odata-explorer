# Changelog

All notable changes to this project are documented here. Format loosely follows [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

### Added

- **Desktop: the same query with two users, side by side.** **compare** next to a user in the `as` menu makes Run send the query once as the tab's user and once as that user. One grid holds the rows of both, matched by key:
  - Filters show the rows that are the same, that differ, or that only one user gets. Differing cells hold both values; "Different" narrows the columns to the key and what differs. Copy TSV / CSV takes the rows shown.
  - What a RAP service allows per row (`__EntityControl`, `__OperationControl`, actions) appears where it differs between the two.
  - Two pages with the same `$top` do not hold the same rows. A row on one page only is called just that, unless the other answer was complete. **Check by key** asks both users for exactly these rows and settles it. **count** is ticked for a comparison, because the total tells whether an answer is complete.
  - When SAP refuses one user, its message stands next to the rows of the other. A refused logon is sent once; after a new password only that user is asked again.
  - The HTTP inspector lists the requests of both, each with its user.
  - A comparison shows one page. For more rows, raise `$top`.

### Development

- `scripts/test-compare.mjs` covers the row matching and what may be said about a row that only one user got. It runs in CI.

## [0.3.1] — 2026-12-30

Fixes, no new features. In the desktop app, paging no longer skips rows, and results, traces and value help stay with the tab and service they belong to. `verify` stops at the first refused logon, and a query no longer reads `$metadata` first. One change for scripts: `verify --quick --json` reports `not_probed` where it reported `ok`. `connections.toml`, the offline library and keyring entries are unchanged. Binaries remain unsigned.

### Changed

- **A query no longer reads `$metadata` first.** Every Run in the desktop app and every `sap-odata run` fetched the whole document only to learn the OData version, which matters for the count and the free-text search alone. The service path tells it (`/sap/opu/odata4/…` is V4, `/sap/opu/odata/…` is V2); `$metadata` is read only for a count or search on any other path. A wrong service path is now reported as a failed query, not as a failed metadata read.
- **`verify --quick` reports sets as `not_probed`** (`NOT PROBED` in the table), not as `ok`. It sends no request to them, so it cannot say that they work. Scripts that read `status` from `verify --quick --json` have to expect the new value.

### Fixes

- **`verify` stops at the first refused logon.** When SAP answered 401 in the middle of a run, every remaining entity set sent the same credentials again, and a few refused logons lock a user (`login/fails_to_user_lock`). The remaining sets are now listed as `not_probed`; the exit code is still 1.
- **Desktop: paging no longer skips rows.** When the server returned fewer rows than `$top` without a next link, "next" went on after `$top` rows and left out the ones in between. It now continues after the last row received. "prev" goes back to the page before, also with next links whose token is not a row number, where the range was wrong and "prev" was disabled. An empty page past the end keeps the way back.
- **Desktop: what is on screen belongs to the tab, service and entity set it is shown under.**
  - Related rows (row navigation) that arrived after a tab switch opened in the other tab, titled with that tab's entity set.
  - After loading another service, the previous entity set stayed selected: Run sent its name and filter to the new service. A service that fails to load now leaves the tab on the one it had.
  - Results of a query still running appeared over the service list after "back to services".
  - The HTTP trace of a slow request replaced a newer one, or appeared after a switch to another profile.
  - Value-help mappings were remembered by their relative URL alone, so a mapping resolved on one system was used on another. Rows of a picker that was closed meanwhile could show up, and be picked, in the next one.
  - The annotation inspector could list the annotations of the service opened before.
  - "Loading…" stayed in the status bar after a switch to another tab.
  - The row panel, the SAP View warnings and the Fiori readiness badge stayed visible after a tab switch. Removing a profile left its service and query in the tab.
- **Desktop: a navigation without a target entity shows `0 row(s)`.** SAP answers 204 for it, which was reported as "invalid JSON response". The CLI prints `null` for such an answer.
- **Desktop: `$top=0` is sent.** It was dropped, so a query meant to return no rows read the whole entity set. With **count** it is now the quick way to the total, which is shown although there are no rows. A `$top` or `$skip` that is no whole number stops the query with a message.
- **Desktop: the count box is part of the query everywhere.** **URL** and **CLI** left it out, and one box served all tabs. Each tab now keeps its own.
- **Desktop: replaying a query that ran without `$top` no longer adds `$top=20`.**
- **Desktop: SAP View warnings ignore text values.** `Name eq 'Plant'` counted as a filter on the property `Plant`.

### Development

- `scripts/test-app-state.mjs` runs the real frontend modules in Node, without a browser or npm packages, against a stand-in for the page and the backend. It covers the cases above and runs in CI.

## [0.3.0] — 2026-12-08

The desktop app can run a tab's data requests as another user. The CLI stops at the first refused logon and takes a given password for a profile without a saved one, and the agent skill was rewritten against the CLI. `connections.toml` gains one optional key, `run_as_users`: 0.2.2 and older read such a file, but drop the key when they save it, so the remembered "Run as" users have to be entered again. The offline library and existing keyring entries are unchanged. Binaries remain unsigned.

### Added

- **Run as another user in the desktop app** ([#30](https://github.com/kts982/sap-odata-explorer/issues/30)). The query bar has an **as `<user>` ▾** button next to **Run**. Enter another user of the same system and client there, and this tab's data requests log on as that user: Run, `{ }`, paging, history replay, row navigation and the rows of a value-help picker. This shows what a business user gets from a service without a second profile per test user. Service search, the entity list and the entity details stay with the profile's logon, and so do the other tabs. While it is on, the button is amber, a band under the tabs names the user, the tab carries the name, and the stats line says which user the rows were read as. **CLI** copies the command with `--user`, never with the password. Each request builds its own HTTP client, so the two users never share an SAP session or its cookies. Offered for Windows SSO and Browser SSO profiles as well, where the other user still logs on with user and password.
  - The password is kept in the app's memory until it closes. **Remember password** saves it in the OS keyring under the profile and that user, and lists the user's name in `connections.toml` (`run_as_users`, a new optional key; an older version ignores it). `×` in the list forgets a user and deletes the saved password.
  - **A refused logon is not repeated.** When SAP answers 401 for the other user, the password is discarded, a saved copy included, and the next request asks for it again. Kept, it would be sent on every Run, page turn and value-help fetch, and enough failed logons lock a user (`login/fails_to_user_lock`).
  - Removing a profile deletes its remembered "Run as" passwords, in the desktop app and with `profile remove`. Pointing a profile at another system or client (`profile add`, `setup`, the edit dialog) drops them too: they are users of the system the profile pointed at before.

### Changed

- **The agent skill was checked against the CLI and rewritten** (`sap-odata skill`, `skills/sap-odata-cli/SKILL.md`). New: how to log on as another user (`--user`) without ever supplying or guessing a password, and that a logon SAP refused with 401 is never repeated; the offline library commands; how to refresh the skill from the installed CLI. The failure table quotes the CLI's actual messages and names no cause that SAP's own message does not state. `docs/CLI-REFERENCE.md` had the same stale spots (offline browsing listed as a roadmap item, the `profile list` columns, `profile add --env`) and a note on Git Bash rewriting `-s /sap/...` was added.

### Fixes

- **The 401 hint no longer names the profile for another user's logon.** With `--user BIZ_USER` a refused logon still said to check "the profile's user, password and client", although neither the profile's user nor its password was sent. The hint now says to check the user, password and client, and that the user is not locked in that client.
- **One command sends at most one refused logon.** When SAP answered 401, `services` and the lookup of a technical service name (`-s API_BUSINESS_PARTNER`) still asked the V4 catalog with the same credentials: two failed logons from one command, and enough of them lock a user (`login/fails_to_user_lock`). Both now stop at the first 401 and report it as `authentication failed: …`, no longer inside "could not fetch the service catalog" or "could not resolve service … Use a full path". A catalog failure that is not a refused logon (inactive catalog node, network) still falls through to the other catalog. The desktop app's service list and name lookup use the same code.
- **`--password` / `SAP_PASSWORD` work for a profile without a saved password.** A basic-auth profile with no password stored (`NOT SET` in `profile list`), or with a keyring entry that could not be read, failed with "no password found for profile" before the given password was looked at, although that message and `profile add` both point to `SAP_PASSWORD`. `--user BIZ_USER` with its own password was blocked the same way. The saved password is now read only when it is the one to send: no password was given and the user is the profile's own.
- **`profile test` takes `--password` / `SAP_PASSWORD`.** It resolved the profile as saved and ignored the global flags and environment variables, so a profile without a stored password could not be tested at all. It now resolves the connection like every other command, and prints the user it logs on as.
- **Three 404 hints named a command that does not run.** They said `entities -s <svc>`, which clap rejects: `-s` goes before the subcommand. The hints now say `-s <svc> entities`.
- **Desktop: a failed service search or service load shows its error legibly.** The status bar got the whole message, hint lines included, run together behind a second "Error:" (`Error: Catalog error: …`), and the results area dropped the line breaks between the message and its hint. The status bar now shows the first line, and the results area keeps the line breaks.

### Dependencies

- serde_json 1.0.157 (RUSTSEC-2026-0649, -0650, -0659). SAP's JSON responses are parsed with it.
- Tauri 2.13.0 / `@tauri-apps/api` 2.13.0 and Tailwind 4.3.5. Building the desktop app from source now needs Rust 1.92 (was 1.90); the CLI and the core crate still build on 1.88.
- url 2.5.9 (RUSTSEC-2026-0592, a stack overflow in `Url::origin()` on nested `blob:` URLs). The only call here is the proxy lookup on the profile's base URL, not on a URL from a server response.
- cookie 0.18.3 (RUSTSEC-2026-0594). The advisory is about `PrivateJar`, which this workspace does not compile in.
- toml 1.2, clap 4.6.10 and the other semver-compatible updates. `connections.toml` is written byte-for-byte as 0.2.2 wrote it.

## [0.2.2] — 2026-11-16

The desktop app can read one entity by key, and three fixes that came out of the first user reports: the Windows proxy setup script (PAC) is honoured, a 404 shows SAP's own message instead of "service not found", and `--user` no longer sends the profile's password for another user. `connections.toml`, the offline library and keyring entries are unchanged. Binaries remain unsigned.

### Added

- **Read one entity by key in the desktop app** ([#32](https://github.com/kts982/sap-odata-explorer/issues/32)). The query bar has a key field next to the entity set name: `'russellwhyte'` there sends `GET People('russellwhyte')` instead of the list read. Some services implement the read of a single entity but not of the entity set, and their data could not be shown at all. The field takes OData key syntax (`'CUST01'`, `SalesOrder='1',Item='10'`). For an entity with one string key a plain value is quoted for you, a pasted `People('russellwhyte')` works too, and for a composite key the autocomplete offers the key names still missing. With a key, only `$select` and `$expand` are sent: `$filter`, `$orderby`, top, skip and count don't apply to one entity, so they are dimmed and keep their values for when the key is cleared. **URL**, **CLI** (as `--key`), **{ }** and the history all follow the key.

### Fixes

- **The Windows proxy setup script (PAC) and "Automatically detect settings" (WPAD) are honoured** ([#29](https://github.com/kts982/sap-odata-explorer/issues/29)). Only the manual Windows proxy was read, so on a network that hands out its proxy through a PAC file the SAP host failed with "No such host is known" (os error 11001), while a browser on the same machine reached it. Windows now evaluates the script for the SAP host, the same lookup browsers use, and the answer is reused for a minute. `HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY` still win over the system settings, and a script that can't be fetched falls back to the previous behaviour. Applies to the CLI on Windows, the desktop app, and the desktop app's update check. `-v` logs the proxy the lookup picked. The README has a new [Proxy](README.md#proxy) section with the full order and limits.
- **`--user` no longer sends the profile's password for another user.** `sap-odata -p DEV --user BIZ_USER` without `--password` sent DEV's saved password for `BIZ_USER`: a failed logon on that account on every run, and enough of them lock it (`login/fails_to_user_lock`). It now asks for `--password` / `SAP_PASSWORD`; the profile's password is still used when `--user` names the profile's own user.
- **A 404 from the service shows SAP's message instead of "service not found".** Every 404 was reported as a missing service, with a hint about the service path or the V4 catalog node, and SAP's own message was dropped. SAP Gateway also answers 404 for a key that no entity has and for an unknown entity set, and its message says which: `Resource not found for segment 'I_CurrencyType'`. That message is now shown. A V4 error also lists its further messages (`SAP detail:`), because SAP puts the actual one there when the main message is only "Unspecified provider error occurred". "service not found" remains for a 404 without an OData error and for a V4 service group that is not published, which now names `/IWFND/V4_ADMIN`. In the desktop app the error keeps its line breaks, and the status bar shows its first line instead of "Query error: Query error: …".
- **The lookup pointer under an error no longer sends an exception class to SE91.** An error code like `/IWCOR/CX_OD_URI_SYNTAX_ERROR/005056A5…` is an exception class with a text id, not a message: the hint now names the class and SE24. A code that is only a text id gets no pointer.

## [0.2.1] — 2026-11-01

Fixes for macOS and Linux (saved passwords and Browser SSO sessions now persist in the Keychain / Secret Service), for 403 errors, which were reported as failed logons with an SU53 hint, and for `verify` on draft-enabled RAP services, plus trace and parser hardening and a `skill` command for coding agents. `connections.toml`, the offline library and keyring entries are unchanged. Building the CLI on Linux now also needs the D-Bus headers (`libdbus-1-dev`). Binaries remain unsigned.

### Added

- `sap-odata skill [--save DIR]` prints the agent skill bundled with the installed CLI, or writes it to `DIR/SKILL.md`. The skill used to be reachable only from a repo checkout, so `cargo install`, winget and scoop users had no copy, and none that matched their version. `--save` writes UTF-8, which matters on Windows PowerShell 5.1, where `>` writes UTF-16. The idea comes from the [Liu-Hsin/sap-odata-explorer](https://github.com/Liu-Hsin/sap-odata-explorer) fork, which added a `skill` command first.

### Security

- **The HTTP trace scrubs the session cookies.** reqwest adds the cookie jar (`MYSAPSSO2`, `SAP_SESSIONID_*`) after the trace captured the request headers, so those values were never on the scrub list for response-body previews. A body echoing a logon ticket would have shown it in `-v` output and the desktop request log. The trace now also shows which cookies went out (names only, values redacted), which an SSO trace was missing. Bare cookie values are scrubbed too, not just `name=value` pairs.
- **Offline-library errors no longer show the Windows user name.** They printed canonical paths such as `\\?\C:\Users\<name>\AppData\…`; the home directory now shows as `~` and the `\\?\` prefix is gone, so errors are safe to paste into an issue or screenshot.
- **A response body is capped at 512 MB** instead of being buffered whatever its size: a server or proxy that never stops sending could exhaust memory (the read timeout resets on every chunk). `SAP_ODATA_MAX_RESPONSE_MB` raises the cap, `0` removes it.

### Fixes

- **Passwords and Browser SSO sessions persist on macOS and Linux.** Only the Windows credential store was compiled in, so other platforms used the keyring crate's in-memory stand-in: `profile add` reported the password as stored, and it was gone on the next run. macOS now uses the Keychain and Linux the Secret Service (GNOME Keyring, KWallet). A build with no credential store refuses the write and points to `--plaintext`, instead of claiming success. Building on Linux now also needs the D-Bus headers (`libdbus-1-dev`); see the README.
- The CLI's "could not store password in OS keyring" error printed a run of stray spaces in the middle of its `--plaintext` hint.
- **A 403 is no longer reported as "authentication failed" with an SU53 hint.** SAP answers 403 for more than missing authorizations, and its message says which. A RAP service refuses a direct read of `I_DraftAdministrativeData` with 403 for every user, SAP_ALL included, while the same data reads fine through `$expand`. A 403 now shows SAP's message with a pointer to that message (SE91) or exception class (SE24), and no hint names a cause SAP didn't state. 401 is still "authentication failed", now with a logon-focused hint.
- **`verify` skips entity sets the service marks as readable only through navigation** (V2 `sap:addressable="false"`, V4 `Capabilities.ReadRestrictions` `Readable=false`): listed as SKIP / `"skipped"` instead of failing every draft-enabled RAP service. FAIL notes now include SAP's message, not just the HTTP status.
- `services --json` fills `version` for V2 services. SAP Gateway sends `TechnicalServiceVersion` as a number, which was read as a missing string, so the field was empty for every V2 service.

### Dependencies

- reqwest 0.13. TLS is unchanged: still the operating system's TLS stack (SChannel on Windows, so certificates from the Windows store keep working) and HTTP/1.1 over TLS, which Windows SSO (Negotiate) needs. reqwest 0.13 would otherwise switch to rustls and negotiate HTTP/2.
- rustls 0.23.46 (RUSTSEC-2026-0347, -0348, -0349), Tauri 2.12.5 / `@tauri-apps/api` 2.12.4, and all other semver-compatible updates.
- roxmltree 0.21.2: a deeply nested XML document no longer overflows the parser's stack (it parsed element content recursively), which matters for EDMX files imported into the offline library; consecutive text nodes no longer merge in quadratic time. Parsed metadata is unchanged.
- toml 1.1. `connections.toml` is written byte-for-byte as before and still reads in 0.2.0.

## [0.2.0] — 2026-10-01

Correctness and security fixes from a full code review, plus desktop ergonomics: autocomplete in the query fields, paging and counts, row detail with navigation drill-down, persistent history, environment labels, a bundled sample service, and offline-bucket browsing from the CLI. `connections.toml` and the offline library layout are unchanged; session caches saved by 0.1.0 still load. Binaries remain unsigned.

### Security

- **`sap-odata --help` no longer prints credential values.** With `SAP_PASSWORD` / `SAP_USER` exported (the documented CI setup), help output showed `[env: SAP_PASSWORD=<value>]` — straight into CI logs or agent transcripts. Help still names the variables.
- **Deleting an offline bucket can no longer delete another bucket's files.** Bucket directories are lossy slugs, so `DEV (offline)` / `Dev (offline)` — or any two non-Latin names — shared one directory, and bucket delete removed it recursively. Delete now removes only files indexed to the bucket, then the directory if empty.
- The unused, path-based `import_edmx_file` desktop IPC command (it could read any file path) is removed; imports go through `import_edmx_bytes`.

### Fixes — CLI output contract (scripts and AI agents)

- Logs go to **stderr**: `-v … --json` (and any warning) no longer puts log lines in front of the JSON.
- `services` **exits non-zero** when every catalog request failed (401, expired session, DNS, 403) instead of printing `[]` / "No services found." with exit 0.
- `--json` now works on `profile list` (auth mode and password source, never the password), `profile where` and `alias list`; `functions --json` prints `[]` instead of text when a service has none. `profile list` shows the language column.
- `build --count` emits `$count=true` for V4 services (it always emitted the V2 `$inlinecount`).
- `-p DEV offline list` explains that the global `-p` fills the offline commands' `--profile` and lists the existing buckets, instead of a bare "not found".
- `profile add` re-runs keep `insecure_tls`, keep a plaintext password when no new one is given, keep Browser SSO mode when run without credentials, write the keyring only when a password is given (it wrote an empty one and claimed it was stored), and remove the keyring entry an auth-mode or username change orphans. The desktop edit dialog gets the same fixes.
- `sap-odata.exe` carries a Windows version resource (it reported 0.0.0.0).

### Fixes — SAP protocol

- **V4 error messages are shown.** Only the V2 envelope (`error.message.value`) was read, so every V4 error lost SAP's message text.
- **Requests time out** instead of hanging forever: 30 s to connect, 300 s of silence while waiting for or reading a response (resets on every chunk). `SAP_ODATA_READ_TIMEOUT_SECS` changes it; `0` disables it. Transport errors now name their cause (connection refused, DNS, TLS).
- **Namespaced V4 services resolve by name** (`-s /IWBEP/TEA`): the expanded catalog's URL is used, and the per-group lookup percent-encodes the id.
- SAP's **403 "No service found for namespace …"** is reported as a wrong path / unregistered service with a matching hint, not as an authorization failure ("check password / SU53").
- A `--language` override (or `SAP_LANGUAGE`, or editing only a profile's language) **no longer discards the persisted Browser SSO session** — language doesn't affect session validity.
- Browser SSO sessions are stored as raw bytes, nearly **tripling the cookie capacity** of the Windows credential store (~960 → 2560 compressed bytes); sessions saved by 0.1.0 still load. When saving the session fails, the desktop sign-in says so instead of silently reporting success.
- Connected-profile writes (profile / alias add and remove, setup wizard, desktop profile dialog) **take the offline store's lock** and replace only the connections table, so they can't drop or resurrect offline-library entries written meanwhile.
- `services -v` can no longer panic on multi-byte catalog text.
- V4 `$search` terms the user already put in quotes are no longer quoted twice (`""red car""` → 400).

### Fixes — Fiori-readiness lint

- Navigation paths (`_TravelEnterpriseVH/TripTypeEnterpriseName`, `author/name`) are no longer reported as dangling references by the integrity rules — false warnings that failed `lint --fail-on warn`.
- `UI.LineItem` keeps `DataFieldWithUrl` / `WithIntentBasedNavigation` / `WithNavigationPath` / `WithAction` columns (only `DataFieldFor*` are not columns).
- An entity-level `UI.TextArrangement` applies only to properties with a `Common.Text`, so `text_arrangement_lonely` no longer flags the description columns themselves.

### Fixes — Metadata parsing

- Annotation targets written with a **full or multi-part namespace** (CAP-style `my.app.CatalogService.Books`, or the full namespace although the schema declares an alias) were silently dropped — HeaderInfo, LineItem, Text and friends lost, lint reporting false misses. Targets are now resolved by stripping the qualifier up to the last dot of the first path segment.
- Annotations in a schema that comes **before** the schema defining the types are no longer dropped (annotations are applied after every schema's model is parsed), and the primary namespace is the model schema's.
- **Entity type inheritance** (`BaseType`): derived types now show the inherited key, properties and navigation properties (with their annotations), instead of an empty key and only their own columns.
- **V2 `<Annotations>` blocks are read.** SAP V2 services carry vocabulary annotations (Capabilities restrictions, Measures, …) in `<Annotations>` blocks next to the inline `sap:*` attributes; they were ignored entirely. They now go through the same typed pass as V4 and show in the annotation inspector.

### Fixes — Desktop app

- **Stale responses no longer win.** A slower, older response could render into the same tab: a catalog from the previous profile after a profile switch, rows from the previous entity set, or an earlier run overwriting a re-run.
- **Filter literals follow the OData version and type.** GUID / DateTime / DateTimeOffset / Date / TimeOfDay / Time literals are written per V2 or V4 (e.g. `datetimeoffset'…'` vs bare), from what the user typed or from raw result values (`/Date(…)/`). Click-to-filter on a result cell used to always write a quoted string (`Qty eq '5'` → 400); the filter bar's "contains" becomes `substringof` on V2; value-help constants keep NUMC-style codes quoted.
- Pasted service paths get their **OData version from `$metadata`** (and the V2/V4 badge).
- Entity details no longer leak across context: history replay into another entity set re-describes it, replay into another service is refused with a message, a profile switch clears them. Toggling SAP View re-renders the results grid.

### New — Desktop app

- **Autocomplete in the query bar** from the entity's metadata: property names in `$select` / `$orderby` (then asc / desc), navigation properties in `$expand`, and in `$filter` properties and functions, then operators after a property, then `and` / `or` after a value.
- **Paging and totals.** An opt-in **count** checkbox asks for the total; the stats bar shows `rows 21–40 of 1,843` with **prev / next**. Next follows the server's `$skiptoken` when it pages on its own (V4 services return 100 rows plus a next link when no `$top` is given), else steps `$skip` by `$top`.
- **Row details and drill-down.** The ↗ button on a result row shows it as a list (field, value, label, type) and offers the entity's navigation properties — one click loads `EntitySet(key)/Navigation` for that row.
- **Environment labels.** Mark a profile DEV / QAS / PRD (profile dialog, or `profile add --env`). PRD profiles get a red band and tab edge in the desktop app (QAS amber), are tagged in the profile picker, and the CLI notes `'<profile>' is a production (PRD) system` on stderr; `profile list` shows the label.
- **Query history survives restarts** and follows the service: the last 50 queries per profile and service (parameters only, never results), re-runs of the same query refresh their entry, and ★ pins a query so it stays.
- **copy TSV / copy CSV** in the stats bar copy the current rows — TSV pastes straight into Excel. Nested values become JSON; fields with delimiters, quotes or line breaks are quoted.
- **Try the sample service.** The start screen offers a bundled, synthetic V4 service (warehouse orders, tasks, a value help) imported into a `Sample` offline bucket — SAP View, the annotation inspector, Fiori readiness, the filter bar and autocomplete all work without an SAP connection.
- **copy for AI** in the entity-details header copies the entity as compact markdown — keys, properties with types, labels and notes (key, required in filter, value help, text / unit companions, …), navigations, LineItem / selection fields / sort, capability limits and lint findings — for an AI chat or a ticket.
- **Favorite any loaded service**, including one opened by pasting its path — the ☆ in the service path bar. Customers without the V4 catalog published no longer re-paste the path every session.
- **CLI** button next to **URL**: copies the current query as a `sap-odata … run …` command (quoted for Bash and PowerShell) — for scripts or an AI agent.
- **collapse** in the entity-details header folds the property tables away to give the results room (remembered per tab).
- The status bar shows the **version**; clicking it checks GitHub for a newer release (user-initiated only — no telemetry). **Feedback** opens the GitHub issue chooser.

### New — CLI

- **Browse offline buckets from the CLI.** `-p "<bucket>"` makes `entities`, `describe`, `functions`, `annotations`, `lint` and `metadata` read the cached EDMX — no SAP system needed (`-s` takes the service id or label); `services` lists the bucket. Network commands are refused with a clear message. Agents no longer have to parse the cached XML themselves.

### New — Configuration

- `SAP_ODATA_CONFIG_DIR` pins the config directory (connections + offline library), ahead of the portable and OS-default locations.

### Build / CI

- Declared and CI-tested minimum Rust versions: **1.88** for core + CLI (new `msrv` job), **1.90** for the desktop app. The README's "1.85+" was never true.
- New CLI output-contract tests (the compiled binary against an isolated config dir), catalog resolution tests, and `scripts/test-odata-literals.mjs` (CI-gated).
- Dependencies: Tauri 2.12, comfy-table 8, dialoguer 0.12 (plus the monthly minor/patch round).

## [0.1.0] — 2026-07-05

**First non-prerelease release.** The interfaces that alpha.1–alpha.4 iterated on — CLI command surface, `connections.toml` schema, offline library layout, `parse_metadata` — are now treated as stable within 0.1.x. Binaries remain unsigned (SmartScreen warning documented in the README); the new package-manager channels below don't depend on signing.

### New — Distribution channels

- **crates.io**: `cargo install sap-odata-cli` builds the CLI from source on any OS with Rust 1.85+ — no SmartScreen, no binary trust question. The shared engine is published alongside as `sap-odata-core`.
- **Scoop (Windows)**: `scoop bucket add kts982 https://github.com/kts982/scoop-bucket`, then `scoop install sap-odata` (CLI) or `scoop install sap-odata-explorer` (desktop portable).
- **winget**: submission of the MSI as `kts982.SAPODataExplorer` (available once the winget-pkgs PR is merged; the README gains the install line then).

### New — Offline library polish

- **Per-service delete in the sidebar**: rows in an offline bucket get a `✕` affordance that removes one cached service (confirmation + status-bar result). Closes the GUI-vs-CLI parity gap with `offline delete --service-id`; the bucket itself is kept — bucket removal stays on the profile **−** button.
- **Save-offline options modal**: the header "Save offline" button now opens a small modal offering target-bucket / label / note overrides before capture. Submitting with everything blank matches the old one-click behavior (backend defaults: bucket `<connected> (offline)`, label derived from Schema Namespace).
- **Boot-time integrity sweep**: at desktop-app startup, a background thread reconciles the offline index against the files on disk and logs orphaned EDMX files and missing-file services (warn level). Non-destructive — the sweep reports, nothing is deleted.

### Fixes

- **`connections.toml` writes are now crash-safe**: `save_config` routes through the offline store's atomic temp-file + rename + parent-dir-sync helper instead of a truncate-in-place write, so a crash mid-save can no longer leave a torn config. (The offline transaction paths already wrote atomically; this closes the connected-profile / CLI / portable-init paths.)

### Security / CI

- **Dependency advisory fix**: transitive `quick-xml` 0.38.4 (via `plist` → `tauri`, macOS-target-only — not compiled into Windows binaries) carried two DoS advisories (RUSTSEC-2026-0194/0195); bumped `plist` to 1.10 which pulls the patched 0.41.
- **Weekly scheduled `cargo audit` run** (+ manual dispatch) so RustSec advisories are caught during idle periods, not only on push.

### Internals

- crates.io publish metadata on `sap-odata-core` / `sap-odata-cli`; the desktop app crate is marked `publish = false`.

## [0.1.0-alpha.4] — 2026-05-19

**Headline:** offline EDMX library — capture `$metadata` from a connected SAP system or import an EDMX file from disk, then browse it in the same desktop UI without any network connection. Designed as a route-around for the unsigned-exe install friction at customer sites: someone with `curl` / `/IWFND/GW_CLIENT` / browser access can pull a `$metadata` document and hand it to a consultant running the explorer on their own laptop.

Also: CLI ergonomics polish, a dedicated service-health subcommand, a centralised error-hint layer used by both surfaces, profile edit-in-place, and a V4-catalog-miss workaround hint.

### New — Offline mode

- **"Save offline" button (desktop)** captures the bytes of a connected service's `$metadata` to the offline library under a `<NAME> (offline)` bucket attributed to the source system. Same atomic-write discipline as the rest of the config: temp file + rename + parent-dir sync, cross-process lockfile, content-hash-verified byte-identical skip on re-save.
- **"Import EDMX" modal (desktop)** accepts files from any reasonable source — SAP API Hub `.edmx`, `/IWFND/GW_CLIENT` "Save Response" `.xml`, browser save-as on `<base>/$metadata`, `curl > out.xml`. Validated through an 11-step pipeline before persistence: size cap, gzip / HTTP-headers sniff, BOM strip, byte-level XXE scan (DOCTYPE / ENTITY), UTF-8 decode, wrong-root classification (HTML login page → friendly hint, Atom service doc, OData error envelope), XML parse, EDMX root + namespace check, Schema presence.
- **`OFFLINE` badge in the profile picker** with source-system attribution ("DEV (offline) — from DEV" / "Imported — imports"). Run / query / value-help buttons disabled for offline profiles (UI gating mirrors backend `assert_network_allowed`).
- **CLI parity:** `sap-odata offline save`, `offline import <FILE>`, `offline list [--profile NAME]`, `offline delete --profile NAME [--service-id ID]`. All four work without any configured profile — useful for receiving a hand-carried EDMX file on a fresh consultant laptop.
- **Label auto-derivation** from `Schema Namespace`. V4 SAP services (`com.sap.gateway.srvd.*` and `srvd_a2x` family) render as `<SVC>_<N>` with leading zeros stripped (e.g. `com.sap.gateway.srvd_a2x.api_warehouse_order_task_2.v0001` → `API_WAREHOUSE_ORDER_TASK_2_1` — the canonical name a consultant sees in SEGW / `/IWFND/MAINT_SERVICE`). V2 services use the trailing dot-segment; URL-shaped or non-ASCII namespaces fall through to the filename stem.
- **Global name uniqueness** across `connections` + `offline_profiles` enforced at every add path (desktop add-profile modal, CLI `profile add`, CLI `setup` wizard, path-A save, path-B import) plus at dispatch time (`MetadataSource::resolve` fails closed on collision) so the no-network guarantee is closed at the boundary, not just the entry points.
- **TOML schema extensions:** `[offline_profiles.*]` (bucket metadata) and `[[offline_services]]` (one row per cached service with `id`, `label`, `source_service_path`, `edmx_file`, `sha256`, `size_bytes`, `odata_version`, attribution timestamps, optional note). Backward-compatible with pre-offline `connections.toml` (every field defaults).
- **Storage layout** — `{config}/offline/<slug(profile)>/<service_id>.edmx` where `service_id` is `<slug(label)>-<8-hex>`. Hash-suffixed filenames are tool-generated; no raw user input flows into a filename component except via the slugifier. Path-traversal safety via `safe_join_under` (syntactic) + `canonicalize_under` (runtime symlink/reparse-point boundary check with strict-descendancy).
- **`userinfo` (`user:pass@host`) stripped from `source_url` at save time** so consultant credentials never land in an offline-pack hand-carried to a peer.

### New — Other

- **Profile edit (desktop)**: pencil button next to the profile dropdown opens the existing add-profile modal in edit mode. URL, password, auth mode, language, and the Kerberos-delegation toggle are editable; profile name and basic-auth username are intentionally locked (both feed the OS keyring entry key, so changing them requires delete + re-add). Blank password keeps the existing keyring entry.
- **V4 catalog-miss UX hint (desktop)**: when the V4 ServiceGroups catalog returns 403/404 (common on customer systems where the `/IWFND/CONFIG` V4 SICF node isn't active), the sidebar shows an amber footer pointing to the paste-full-path workaround (`/sap/opu/odata4/...`). Pasted paths already bypass the catalog via the existing `isServicePath` shortcut; the hint is purely educational.
- **`verify` subcommand (CLI)**: `sap-odata verify <service>` issues a small `$top` GET against each entity set in a service and prints an OK/FAIL table with row counts. Exit code reflects whether any probe failed — designed as a CI- and agent-friendly health check after a backend change. Flags: `--quick` (list only), `--top N`, `--json`. SAP V4 framework sets (`SAP__*`, `__*` prefixes) are skipped.
- **`--in PROP V1 V2 ...` filter shortcut (CLI)** on `run` / `build`: expands to `(PROP eq 'V1' or PROP eq 'V2' or ...)`. Combines with `--filter` via AND-wrapped parens, preserving operator precedence. Apostrophes inside values are doubled per the OData spec (`O'Brien` → `'O''Brien'`) before URL-encoding. Saves PowerShell-escaping pain when filtering against a small enumerated set.
- **Centralised `response_hint`** covering common SAP failure shapes — used by both CLI and desktop surfaces so error text stays consistent. New cases: 404 on a V4 path names the three actionable causes (wrong service path / wrong entity set / unpublished V4 SICF node); 404 on V2 appends "use `entities -s <svc>` to list valid sets"; 401/403 on Browser SSO points to `signout`; 401/403 on basic mentions SU53 for missing authorisations; 4xx responses with a parseable SAP error code in the OData envelope suggest an SE91 lookup (placeholder `/0` codes filtered out).
- **Service-resolution banner now goes to stderr** instead of stdout, so `sap-odata -s SVC metadata > out.xml` captures clean XML without the "Resolving..." preamble. Mirrored in `CLI-REFERENCE.md`.

### Fixes

- `verify --verbose` no longer drops the HTTP trace on FAIL — `cmd_verify` was using `std::process::exit(1)` which bypassed the post-command trace emitter; switched to `anyhow::bail!` so the trace fires before the error propagates (precisely when it's most useful).
- `build --json` was documented to emit a JSON string but always printed plain text. Now honors `--json`.
- `extract_sap_error_code` walks past placeholder `/0` entries at both the top level and nested `errordetails`. SAP sometimes emits a leading `/0` warm-up entry followed by the real code (e.g. `SY/530`); the previous `.first()` returned the placeholder and produced unhelpful suggestions.
- Browser-SSO HTML-fallback (the common expired-session shape on SAP/IdP gateways) didn't route through `response_hint`, so the `signout <profile>` pointer never fired for that path. Hardcoded messages now mention `signout` whether the failure surfaces as 401/403 or HTML interception.

### Docs

- **README Installation table** enumerates the five release assets (MSI / NSIS / portable GUI / CLI / SHA256SUMS) with one-line "when to use" guidance per file, including the locked-down-environment framing for the portable GUI exe.
- **`docs/RELEASE-CHECKLIST.md`** documents the five-asset contract and references `scripts/stage-release-assets.mjs` for the portable rename + checksum regeneration.
- **README "Config location" section** under "Build from source" makes the `connections.toml` paths discoverable independently of the desktop quick-start, since the CLI and desktop app share the same file.
- **README Quick-start** mentions the `✎` (edit) / `−` (remove) buttons and the V4 paste-full-path workaround.

### Dev tooling

- `tauri-app/src-tauri/tauri.conf.json`: `beforeDevCommand` changed from `npm run css` to `npm run dev` so `cargo tauri dev` boots the static server on `:1420` itself instead of hanging on "Waiting for your frontend dev server...".
- `scripts/stage-release-assets.mjs`: copies build artifacts into `dist/v<tag>/` under the canonical filenames the README references, handles the `sap-odata-explorer-app.exe` → `SAP-OData-Explorer_<ver>_portable.exe` rename, and writes `SHA256SUMS.txt` over the final names in one shot.

### Tests

- `client::tests` covering each new `response_hint` branch (V4 404, V2 404 hint append, basic 401/403 SU53 mention, Browser SSO signout pointer, SAP-error-code SE91 suggestion).
- Regression test for `extract_sap_error_code` walking past placeholder `/0` entries.

### Internals

- `get_services` Tauri command now returns `{ services, warnings }` instead of a bare service list, so per-version catalog warnings (e.g. "V4 catalog: 403 Forbidden") surface to the renderer instead of being dropped.
- `ProfileInfo` gains `language` + `sso_delegate` so the edit modal can prefill without silently regressing those fields on save.

## [0.1.0-alpha.2] — 2026-05-07

Second public alpha. Adds the Fiori-readiness footer popup + the SAP V4 system-field filter, wraps the post-alpha.1 security/correctness hardening (CSP `style-src` tightening, XSS attribute-context coverage, structured keyring errors, entity-key encoding), and ships local fonts that actually decode. Interfaces may still change.

### New

- **Fiori readiness moved to a footer popup.** Used to render at the bottom of the describe panel whenever SAP View was on. Now a severity-tinted pill (`Fiori N miss` / `Fiori N warn` / `Fiori X pass`) next to the annotations badge, opening a modal with the same category-grouped findings and ABAP CDS hints. Tone is driven by the worst severity present.
- **SAP V4 system fields hidden** from the entity-set picker, the describe property tables, and the results grid. The reserved `SAP__` / `__` double-underscore prefix family (`SAP__Messages`, `__OperationControl`, `SAP__Currencies`, ...) is V4 framework noise, not part of the data model. Same filter mirrored in the CLI's `entities` / `describe` / `run` table output. `--json` is intentionally untouched on every command so scripted consumers see raw service truth; `lint` and `annotations` are also unchanged (inspection commands by design).
- **Lint output polish**: `--lint-profile <list-report|object-page|value-help|analytical|transactional>` override (renamed from `--profile` to avoid colliding with the global connection-profile flag), `--fail-on <warn|miss>` for CI use, top-level `detected_profile` in JSON output, two new consistency rules.
- **Structured keyring read errors** surfaced to CLI/Tauri user text. Distinguishes "no password stored", "keyring backend unavailable / locked", and "credential corrupted" so the user knows whether to unlock the OS credential store vs. re-add the profile.
- **Copy-row column moved to the front** of the results grid (admin-table convention).

### Fixes

- **Entity key-path encoding**: `ODataQuery::build()` percent-encodes path-unsafe characters in the key segment (spaces, slashes, OData-quoted apostrophes). Composite keys keep their delimiters intact. CLI key syntax is unchanged.
- **CLI `profile list` Browser SSO row**: was shadowed by the basic-auth credential branch in some cases; now branches on Browser SSO first so the password column reads `browser SSO` instead of `none`.
- **Local fonts**: `tauri-app/src/fonts/*.woff2` had been Google "Error 404 (Not Found)" HTML pages saved with a `.woff2` extension since the fonts dir first landed (1.6 KB each, magic bytes `<!DO`). Browser fetched them silently, OTS rejected them, fell back to system fonts. Replaced with the canonical variable-weight woff2 binaries from `@fontsource-variable` (DM Sans + JetBrains Mono). Strict CSP posture preserved — fonts stay self-hosted.
- **Add-profile dialog a11y**: seven `<label>` tags lacked `for=` association with their inputs. Added explicit associations.

### Security

- **CSP `style-src` no longer carries `'unsafe-inline'`.** The 432-line inline app stylesheet and `@font-face` block were externalised from `index.html` into `input.css` (compiled by Tailwind v4 into the existing `style.css`); three inline `style="..."` attributes were converted to utility classes. The Tauri WebView CSP is now `default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; connect-src ipc: http://ipc.localhost`. CSSOM property setters (`el.style.foo = ...`) are not gated by `style-src` and continue to work; only inline `<style>`, `style="..."`, and string-parsed `cssText` are blocked, none of which exist in the codebase.
- **`safeHtml` now covers HTML-attribute context**, not only element-text. `escapeHtml` was extended to handle attribute-quote characters, and the renderers were audited so any value interpolated into a `class="…"` / `data-…="…"` / `title="…"` slot is escaped. CI gate (`scripts/lint-innerhtml.mjs`) now also rejects unescaped attribute interpolations.
- **Malicious-metadata escaping fixtures** pin the parser/renderer boundary contract: the metadata parser keeps untrusted strings (entity names, labels, annotation values) as raw data, and the renderer is responsible for escaping via `safeHtml` / `escapeHtml`. Fixtures cover HTML-shaped payloads in label, annotation, entity-name, and property-name slots.
- **Redaction**: `Authorization`, `Cookie`, `X-CSRF-Token`, and SAP password values are scrubbed from the HTTP trace inspector, including body-preview echo defense (a server reflecting a header value back in the response body no longer leaks the secret). 13 redaction tests across two layers.
- **Existing CSP work preserved**: `script-src 'self'` (no `'unsafe-inline'`); `withGlobalTauri: false`; the Tauri API is loaded as a vendored ES module from `tauri-app/src/vendor/tauri-core.js`. IPC capability scoped to the `main` window only.
- **Central XSS sanitiser**: `safeHtml` tagged-template helper auto-escapes every `${...}` interpolation; `raw()` opt-out is keyed by a closure-private `Symbol` so JSON-shaped payloads can't forge a marker.
- **Fail-closed keyring writes** with explicit user confirmation before any plaintext fallback (signalled via `KEYRING_FAILED:` prefix from the backend).

### Tests

- Focused lint regressions for previously under-specified rules (list-report / object-page profile behavior, `selection_hidden`, `value_list_no_out`, `selection_non_filterable`) and stable finding ordering.
- Integration-test corpus (now 158 tests across the workspace) covering V4 CSDL annotations, V2 EDMX `sap:*` attributes, CSRF roundtrip, Browser SSO redirect detection, error-envelope edge cases, malformed XML, composite keys, and a synthetic 1500-entity perf-regression test (`#[ignore]`'d by default).

### CI / Build

- **Clippy is a hard gate**: `cargo clippy --workspace --all-targets -- -D warnings`.
- **Workspace tests**: `cargo test --workspace` (covers core + CLI + the Tauri-app crate).
- **Tauri build gated**: CI compiles the desktop app on `ubuntu-latest` and `windows-latest` (`npx tauri build --ci --no-bundle`).
- **innerHTML lint**: required gate; auto-discovers every `tauri-app/src/**/*.js` so new modules don't escape coverage. Now also covers attribute-context interpolations.

### Internal

- Lint evaluator body split out of `mod.rs` into `lint/rules.rs` and grouped by category (identity, list-report, filtering, fields, consistency, integrity, capabilities). Output ordering is preserved by the focused regression tests above.
- 432-line inline app stylesheet + two `@font-face` blocks moved out of `index.html` into `input.css` (compiled to `style.css` via Tailwind v4).
- Frontend Fiori-readiness renderer split into a footer-pill renderer + a modal-content renderer, replacing the older inline panel layout.
- (Carry-forward) `crates/core/src/metadata.rs` split into `metadata/{mod,model,annotations}.rs`; `crates/core/src/lint.rs` split into `lint/{mod,types,profile,rules}.rs`; `tauri-app/src/app.js` split into 21 focused ES modules.

### Known limitations

- Binaries remain **unsigned** — Windows SmartScreen will show an "unrecognized app" warning on first launch. Code-signing path is documented but cert-gated.
- Manual Browser SSO validation on Azure AD + SAP IAS / Okta / ADFS is still pending real-landscape access; the unit-tested behaviour has not yet been field-tested across the full IdP matrix.
- Windows-only release artifacts; Linux/macOS builds remain source-only for this alpha.

## [0.1.0-alpha.1] — 2026-04-24

First public alpha. Interfaces may still change — feedback welcome via GitHub issues.

### What's in this release

- **SAP OData V2 and V4 client** with SAP Gateway catalog discovery, metadata browsing, and an interactive query builder (`$select` / `$expand` / `$filter` / `$orderby` / `$top` / `$skip`).
- **Three authentication modes:** Basic (passwords stored in the OS keyring; fails closed on keyring errors), Windows SSO via SPNEGO/Kerberos, and Browser SSO for SAML / Azure AD / SAP IAS flows with session persistence.
- **SAP View overlay** — reads SAP/UI5 annotations and renders the explorer the way a Fiori app would: Fiori-ordered columns with TextArrangement, `Common.Text` description folding, `UI.SelectionFields` filter chips, `UI.PresentationVariant` / `UI.SelectionVariant` one-click buttons, `Common.ValueList` F4 pickers (including the S/4HANA `ValueListReferences` pattern), `Capabilities.*` restriction validation.
- **Fiori-readiness linter** — `sap-odata lint` and the desktop describe panel. Profile-aware (list-report / object-page / value-help / analytical / transactional), catches dangling `Path` references, emits ABAP CDS fix hints on actionable findings.
- **CLI:** interactive setup wizard, connection profiles, aliases, services / describe / run / build (dry-run) / metadata / lint / annotations.
- **Desktop app (Tauri 2):** multi-tab workspace, favorites & history, per-tab HTTP inspector with copy-as-curl. CSP locked to local assets and IPC; IPC capability scoped to the `main` window only.

### Known limitations

- Binaries are **unsigned** — Windows SmartScreen will show an "unrecognized app" warning.
- Auth validated on some Azure AD configurations; SAP IAS, Okta, and ADFS still to validate.
- CI builds on Windows and Linux; macOS builds are source-only for now.
- 77 clippy style warnings remain (style, not correctness) — tracked for cleanup.

### Security

- `cargo audit` green (0 vulnerabilities) and runs in CI on every push.
- Disclosure process: see [SECURITY.md](SECURITY.md).
