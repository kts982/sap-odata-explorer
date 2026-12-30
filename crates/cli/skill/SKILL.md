---
name: sap-odata-cli
description: Read SAP OData services with the sap-odata CLI — find services, inspect entity sets, $metadata and SAP/UI5 annotations, run test queries (also as another SAP user), lint Fiori readiness, smoke-test a service, browse saved EDMX offline. Use when the user asks what an SAP OData or Gateway service exposes, wants rows or a count from an SAP system, asks why an OData request fails (401 / 403 / 404), or gives you a `sap-odata` command to run. Read-only — it cannot create, change or delete SAP data.
---

# sap-odata CLI for agents

`sap-odata` is a **read-only** SAP OData explorer: every request it sends to
SAP is a GET. It changes only local state (profiles, saved passwords and
sessions, the offline EDMX library).

This file ships inside the CLI. After a CLI upgrade, refresh it with
`sap-odata skill --save <directory of this file>`. If the CLI rejects a
command or flag named here, the two are from different versions
(`sap-odata --version`).

## Ground rules

- **Parse `--json` output**; the default is a table. JSON is on stdout;
  banners, warnings and the `--verbose` trace are on stderr. A failure exits
  non-zero with the reason on stderr and nothing on stdout, except that
  `verify` and `lint --fail-on` print their report first.
- **Flag order:** `-s`, `--user`, `--password`, `--url`, `--client` and
  `--language` go before the subcommand (`sap-odata -p DEV -s <SVC> entities`);
  `-p`, `--json` and `-v` work anywhere.
- **Never run `sap-odata setup`:** it is an interactive wizard and fails
  without a terminal. Profiles are the user's to create (wizard, desktop app
  or `profile add`); if none fits, ask. `SAP_BASE_URL`, `SAP_CLIENT`,
  `SAP_USER` and `SAP_PASSWORD` in the environment override the profile, or
  stand in for one.
- **Never supply a password:** do not invent or guess one, and do not write
  one into a command. It comes from the profile or from `SAP_PASSWORD`,
  both set by the user.
- **Never repeat a refused logon.** Once an error contains
  `authentication failed: server returned 401 Unauthorized`, run nothing
  else with that user and password: SAP locks a user after a few failed
  logons. Report it and wait for the user.
- **Probe small:** `--top 5` or less; `--count --top 0` for a row count.

## Find the system and the service

```bash
sap-odata profile list --json                # profiles: auth, password_source
sap-odata -p DEV services -f <text> --json   # catalog search: name, title, description
sap-odata -p DEV -s <SVC> entities --json    # entity sets of one service
```

`-s` takes a `technical_name` from `services` (resolved through the Gateway
catalog), a full `/sap/...` path (needed when the catalog does not list the
service) or a per-profile alias. In Git Bash on Windows, prefix the command
with `MSYS_NO_PATHCONV=1` when `-s` starts with `/`, or the shell rewrites
it to `C:/Program Files/Git/sap/...`.

## Inspect

```bash
sap-odata -p DEV -s API_BUSINESS_PARTNER describe A_BusinessPartner --json
```

`describe` takes an entity set name and returns keys, properties (type,
label, `filterable`, `sortable`, value helps, field control), navigation
properties and the parsed UI annotations (`line_item`, `selection_fields`,
search / count / expand capabilities). Run it before composing a query.

```bash
sap-odata -p DEV -s <SVC> annotations --namespace UI --json   # one vocabulary
sap-odata -p DEV -s <SVC> annotations --filter <text> --json  # substring of term / target / value
sap-odata -p DEV -s <SVC> functions --json                    # function imports
sap-odata -p DEV -s <SVC> metadata                            # raw $metadata XML on stdout
```

## Query

```bash
sap-odata -p DEV -s <SVC> run <EntitySet> \
  --select Col1,Col2 --filter "Col1 eq 'X'" --orderby "Col2 desc" \
  --top 5 --json
```

