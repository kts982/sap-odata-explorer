# CLI reference

Full command reference for `sap-odata`. For a quick start, see the [main README](../README.md#cli).

- [Global flags](#global-flags)
- [Environment variables](#environment-variables)
- [Service path resolution](#service-path-resolution)
- [Output formats](#output-formats)
- [Commands](#commands)
  - [`setup`](#setup)
  - [`profile`](#profile)
  - [`alias`](#alias)
  - [`services`](#services)
  - [`entities`](#entities)
  - [`describe`](#describe)
  - [`functions`](#functions)
  - [`build`](#build)
  - [`run`](#run)
  - [`metadata`](#metadata)
  - [`lint`](#lint)
  - [`annotations`](#annotations)
  - [`verify`](#verify)
  - [`offline`](#offline)
  - [`signout`](#signout)
  - [`skill`](#skill)
- [HTTP trace (`--verbose`)](#http-trace---verbose)
- [Configuration file](#configuration-file)
- [Troubleshooting](#troubleshooting)

All examples use fictional hostnames like `sap-dev.example.com` paired with real SAP standard service paths (`API_BUSINESS_PARTNER`, `API_SALES_ORDER_SRV`, etc.) so you can translate them directly to your system.

## Global flags

`--profile`/`-p`, `--json` and `--verbose`/`-v` work in any position. The
connection flags (`--service`/`-s`, `--url`, `--client`, `--language`,
`--user`, `--password`) go **before** the subcommand —
`sap-odata -s X entities`, not `sap-odata entities -s X`.

| Flag | Short | Environment | Purpose |
|---|---|---|---|
| `--profile` | `-p` | — | Connection profile name from `connections.toml` |
| `--service` | `-s` | — | OData service path or alias (see [resolution rules](#service-path-resolution)) |
| `--url` | | `SAP_BASE_URL` | Override the SAP base URL |
| `--client` | | `SAP_CLIENT` | Override the `sap-client` value |
| `--language` | | `SAP_LANGUAGE` | Override the `sap-language` value |
| `--user` | | `SAP_USER` | Basic-auth username |
| `--password` | | `SAP_PASSWORD` | Basic-auth password |
| `--json` | | — | Emit JSON instead of a rendered table |
| `--verbose` | `-v` | — | Enable debug logs and print the full HTTP trace to stderr after the command runs |

CLI flags override environment variables, which override profile values.
A `--user` other than the profile's user needs `--password` (or
`SAP_PASSWORD`) as well: the profile's saved password is only sent for the
profile's own user, never for another user, where it would count as a
failed logon. To run a request as a business user with a developer profile:

```bash
SAP_PASSWORD='***' sap-odata -p DEV --user BIZ_USER -s API_BUSINESS_PARTNER run A_BusinessPartner --top 5
```

A password given this way is all a basic-auth profile needs: the saved one is
only looked up when no password is given and the user is the profile's own.
So a profile with no password stored (`NOT SET` in `profile list`), or one
whose keyring entry cannot be read, works with `--password` / `SAP_PASSWORD`.

## Environment variables

The env-var names above mirror the SAP-client conventions. They're useful for CI jobs or quick one-offs that shouldn't touch a profile:

```bash
export SAP_BASE_URL="https://sap-dev.example.com:44301"
export SAP_CLIENT="100"
export SAP_USER="DEVELOPER"
export SAP_PASSWORD="..."

sap-odata services -f business_partner
```

`--help` lists `SAP_USER` / `SAP_PASSWORD` by name but never prints their values.

`SAP_ODATA_CONFIG_DIR` pins the directory that holds `connections.toml` and the offline library. It takes precedence over both the portable location and the OS default (see [Config location](../README.md#config-location)) — handy for CI or for keeping separate configs side by side:

```bash
SAP_ODATA_CONFIG_DIR=./ci-config sap-odata offline list
```

Requests time out instead of hanging: 30 s to connect, and 300 s of silence while waiting for (or reading) a response. The read timeout resets on every chunk received, so large downloads that keep streaming are not cut off. `SAP_ODATA_READ_TIMEOUT_SECS` changes it (`0` disables it) — e.g. for a system with a raised ICM processing timeout. The desktop app honours the same variable.

A single response body is capped at 512 MB, far above any real `$metadata` or result page, so a server or proxy that never stops sending can't exhaust memory. A response over the cap fails with a message naming `SAP_ODATA_MAX_RESPONSE_MB`, which raises it (`0` removes it); for a deliberate bulk read, `--top` / `--select` / a filter usually serve better. The desktop app honours the same variable.

Proxy: `HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY` / `NO_PROXY` override the system proxy settings, which on Windows include a setup script (PAC) or auto-detection (WPAD). See [Proxy](../README.md#proxy) for the full order and limits.

## Service path resolution

For commands that need `--service`, the CLI resolves the value in this order:

1. **Service path** — a value starting with `/sap/` is used as-is (e.g., `-s /sap/opu/odata/sap/API_BUSINESS_PARTNER`). Namespaced technical names such as `/IWBEP/TEA` also start with `/` but are resolved by the next two steps.
2. **Alias** — if the value matches an alias on the active profile (see [`alias add`](#alias)), the alias target is used.
3. **Catalog lookup** — otherwise the CLI looks the technical name up in the SAP Gateway catalogs, V2 (`/IWFND/CATALOGSERVICE;v=2`) first and then V4, e.g. `-s API_BUSINESS_PARTNER`. If SAP refuses the logon (401), the lookup ends there with `authentication failed: …`: the other catalog is not asked with the same credentials.

Aliases are scoped per profile, so the same short name (`bp`, `so`) can point at different services on DEV vs QAS vs PRD.

Git Bash on Windows rewrites an argument that starts with `/` into a Windows path, so `-s /sap/opu/odata/...` reaches the CLI as `C:/Program Files/Git/sap/opu/odata/...` and fails with `could not resolve service 'C:/Program Files/Git/sap/...'`. Prefix the command with `MSYS_NO_PATHCONV=1` there. PowerShell and cmd are not affected.

## Output formats

Default output is a compact table (via `comfy-table`). Pass `--json` to get a structured JSON dump suitable for pipelines:

```bash
sap-odata -p DEV -s API_BUSINESS_PARTNER run A_BusinessPartner --top 5 --json | jq '.d.results[].BusinessPartner'
```

For V2 services JSON results are under `d.results`; V4 services expose them under `value`. The CLI passes the server's JSON through unchanged.

## Commands

### `setup`

Interactive wizard to add a new SAP system. Walks through profile name, base URL, client, language, auth mode (basic / Windows SSO / browser SSO), and stores the profile in `connections.toml`. For basic and Windows SSO profiles it can also test the connection immediately.

```bash
sap-odata setup
```

For Browser SSO: the wizard saves the profile, but the actual interactive sign-in happens from the desktop app. After one sign-in there, the CLI reuses the persisted session automatically.

### `profile`

Manage saved connection profiles.

#### `profile list`

```bash
sap-odata profile list
```

Shows each profile with its environment tier, base URL, client, language, user, and the password column. The password column is one of:

- `Browser SSO` — interactive SAML / OIDC sign-in handled by the desktop app; no stored password.
- `SSO (Windows)` — Kerberos / SPNEGO; no stored password.
- `config (plaintext)` — password lives in `connections.toml`. Discouraged.
- `OS keyring` — password stored in the OS credential store.
- `NOT SET` — Basic-auth profile but no password is stored anywhere. Pass `--password` or set `SAP_PASSWORD` when running commands.
- `keyring locked` / `keyring corrupt` / `keyring error` — the credential store rejected the read. The fix is to unlock / repair the OS credential store, not to re-add the profile.

#### `profile add`

Non-interactive alternative to `setup`. Good for scripting.

| Flag | Default | Purpose |
|---|---|---|
| `<name>` | — | Profile name (e.g., `DEV`, `QAS`, `PRD`) |
| `--url` | — | Base URL (required) |
| `--client` | `100` | SAP client |
| `--language` | `EN` | SAP language |
| `--user` | `""` | Username (empty for SSO) |
| `--password` | `""` | Password (stored in OS keyring by default) |
| `--sso` | — | Use Windows SSO (SPNEGO/Kerberos) — no user/password |
| `--sso-delegate` | — | Allow Kerberos delegation when `--sso` is set (server can impersonate the user to downstream backends). Off by default; only enable for reverse-proxy → Gateway → backend R/3 setups that need multi-hop auth. |
| `--plaintext` | — | Store password in the config file instead of the keyring (not recommended) |
| `--portable` | — | Write the config next to the executable (portable install) |
| `--env <DEV\|QAS\|PRD>` | — | Landscape tier; `none` clears it, and a re-run without the flag keeps the current value. PRD profiles are marked in the desktop app and noted on stderr when used. |

> Browser SSO isn't available on `profile add` directly — use `setup` or create the profile from the desktop app, which handles the interactive sign-in and cookie capture.
>
> `--sso-delegate` is also exposed in the desktop add-profile modal as the **Allow Kerberos delegation** checkbox (only shown when auth mode is SSO). Editing `connections.toml` directly is no longer required.

Examples:

```bash
# Basic auth, password in OS keyring
sap-odata profile add DEV \
  --url https://sap-dev.example.com:44301 \
  --client 100 --language EN \
  --user DEVELOPER --password '***'

# Windows SSO (Kerberos via SSPI) — no credentials needed
sap-odata profile add QAS \
  --url https://s4-qas.example.com:44301 \
  --client 200 --language EN --sso

# Portable: write connections.toml next to the executable (for USB-stick use)
sap-odata profile add DEV \
  --url https://sap-dev.example.com:44301 --sso --portable
```

#### `profile remove`

```bash
sap-odata profile remove DEV
```

Removes the profile from `connections.toml`. Also clears the profile's keyring password (if basic auth), any persisted Browser SSO session cookies, and the passwords the desktop app's "Run as" remembered for other users of that system (`run_as_users` in the profile).

#### `profile test`

Runs the connection probe against `/sap/opu/odata/IWFND/CATALOGSERVICE;v=2` using the profile's credentials, and prints the user it logs on as. Useful after creating the profile.

```bash
sap-odata profile test DEV

# A profile without a stored password
SAP_PASSWORD='***' sap-odata profile test DEV
```

The global flags and environment variables override the profile here as for any other command (`--password`, `--user`, `--client`, ...; they go before `profile`). So the test shows what a command with `-p DEV` gets in the same environment, and a `SAP_PASSWORD` that is set is the password it sends.

#### `profile where`

Prints the location of `connections.toml` — handy when support asks you to share or edit it.

```bash
sap-odata profile where
```

### `alias`

Per-profile short names for long service paths. Requires `-p`.

#### `alias add`

```bash
sap-odata -p DEV alias add bp  /sap/opu/odata/sap/API_BUSINESS_PARTNER
sap-odata -p DEV alias add so  /sap/opu/odata/sap/API_SALES_ORDER_SRV
sap-odata -p DEV alias add po  /sap/opu/odata/sap/API_PURCHASEORDER_PROCESS_SRV
sap-odata -p DEV alias add mat /sap/opu/odata/sap/API_MATERIAL_DOCUMENT_SRV
```

After adding, use the short name anywhere `-s` expects a path:

```bash
sap-odata -p DEV -s bp entities
sap-odata -p DEV -s so run A_SalesOrder --top 10
```

#### `alias list`

```bash
sap-odata -p DEV alias list
```

Shows every alias for the active profile as a table.

#### `alias remove`

```bash
sap-odata -p DEV alias remove bp
```

### `services`

List OData services exposed by the SAP Gateway catalog.

| Flag | Purpose |
|---|---|
| `-f`, `--filter <text>` | Case-insensitive substring match on name / title / description |
| `--v2` | Only V2 services |
| `--v4` | Only V4 services |
| `--top <n>` | Cap the number of rows shown |

```bash
# Full catalog on DEV
sap-odata -p DEV services

# Find anything business-partner related
sap-odata -p DEV services -f business_partner

# V4-only, top 20
sap-odata -p DEV services --v4 --top 20

# JSON for piping
sap-odata -p DEV services -f sales --json | jq -r '.[].technical_name'
```

`services` reads the V2 catalog and then the V4 catalog. A catalog that does not answer is a `Warning:` on stderr, and what the other one returned is still listed. A refused logon (401) ends the command after that one request with `authentication failed: …`: the other catalog would refuse the same credentials, and SAP locks a user after a few failed logons.

### `entities`

List the entity sets in a service.

```bash
sap-odata -p DEV -s API_BUSINESS_PARTNER entities
sap-odata -p DEV -s /sap/opu/odata/sap/API_SALES_ORDER_SRV entities
```

### `describe`

Show an entity type's properties, keys, and navigation properties (with SAP labels where available).

```bash
sap-odata -p DEV -s API_BUSINESS_PARTNER describe A_BusinessPartner
sap-odata -p DEV -s so describe A_SalesOrder
sap-odata -p DEV -s API_MATERIAL_DOCUMENT_SRV describe A_MaterialDocumentHeader
```

With `--json`, the output also carries the parsed SAP/UI5 annotation fields the desktop app's **SAP View** overlay uses — `header_info` (UI.HeaderInfo), `selection_fields` (UI.SelectionFields), `line_item` (UI.LineItem default columns — `value_path` / `label` / `importance` per DataField), `request_at_least` (UI.PresentationVariant.RequestAtLeast — property paths Fiori silently appends to `$select`), `selection_variants` (UI.SelectionVariant — declared Fiori filter variants with `text`, `qualifier`, `parameters`, and `select_options` carrying SELECT-OPTIONS-style ranges), `searchable` / `countable` / `top_supported` / `skip_supported` / `expandable` / `non_expandable_properties` (Capabilities.Search/Count/Expand/TopSupported/SkipSupported flags applied at entity-set level), and per-property `field_control` (Common.FieldControl — `mandatory`/`optional`/`readonly`/`inapplicable`/`hidden`/`path`) / `hidden` (UI.Hidden marker) / `hidden_filter` (UI.HiddenFilter marker) / `display_format` (V2 `sap:display-format` like `Date`/`NonNegative`/`UpperCase`), and per-property `text_path` / `text_arrangement` (UI.TextArrangement — `textfirst` / `textlast` / `textseparate` / `textonly`) / `unit_path` / `iso_currency_path` / `filterable` / `sortable` / `creatable` / `updatable` / `required_in_filter` / `criticality` / `value_list` (inline Common.ValueList — `collection_path`, `label`, `search_supported`, and the In/Out/InOut/DisplayOnly/Constant `parameters` mapping) / `value_list_references` (Common.ValueListReferences — relative URLs to separate F4 services containing the actual mapping) / `value_list_fixed` (Common.ValueListWithFixedValues marker — set when the property has a small fixed value set). Handy for scripting linting or comparisons without re-parsing `$metadata` yourself.

### `functions`

List function imports / actions declared in `$metadata`.

```bash
sap-odata -p DEV -s API_SALES_ORDER_SRV functions
```

### `build`

Build and print an OData URL without issuing the request. Useful for sanity-checking a query or piping into another tool.

| Flag | Purpose |
|---|---|
| `<entity_set>` | Entity set name (positional) |
| `--select <cols>` | Comma-separated `$select` fields |
| `--filter <expr>` | `$filter` expression |
| `--in <prop> <v1> <v2> ...` | OR'd equality shortcut: builds `(prop eq 'v1' or prop eq 'v2' ...)`. Combines with `--filter` via AND. String values only; quoting and apostrophe-doubling applied automatically. |
| `--expand <navs>` | Comma-separated `$expand` navigation properties |
| `--orderby <cols>` | `$orderby` clause (e.g., `"CreationDate desc,BusinessPartner asc"`) |
| `--top <n>` | `$top` |
| `--skip <n>` | `$skip` |
| `--key <keyspec>` | Entity key (single: `'1000000'`, composite: `SalesOrder='1',Item='10'`) |
| `--count` | Add `$inlinecount=allpages` (V2) / `$count=true` (V4) |

```bash
sap-odata -p DEV -s API_BUSINESS_PARTNER build A_BusinessPartner \
  --select BusinessPartner,BusinessPartnerName,BusinessPartnerCategory \
  --filter "BusinessPartnerCategory eq '1'" \
  --orderby "BusinessPartnerName asc" \
  --top 25

sap-odata -p DEV -s so build A_SalesOrder \
  --key "'0000000001'" \
  --expand "to_Item"

# OR'd equality shortcut — no PowerShell-quoting pain
sap-odata -p DEV -s so build A_SalesOrder \
  --in SalesOrder 0000000001 0000000002 0000000003
```

### `run`

Build the query like `build` does, then execute it and render the result.

Same flags as `build`. Add `--json` (global) to get the raw server response instead of a table.

```bash
# Default table output
sap-odata -p DEV -s API_BUSINESS_PARTNER run A_BusinessPartner \
  --select BusinessPartner,BusinessPartnerName \
  --filter "BusinessPartnerCategory eq '2'" \
  --top 10

# Single-key lookup with expansion
sap-odata -p DEV -s so run A_SalesOrder \
  --key "'0000000001'" \
  --expand to_Item \
  --json

# Count only (no rows returned, just the count in the response)
sap-odata -p DEV -s API_PURCHASEORDER_PROCESS_SRV run A_PurchaseOrder \
  --filter "CreationDate gt datetime'2026-01-01T00:00:00'" \
  --count --top 0
```

### `metadata`

Dump the raw `$metadata` XML to stdout. The service-resolution banner goes to **stderr**, so redirecting stdout to a file captures clean XML — no need to strip a preamble.

```bash
sap-odata -p DEV -s API_BUSINESS_PARTNER metadata > api_bp_metadata.xml
sap-odata -p DEV -s API_MATERIAL_DOCUMENT_SRV metadata | xmllint --format -
```

### `lint`

Run the Fiori-readiness checklist on one entity or the whole service. Same checks the desktop app's describe panel shows under "Fiori readiness" — `UI.HeaderInfo` present, `UI.LineItem` declared, `UI.SelectionFields` declared, decimal-looking properties paired with `Measures.Unit` / `Measures.ISOCurrency`, code-looking columns paired with `Common.Text`, `Common.SemanticKey` when the technical key is UUID-ish, and so on.

| Flag | Purpose |
|---|---|
| `<entity>` (positional, optional) | Entity type or entity set name. Omit to lint every type in the service. |
| `--min-severity <pass\|warn\|miss>` | Suppress findings below this severity in the displayed output. Default shows everything. |
| `--lint-profile <list-report\|object-page\|value-help\|analytical\|transactional>` | Override the auto-detected lint profile. Useful when the heuristics misread a service or to ask "how list-report-ready would this value-help service be?". Named `--lint-profile` so it doesn't collide with the global connection-profile flag (`-p, --profile`). |
| `--fail-on <warn\|miss>` | Exit non-zero if any finding at or above this severity is present. CI-style gate. Independent of `--min-severity`, which only filters what's displayed. |
| `--json` | Dump the structured findings instead of a table. |

```bash
# Scan the whole service for anything a Fiori list-report app would miss
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 lint --min-severity warn

# One entity, table output
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 lint WarehousePhysicalStockProductsType

# Force-evaluate a value-help entity as if it were a list report
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 lint WarehouseVHType --lint-profile list-report

# CI gate: exit non-zero on any miss, no piping required
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 lint --fail-on miss
```

JSON output is shaped per-entity as `{ entity, detected_profile, effective_profile, findings: [...] }`. `detected_profile` is always the heuristic auto-detection — what the linter would pick if no override were supplied. `effective_profile` is what the rules actually ran against. Without `--lint-profile` the two fields match; with `--lint-profile` they can differ, and a CI consumer can report "we auto-detected X but you forced Y" without losing either signal. `findings` still carries a `profile`-coded banner as its first entry so the text rendering stays consistent.

Findings carry a `severity` (`pass` / `warn` / `miss`), a `category` (`profile` / `identity` / `listreport` / `filtering` / `fields` / `integrity` / `capabilities`), a stable `code`, a human-readable `message`, and — for actionable warnings / misses — a `suggested_cds` token (e.g. `@UI.headerInfo`, `@ObjectModel.text.element`, `@Consumption.valueHelpDefinition`) plus a short `why_in_fiori` explanation. The table output inlines these under each message; the JSON output emits them as separate fields.

The linter is **profile-aware**: it auto-detects the entity's shape (`list_report` / `object_page` / `value_help` / `analytical` / `transactional`) from the name and declared annotations. Subsequent checks skip irrelevant ones (e.g. value-help entities aren't dinged for missing `UI.LineItem`). Use `--lint-profile` to override the auto-detection.

Check families:

- **Presence checks** — "did you declare X?" (HeaderInfo, LineItem, SelectionFields, ...).
- **Consistency rules** — contradictions in already-declared annotations: `SelectionFields` referencing a non-filterable column, `SortOrder` referencing a non-sortable one, `UI.Hidden` columns appearing in `SelectionFields`, `Common.ValueList` without a writable (`Out`/`InOut`) parameter, `UI.TextArrangement` on a property with no `Common.Text` to arrange, `UI.SelectionVariant` referencing a hidden / non-filterable column, `Common.SemanticObject` declared without a `Common.SemanticKey`.
- **Integrity rules** — dangling references: annotations whose Path/target points at a column name that doesn't exist on the entity. Covers `Common.Text`, `Measures.Unit` / `ISOCurrency`, `UI.Criticality` (Path form), `UI.HeaderInfo.Title`, `Common.SemanticKey`, `UI.SelectionFields`, `UI.LineItem.DataField.Value`, `UI.PresentationVariant.SortOrder`. Typical cause: a column was renamed in one CDS layer without the annotation being updated.

### `annotations`

List every SAP/UI5 annotation parsed from `$metadata`, grouped by vocabulary namespace. The same data the desktop app's annotation inspector shows — handy on the command line for "does this service declare X?" grepping and for diffing annotation sets across environments.

| Flag | Purpose |
|---|---|
| `--namespace <ns>` | Filter to one vocabulary (`UI`, `Common`, `Capabilities`, `Measures`, `SAP`, ...). Case-insensitive. |
| `--filter <text>` | Substring match across Term + Target + Value + Qualifier. |
| `--json` | Dump the raw list instead of a table. |

```bash
# Everything declared on the service
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 annotations

# Only UI.LineItem / HeaderInfo / SelectionFields — the Fiori view set
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 annotations --namespace UI

# Search across namespaces for a specific property's annotations
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 annotations --filter EWMWarehouse

# Pipe the raw list through jq for scripting
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 annotations --json \
  | jq '[.[] | select(.namespace == "Capabilities")] | length'
```

### `verify`

Smoke-test every entity set in a service. Issues a small `$top` GET against each set and reports OK / FAIL / SKIP with row counts; a FAIL note carries SAP's own message. Intended as a CI- or agent-friendly health check after a backend change.

| Flag | Purpose |
|---|---|
| `--quick` | Just list entity sets, skip the per-set probe; they are reported as NOT PROBED (`"status": "not_probed"` in JSON) |
| `--top <n>` | `$top` to use on each probe (default `1`) |
| `--json` | Emit results as a JSON array instead of a table |

```bash
sap-odata -p DEV -s API_BUSINESS_PARTNER verify
sap-odata -p DEV -s API_BUSINESS_PARTNER verify --top 5 --json
```

Exit code is `0` when every probe succeeded, `1` if any probe failed. A refused logon (401) ends the probing, because SAP locks a user after a few of them: that set is a FAIL and the remaining ones are NOT PROBED. SAP V4 framework sets (`SAP__*`, `__*` prefixes) are left out — they're runtime plumbing, not part of the data model under test. Sets the metadata marks as readable only through navigation or `$expand` (V2 `sap:addressable="false"`, V4 `Capabilities.ReadRestrictions` `Readable=false` — RAP's `I_DraftAdministrativeData`, for one) are listed as SKIP (`"status": "skipped"` in JSON) and not probed: SAP refuses a direct read of them with 403 for every user, so probing would report a failure the service is designed to give.

### `offline`

Manage the offline EDMX library — locally cached `$metadata` documents.
Cached services live in buckets ("offline profiles") stored under
`{config}/offline/<bucket-slug>/<service_id>.edmx` next to `connections.toml`
(`sap-odata profile where` prints the config location).

Cached services can be browsed (entities / describe / lint / annotations) in
the desktop app — select the `[OFFLINE]` profile there — and on the CLI: see
[Browsing an offline bucket](#browsing-an-offline-bucket). The cached files
themselves are plain EDMX XML, so any XML-capable tool can read them directly.

#### `offline save`

Capture a connected service's `$metadata` into the library. Requires
`-p PROFILE -s SERVICE`. Re-saving is byte-identical-aware: unchanged
metadata is skipped, changed metadata overwrites in place under the same
stable `service_id`.

| Flag | Purpose |
|---|---|
| `--offline-profile <name>` | Target bucket. Defaults to `<connected> (offline)`; created if missing. Must not collide with a connected profile name. |
| `--label <text>` | Override the auto-derived display label (derivation reads the Schema Namespace; V4 SAP services render as e.g. `UI_PHYSSTOCKPROD_1`). |
| `--note <text>` | Free-form note attached to the entry. |

```bash
sap-odata -p DEV -s UI_PHYSSTOCKPROD_1 offline save
sap-odata -p DEV -s API_BUSINESS_PARTNER offline save --offline-profile "Customer X" --note "captured before upgrade"
```

#### `offline import`

Ingest an EDMX file from disk — no connected profile needed. Accepts SAP API
Hub `.edmx`, `/IWFND/GW_CLIENT` "Save Response" XML, browser save-as on
`<base>/$metadata`, or a `curl` dump. The file runs through the full
validation pipeline (size cap, gzip/HTTP-header sniff, XXE scan, wrong-root
classification, EDMX structure checks) before anything is persisted.

| Flag | Purpose |
|---|---|
| `<file>` (positional) | Path to the EDMX/XML file. Regular file, UTF-8, ≤ 10 MB. |
| `--offline-profile <name>` | Target bucket. Defaults to `Imported`. |
| `--label <text>` | Override the auto-derived label (falls back to the filename stem for unknown shapes). |
| `--note <text>` | Free-form note. |

```bash
sap-odata offline import api_bp_metadata.xml
sap-odata offline import warehouse.edmx --offline-profile "Customer X" --label WAREHOUSE_V2
```

#### `offline list`

```bash
sap-odata offline list                       # all buckets
sap-odata offline list --profile "DEV (offline)"   # services + ids in one bucket
```

With `--profile`, each row shows the `service_id` (used by `-s` when
browsing the bucket, and by `offline delete --service-id`), label, OData version, size, and attribution.

#### Browsing an offline bucket

Pass the bucket name as `-p` and the metadata commands read the cached EDMX
instead of a live system — handy on a machine with no access to the SAP host.
`-s` takes the service id or its label (case-insensitive):

```bash
sap-odata -p "DEV (offline)" services                 # cached services in the bucket
sap-odata -p "DEV (offline)" -s UI_PHYSSTOCKPROD_1 entities
sap-odata -p "DEV (offline)" -s UI_PHYSSTOCKPROD_1 describe WarehousePhysicalStockProducts
sap-odata -p "DEV (offline)" -s ui_physstockprod_1-a1b2c3d4 lint --fail-on warn
sap-odata -p "DEV (offline)" -s UI_PHYSSTOCKPROD_1 metadata > snapshot.edmx
```

`entities`, `describe`, `functions`, `annotations`, `lint` and `metadata` work
offline; `run`, `verify` and `build` are refused with a clear message.

#### `offline delete`

Remove one cached service (`--service-id`) or an entire bucket (omit it).
Prompts for confirmation unless `-y` is passed. Bucket deletion removes every
cached file indexed to the bucket and the index entry, then the bucket
directory if it is empty — files it doesn't own are never touched. Same
path-boundary checks as the GUI's Remove button.

```bash
sap-odata offline delete --profile "DEV (offline)" --service-id ui_physstockprod_1-a1b2c3d4
sap-odata offline delete --profile "Imported" -y
```

### `signout`

Clear the persisted Browser SSO session for a profile, so the next run forces a fresh sign-in.

```bash
sap-odata signout DEV
```

Only meaningful for Browser SSO profiles. On Basic / Windows SSO profiles it's a no-op.

### `skill`

Print the agent skill (`SKILL.md`) bundled with this CLI version, or write it into a directory. No profile or connection needed.

| Flag | Purpose |
|---|---|
| `--save <DIR>` | Write `DIR/SKILL.md` (UTF-8, LF; the directory is created) instead of printing |

```bash
sap-odata skill --save ~/.claude/skills/sap-odata-cli   # Claude Code, all projects
sap-odata skill --save .claude/skills/sap-odata-cli     # Claude Code, this project
sap-odata skill                                         # print, for other agents
```

The skill is embedded at build time, so it always matches the installed CLI; re-run after upgrading. On Windows PowerShell 5.1, prefer `--save` to `>` (which writes UTF-16).

## HTTP trace (`--verbose`)

Any command accepts `-v` / `--verbose`. That does two things:

1. Turns on `sap_odata=debug` logs for the duration of the command.
2. After the command finishes (success or failure), prints the full HTTP trace to **stderr**. The trace contains one entry per exchange with method, URL, status, timing, request/response headers (Authorization / Cookie / Set-Cookie redacted), and a response body preview (HTML bodies omitted).

```bash
sap-odata -v -p DEV -s API_BUSINESS_PARTNER run A_BusinessPartner --top 1
```

Separate stdout from the trace if you want to keep the table and inspect the trace:

```bash
sap-odata -v -p DEV services -f material 2>trace.log
less trace.log
```

The desktop app shows the same data in the HTTP Inspector panel.

## Configuration file

Profiles and aliases live in `connections.toml`. The CLI resolves its location in this order:

1. **Portable mode** — if `connections.toml` exists in the same directory as the executable, that's used.
2. **OS config dir** — otherwise:
   - Windows: `%APPDATA%\sap-odata-explorer\connections.toml`
   - macOS:   `~/Library/Application Support/sap-odata-explorer/connections.toml`
   - Linux:   `~/.config/sap-odata-explorer/connections.toml`

Run `sap-odata profile where` to see the resolved path on the current machine.

Minimal schema:

```toml
[connections.DEV]
base_url     = "https://sap-dev.example.com:44301"
client       = "100"
language     = "EN"
username     = "DEVELOPER"
# password is stored in the OS keyring by default; only set this if you
# want the password in plaintext in this file (--plaintext).
# password = "..."
sso          = false
browser_sso  = false
insecure_tls = false

[connections.DEV.aliases]
bp  = "/sap/opu/odata/sap/API_BUSINESS_PARTNER"
so  = "/sap/opu/odata/sap/API_SALES_ORDER_SRV"
po  = "/sap/opu/odata/sap/API_PURCHASEORDER_PROCESS_SRV"

[connections.QAS]
base_url    = "https://s4-qas.example.com:44301"
client      = "200"
language    = "EN"
sso         = true    # Windows SSO via SPNEGO
```

Sensitive material (basic-auth passwords, Browser SSO session cookies) is never written to this file — it lives in the OS keyring under the service name `sap-odata-explorer`.

## Troubleshooting

The CLI surfaces SAP-specific hints alongside raw HTTP status codes. These are the most common ones:

| Symptom | Likely cause | Fix |
|---|---|---|
| `service not found: /sap/opu/odata/...` + `SAP error: No service found for namespace …` (V4: `Service group '…' not published`) | SAP Gateway has no service under that path: the path or its version is wrong, or the service is not activated on this system. The message does not say which | Compare the path with `services`; if it is right, activate the service in `/IWFND/MAINT_SERVICE` (V2) or publish the group in `/IWFND/V4_ADMIN` (V4) |
| `server returned 404 Not Found` + `SAP error: Resource not found for …` | The service answered and did not find what the request names: no entity has that `--key`, or the service has no such entity set. For a V4 service the actual message can be on the `SAP detail:` line | Check the key value, or list the sets with `-s <svc> entities` |
| `server returned 403 Forbidden` + `SAP error: …` | The logon worked and SAP refused this request; its message says why. SAP uses 403 for more than missing authorisations (a set readable only via navigation, an unknown service path, CSRF), so the CLI doesn't guess | Read SAP's message; the hint names the message (SE91) or exception class (SE24). If it is an authorisation failure, SU53 on the backend shows the failed check |
| `… can only be accessed by navigation or expand` | The entity set is readable only through its parent (`$expand` / navigation), e.g. RAP draft administrative data | Query the parent with `--expand` instead; `verify` skips these sets |
| `Hint: The V4 service catalog refused the request.` | The `/IWFND/CONFIG` V4 catalog node is often inactive on customer systems | Pass the full `/sap/opu/odata4/...` service path with `-s` |
| `browser sign-in incomplete; SAP or the IdP returned HTML instead of OData` | Browser SSO session expired / cookies stale | Run `sap-odata signout <profile>` then sign in again from the desktop app |
| `server returned 500 ... — Hint: SAP returned a server-side error. Check /IWFND/ERROR_LOG, ST22, and backend application logs.` | Dump or application error in the backend | Use transaction `/IWFND/ERROR_LOG` for the gateway error, `ST22` for ABAP short dumps |
| `authentication failed: server returned 401 Unauthorized` | SAP refused the logon: wrong user, password or client, or a locked user | Fix the profile (`profile add` stores a new password), or `--password` / `SAP_PASSWORD` when `--user` names another user; for Windows SSO, check that the system accepts SPNEGO for your Windows user |
| `could not fetch the service catalog: V2 catalog: ...; V4 catalog: ...` | Every catalog request failed (auth, expired session, network, SICF node inactive) | The per-catalog reasons follow the colon; rerun with `--verbose` for the full HTTP trace |
| `No services found.` | The catalog answered but nothing matched | Loosen `-f`; try without `--v4`/`--v2` |

For anything else, `--verbose` and reading the HTTP trace is almost always enough to spot the cause — it includes the redirect chain, server-reported SAP error messages, and the first ~4KB of any response body.