Also: `--key "'0001'"` for one entity (composite:
`--key "SalesOrder='1',Item='10'"`), `--expand to_Item`, `--skip N`,
`--in Prop V1 V2` (OR'd equality on strings, quoting handled), `--count`.
`build` takes the same flags and prints the URL instead of running it.

`--json` is the server's response, unchanged:

| | V2 | V4 (`is_v4` in `services`; path has `/odata4/`) |
|---|---|---|
| rows | `.d.results[]` | `.value[]` |
| one entity (`--key`) | `.d` | the top-level object |
| `--count` | `.d.__count` (a string) | `."@odata.count"` |

## Health check and lint

```bash
sap-odata -p DEV -s <SVC> verify --json                # reads one row from every entity set
sap-odata -p DEV -s <SVC> lint --fail-on miss --json   # Fiori-readiness gate
```

`verify --json` lists `{set, status, rows, note}`; `status` is `ok`, `fail`,
`skipped` or `not_probed`. A `skipped` set is readable only through
navigation and is not a failure; the `note` of a `fail` carries SAP's
message. A `not_probed` set was never read, so nothing is known about it:
`--quick` was given, or SAP refused the logon at an earlier set. Exit 1 if
any set failed.

`lint --json` lists `{entity, detected_profile, effective_profile,
findings}`. A finding has `severity` (`pass` / `warn` / `miss`), a stable
`code`, a `message` and, for warn and miss, `suggested_cds` (e.g.
`@UI.headerInfo`) and `why_in_fiori`: quote those when advising on CDS
fixes. `lint <EntitySet>` checks one entity; `--fail-on warn|miss` exits 1
at that severity.

## Offline EDMX library (no SAP system needed)

Saved `$metadata` documents live in buckets. Pass a bucket as `-p` and the
metadata commands read the saved EDMX:

```bash
sap-odata offline list --json                                  # buckets
sap-odata -p "DEV (offline)" services --json                   # services in a bucket: id, label
sap-odata -p "DEV (offline)" -s <id-or-label> describe <EntitySet> --json
sap-odata -p DEV -s <SVC> offline save                         # save from a live system
sap-odata offline import file.edmx --label MYSVC               # add an EDMX / $metadata file
```

`entities`, `describe`, `functions`, `annotations`, `lint` and `metadata`
work on a bucket; `run`, `verify` and `build` are refused.
`offline delete --profile <bucket> --service-id <id>` removes one service;
without `--service-id` it removes the whole bucket. It asks for
confirmation, which fails without a terminal: pass `-y`, and only when the
user asked for the deletion.

## Logging on as another user

`--user BIZ_USER` logs on as that user instead of the profile's, to show
what that user gets from a service. You are usually handed such a command:

```bash
sap-odata -p DEV --user BIZ_USER -s /sap/opu/odata/sap/<SVC> run <EntitySet> --top 5 --json
```

- The profile's saved password is never sent for another user. BIZ_USER's
  password must be in `SAP_PASSWORD`, set by the user in the environment
  your commands run in. Without it the CLI stops before sending anything
  (`no password for user 'BIZ_USER'`): ask the user to set it, or to run
  the command themselves.
- Do not guess a password, do not try the profile's, and do not drop
  `--user` to get a result: that would be the profile user's data.
- `SAP_PASSWORD` applies to every command that sees it. Without
  `--user BIZ_USER`, a basic-auth profile sends it with its own user, which
  is a refused logon: run such commands as
  `env -u SAP_PASSWORD sap-odata ...`.

## When a command fails

The error on stderr has a status line, often `SAP error:` (SAP's own
message, sometimes with `SAP detail:` lines) and `Hint:` (the CLI's pointer
to the transaction or command to check). Quote them as printed, and do not
add a cause that SAP's message does not state.

| Signal | Meaning | Your move |
|---|---|---|
| `authentication failed: server returned 401 Unauthorized`, anywhere in the error | SAP refused the logon | stop: run nothing else with these credentials, tell the user |
| `no password …` / `no username specified` / `cannot read keyring` / `stored password … is corrupt` / `keyring backend error` | nothing was sent: a password is missing, or the OS credential store did not return the profile's | relay the message; setting `SAP_PASSWORD`, or saving or repairing the profile's password, is the user's step |
| `server returned 403 Forbidden` + `SAP error: …` | the logon worked and SAP refused this request; its message is the reason. 403 is NOT always missing authorization | quote SAP's message; suggest roles / SU53 only if the message itself says authorization |
| `SAP error:` … `can only be accessed by navigation or expand` (SAP's text, in the logon language) | the set is readable only through its parent | read the parent with `--expand <nav>` |
| `could not resolve service '…'` | no service of that name was found in the catalog; `(catalog errors: …)` means a catalog did not answer | search with `services -f`, or use the full `/sap/...` path. A name printed as `C:/...` was rewritten by Git Bash |
| `service not found: /sap/…` | no OData service answered under that path | compare path and version with `services`; if they are right, activation is an admin task and the hint names the transaction |
| `server returned 404 Not Found` + `SAP error: …` | the service answered: no entity set of that name, or no entity with that key | check the name with `entities`, the key with a filtered read |
| `Warning: V4 catalog: …` from `services` | the V4 catalog did not answer; V4 services can exist without being listed | ask for the full `/sap/opu/odata4/...` path and pass it to `-s` |
| `browser sign-in …` / `has no active session` | no usable Browser SSO session | the user signs in from the desktop app; you cannot |

For anything else, re-run once with `--verbose` and read the HTTP trace on
stderr (credentials and cookies are redacted). Not after a 401.
