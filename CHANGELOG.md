# Changelog

## [0.13.5] - 2026-12-04

### Added

- **`sankh import openapi`** converts an OpenAPI 3.0 or 3.1 document (JSON or YAML) into a collection. Each operation becomes a request, tags become folders, and servers become environments. The web UI and desktop app import the same way from **Add collection > Import from OpenAPI…**.
- **Import from a URL.** `sankh import postman` and `sankh import openapi` accept an `http` or `https` URL in place of a file. The import dialogs have the same **Load** field. The server downloads that one document (up to 32 MB) and refuses link-local addresses.

## [0.13.4] - 2026-12-01

### Added

- **`@expect json EXPR in [JSON array]`.** The value passes when it equals any element. Strings in the array expand `$NAME`.
- **`@retry until <duration> every <duration>`.** Polls until a deadline instead of a fixed count, with no 20-attempt cap.
- **`sankh run --timeout-as-failure`.** A timeout fails that request (exit 1) and the rest of the run continues. DNS, connection and TLS errors stay exit 3. The MCP `run` tool takes the same option.
- **`sankh run` takes several paths.** They must be in one collection. A file named twice runs once.
- **JSON reports include `folders`.** One totals object per folder, in first-seen order. The collection root is `"path": ""`.

### Changed

- **An `@expect` that reads a missed capture skips the request.** `--check` errors when the name is unset and no earlier file captures it. Nothing is sent in either case.

## [0.13.3] - 2026-12-01

### Added

- **`@safe` and `[env.<name>] safe_tags`.** A read-only environment sends these requests even when the method is not GET or HEAD, so a POST search or validation can run without `--allow-writes`. `--allow-writes` still sends every selected request.

### Changed

- **A read-only environment skips a refused write.** The request is not sent and the run still passes, so a GET and HEAD run stays green when other files would write.

## [0.13.2] - 2026-12-01

### Fixed

- **The 0.13.1 release plan rejected the workflow.** The Apple Silicon runner setting had swallowed the web UI build step, so cargo-dist wanted that step removed. The runner override is now its own table and the UI is still built into the binary.
- **The Windows collection-path test uses a forward-slash absolute path.** A backslash in an unquoted curl word is an escape, so the 0.13.1 fixture never reached the absolute-path check.

## [0.13.1] - 2026-12-01

### Fixed

- **Apple Silicon builds use the `macos-15` runner.** GitHub no longer provides `macos-14`, so the 0.13.0 release job was cancelled before a runner started and nothing was published.
- **Files under a symlinked collection path are accepted.** On macOS a temp directory is `/var/...` while the file canonicalizes to `/private/var/...`, so `--cacert` and other `@file` paths were reported as outside the collection.
- **Dependency advisories.** `tokio`, `url`, `rmcp`, `cookie`, and `async-executor` are updated. The CA certificate bundle's CDLA-Permissive-2.0 license is allowed.

## [0.13.0] - 2026-12-01

### Added

- **Variables inside a default.** `${NAME:-$OTHER}` and `${NAME:-prefix-$OTHER}` expand again, once, and the inserted text is not read again. `$(...)` and backticks stay errors. `--check` asks for the fallback only when the name is unset or empty and no earlier file captures it. 0.9.1 expanded `$OTHER` inside a default; 0.11.0 and 0.12.0 rejected it, so those files failed `--check` and nothing was sent.
- **`@capture NAME?=source`** sets the variable only when it is unset or empty, so a pinned id stays pinned.
- **`@skip-if-set NAME`** skips the request (it is not a failure, and nothing is sent) when that variable already has a value.
- **A missing capture skips later requests** that need it, instead of sending them. The outcome is skipped, not failed.
- **`@always`** still runs after `--bail`. It is skipped, and not sent, when a variable it needs was never captured.
- **`[env.<name>] read_only = true`** in `sankh.toml` refuses anything other than GET and HEAD. `--allow-writes` overrides it for that run.
- **`@retry N every <duration>`** repeats a request until its assertions pass, up to 20 attempts including the first. It retries an assertion failure or a timeout, and captures only the last attempt. POST, PUT, PATCH and DELETE print a warning.
- **`unmask`** in `sankh.toml` lists variable names that stay visible even when the name contains KEY, TOKEN, SECRET, PASSWORD, PASSWD, AUTH or COOKIE.
- **A folder line** in the end-of-run summary.

### Changed

- **Captures run when an assertion failed**, so a later cleanup request still has the id. A capture that itself fails still fails the request.
- **`@capture` accepts any jq expression** `jq` accepts, including ones that do not start with `.`. `$NAME` inside jq is the variable's value as a string.
- **`sankh trust` and `--trust`** name the 0.11.0 removal: request files are not executed, so there is nothing to trust.

## [0.12.0] - 2026-10-30

### Added

- **Body types in the request editor.** The Body tab switches between None, Raw, Form data, URL-encoded and Binary file. Form data and URL-encoded fields are edited as tables and saved as `-F`, `--form-string` and `--data-urlencode`; a binary body is saved as `--data-binary @file`. Values starting with `@` or `<` are saved with `--form-string` so they are sent as text. Fields the table cannot edit are kept as written.
- **Pick or upload files.** File fields and binary bodies have a **Choose** button: browse the collection, or drop a file from your computer to copy it into the collection (`files/` by default). Uploads never overwrite an existing file.
- **Expand and collapse JSON.** Responses have Expand all, Collapse all and depth 1–3 buttons; Alt-click a node to open or close everything inside it. Raw request bodies are edited as JSON with folding, and Fold all / Unfold all buttons.
- `GET /api/c/{cid}/files` and `PUT /api/c/{cid}/files/{path}` (up to 50 MB) for listing and uploading files inside a collection.

### Changed

- **Collapse all in the sidebar** collapses every collection as well as its folders.
- The Settings tab's curl flags no longer list form and URL-encoded fields; they are edited in the Body tab.

## [0.11.0] - 2026-10-29

### Changed

- **Sankh sends requests itself.** It reads the curl command in each file and sends it with a built-in HTTP client. It no longer runs a shell or `curl`, so Sankh needs neither, and Windows works without Git Bash or WSL. Files keep the same format and are still valid curl commands.
- **Errors point at the problem.** Unsupported flags, shell syntax (pipes, `$(...)`, `&&`), undefined variables and missing `@file`s are reported compiler style, with the file, line and column, and a hint. Supported, ignored and rejected flags are listed on the new [curl flags](https://sankh.dev/docs/curl-flags) page.
- **Nothing is sent until every file checks out.** `sankh run`, the UI and the MCP `run` tool check the whole selection first; if any file has an error, they report all of them and send nothing.
- **Exit codes:** 1 for a failed `@expect` or `@capture`, 2 for a file that cannot be read or built (and usage errors), 3 for a request that could not be sent (DNS, connection, TLS, timeout).
- **Import keeps what Sankh supports.** Pasting a curl command keeps the supported flags and lists the ones it dropped (`-o`, `--tlsv1.2`, a trailing `| jq`).
- **`@timeout`, `-m` and `timeout` in `sankh.toml`** now limit each attempt, redirects included. The default is 30 s.

### Added

- `sankh run --check` checks files without sending anything.
- `max_body` (default 10 MB) and `env_proxy` (default `true`) in `sankh.toml`.
- `sankh serve --allow-target` and `--deny-target` limit which hosts the server may send requests to, checked on every redirect.
- Responses show the HTTP version, time to first byte, each redirect, and the request as sent. Binary bodies show their size and SHA-256.
- `-k` prints a warning once per run and shows a banner in the UI.

### Removed

- **Trust.** Request files no longer execute anything, so `sankh trust`, `--trust`, `SANKH_TRUST`, the trust banner and `~/.config/sankh/trust.toml` are gone. Exit code 3 now means a transport error.
- **Raw mode runs.** A file that is not one curl command (several commands, scripts, `curl` behind a pipe) is an error. The editor still opens it as text.
- The bundled Windows curl and the Linux package dependency on `curl`.

## [0.10.1] - 2026-10-28

### Fixed

- **Windows requests stay in the app.** Each request no longer opens a console window that closes when it finishes.
- **Windows runs requests when `curl` is not on PATH.** Sankh uses Git's curl beside Git Bash, or a bundled curl. A POSIX shell is still required.

## [0.10.0] - 2026-10-28

### Added

- **Open a folder of collections.** Adding a folder that contains several collections adds each one, so each collection's environments load. Dropping a collection into `~/sankh-collections` while the app is open adds it. **Refresh** rescans that folder and reloads open collections.
- **A download for your system.** The homepage lets you choose the CLI or the desktop app, and macOS, Windows or Linux. Each choice has one download or install command. Desktop releases also publish stable filenames such as `Sankh-windows-setup.exe`, so those links keep working.

### Changed

- **`sankh run` on a folder of collections stops.** It names each collection and asks you to run that path on its own, instead of treating the parent as one collection.
- **`POST /api/collections` returns every collection it opened,** as `{ "added": [...] }`.

## [0.9.1] - 2026-10-15

### Added

- **Desktop app `.rpm` package** for Fedora, RHEL, openSUSE and other
  RPM-based Linux distributions, attached to each release next to the
  `.deb` and AppImage.

## [0.9.0] - 2026-10-15

### Added

- **Pick assertions and captures from the response.** The JSON response is a
  collapsible tree; hover a key for **Expect** and **Capture** buttons. They
  open a small form prefilled with the jq path, an operator and the current
  value (or a capture name such as `ACCESS_TOKEN`), with a preview of the
  `# @expect` / `# @capture` line. **Add** puts it in the open request, in
  Form or Raw mode; save to keep it.
- **Import Postman environments into an existing collection.** A
  collection's **⋯** menu has **Import Postman environments…**, which
  previews the variables added, updated and unchanged per environment before
  writing the env files; secrets can go to `.env.local`. Keys are renamed
  the same way as a full Postman import. API:
  `POST /api/c/{id}/envs/import-postman`.
- **Variable tooltips.** Hovering `$VAR` in the URL, headers or raw mode
  shows its value and where it comes from, with an **Edit** button. The
  quick "set variable" popover can save to the selected environment file or
  to `.env.local`.
- **Collapse and expand all folders.** A collection's **⋯** menu collapses
  or expands every folder, and open/closed folders are remembered across
  reloads.

### Changed

- **Secrets are shown in the web UI.** Run results in the browser (response
  body, headers, captures, assertion messages and the log) show real values
  instead of `***`. `sankh run`, its reports and the MCP server still mask
  them.

## [0.8.0] - 2026-10-13

### Added

- **Variables without a value are flagged.** A variable that is empty, still
  `changeme`, or not defined in the selected environment shows as an amber or
  red chip under the URL, is underlined in raw mode, and is counted in the top
  bar. Click a chip (or hover the underline) to set it in `.env.local`
  without leaving the request. Postman imports now fill placeholders with
  `changeme`. API: `GET /api/c/{id}/envs/{name}` reports `unset` per
  variable and `refs` with the status of every name the collection uses.
- **Variable suggestions.** Typing `$` or `${` in the URL, headers, body,
  curl flags, assertions or captures lists variables from the environment,
  `.env.local` and captures, with their values. Raw mode does the same and
  closes the brace.
- **Format JSON.** The **Body** tab has a **Format** button that indents JSON
  bodies, keeping bare `$VAR` references intact.

### Changed

- **Request editor layout.** The name, description and tags are an inline
  header instead of form fields, and headers, body, assertions, captures and
  settings are tabs with counts. The method is a pill joined to the URL, with
  **Save** and **Run** right beside it; the **Form** / **Raw** switch sits
  before the name. The top bar shows the collection and file path.
- **Secrets.** Token, password and key values have an eye toggle inside the
  field and a copy button. The environment manager has **Reveal secrets** and
  highlights values still set to `changeme`.

### Fixed

- Switching between **Form** and **Raw** (and saving) works when the UI runs
  from the Vite dev server.

## [0.7.0] - 2026-10-09

### Added

- **Image, HTML and XML previews.** The response **Body** tab now shows
  `image/*` responses as images (up to 2 MB, with their pixel size), renders
  HTML in a sandboxed preview, and indents XML the way it already did JSON.
  A **Preview** / **Raw** toggle switches back to the raw text. The HTML preview
  runs no scripts and loads no external CSS, images or fonts, so pages may look
  plain. API: results include `body_base64` for image responses; `sankh run
  --report json` and the MCP server leave it out.

## [0.6.1] - 2026-10-09

### Added

- **Open folder.** A collection's **⋯** menu has **Open folder**, which shows
  the collection in your file manager. Only offered when the server runs on
  your machine (loopback); `GET /api/info` reports it as `can_reveal`. API:
  `POST /api/c/{id}/reveal`.

### Fixed

- A collection's **⋯** menu no longer draws underneath the next collection's
  header.
- Collections no longer randomly show "No requests yet." when several load or
  refresh at once (for example right after a Postman import).

## [0.6.0] - 2026-10-06

### Added

- **Stop a running request or folder run.** While a run is in progress the
  editor's **Run** button becomes **Stop**, the run panel has a **Stop**
  button, and **Esc** stops it too. The request in flight is killed (with
  everything its shell started) and the rest are marked skipped; captures
  from requests that finished are kept. API: `POST /api/runs/{id}/cancel`.
  Results have a new `cancelled` outcome and summaries a `cancelled` count.
- **Per-request `@timeout`.** `# @timeout 500ms`, `10s`, `2m` (or a bare
  number of seconds) overrides `timeout` in `sankh.toml` for that request,
  and the form has a **Timeout** field. A timeout fails with
  `timed out after <duration>`.
- **Resizable columns.** Drag the borders between the file explorer, editor
  and response (or focus one and use the arrow keys; double-click resets).
  Widths are remembered.

### Changed

- **Multi-line descriptions.** **Description** is now a text area. Each line
  is saved as its own `# @description` line and joined back when read.
- **The Tags field explains itself:** tags pick requests in CI with
  `sankh run --tag smoke`.
- Timeouts and stops now kill the whole process group on Unix, so a `curl`
  started by the request file can no longer outlive its run.
- **Postman import asks where to create the collection.** The dialog now
  shows a **Where to create it** section right after the file pickers:
  **Save in** (a parent folder you can browse in the web UI too, not only in
  the desktop app) and **Folder name**, with the full path it will create, and
  the button names the folder (`Import to orders-api/`).
- **Imports default to `~/sankh-collections/<name>`** instead of a new folder
  directly in your home folder. The folder is created on the first import.

## [0.5.0] - 2026-10-06

### Added

- **`sankh mcp`: an MCP server for AI agents.** Add
  `{"command": "sankh", "args": ["mcp"]}` to any MCP client to expose the
  saved workspace (or `sankh mcp PATH...` for just those folders) over stdio.
  Tools: `list_collections`, `list_requests`, `show_request`,
  `list_environments` and `run`. It is read and run only: it never edits
  files and never grants trust (`SANKH_TRUST` does not apply), secrets are
  masked as in `sankh run`, and response bodies are truncated to 16 KB.
- **Duplicate environment.** In **Manage environments…**, **Duplicate**
  creates a copy of the selected environment's variables under a suggested
  name (`staging-copy`, then `staging-copy-2`, …) that you can edit first.

### Changed

- **Trust only lapses when the collection changes.** Moving git HEAD (a pull,
  or checking out a teammate's branch) no longer revokes trust if no file
  under the trusted folder differs from the trusted commit. When files did
  change, the error, the app banner and the MCP message list them. If git
  can't compute the diff, trust still lapses.
- **Refreshed app UI with one place for each action.** The header now has a
  single **Add collection** menu (Open folder…, Import from Postman…); the
  duplicate sidebar buttons and the header's **New request** and **Clear
  captures** are gone. Each collection has **+** (new request), **Run** and a
  **⋯** menu with **Manage environments…**, **Clear captures** and **Unlink**,
  so these always act on that collection. The editor keeps **Save** and
  **Run**; **Copy as curl**, **Copy to collection…** and **Delete file** moved
  into its **⋯** menu. Icons, menus with keyboard navigation, focus rings,
  status pills and a run progress bar replace the text glyphs.
- **Clearer environment picker.** The dropdown lists only real environments;
  the "no env" choice is gone (with a default set, it ran the default anyway),
  and the default is simply selected first. In **Manage environments…**,
  `.env.local` sits in its own **Local overrides** section, which applies on
  top of whichever environment is selected.

### Docs

- New **AI agents and MCP** page, [`llms.txt`](https://sankh.dev/llms.txt)
  for language models, and an agent skill in `skills/sankh/SKILL.md`.

## [0.4.0] - 2026-10-05

### Added

- **Manage environments in the UI.** A **Manage** button next to each
  collection's environment picker opens an editor for `environments/*.env`
  and `.env.local`: add, edit and remove variables (secret-looking values are
  masked until revealed), and create, copy, rename, delete or set the default
  environment. Saving keeps comments and `${VAR}` references as written.
- **Postman import creates `.env.local`.** Variables that requests use but
  neither the collection nor an imported environment defines are now listed
  in `.env.example` and the import report. Import also writes `.env.local`
  with sample values guessed from each name (`http://localhost:8080` for
  URLs, `1` for ids, `changeme` for tokens and the rest). An existing
  `.env.local` is never overwritten, even with `--force`.

## [0.3.0] - 2026-10-05

### Added

- **Import from Postman in the UI.** **Import Postman...** in `sankh serve`
  and the desktop app converts a Postman export (plus optional environments),
  shows the import report before writing, writes the new folder and adds it
  to the workspace. The desktop app picks the destination with the native
  folder dialog. Backed by `POST /api/import/postman`.
- **Homebrew cask for the desktop app**:
  `brew install --cask sankh-dev/tap/sankh-desktop`. The release workflow
  publishes it to the existing tap next to the CLI formula.

### Docs

- New **Assertions and chaining** guide: `@expect` examples (including
  arrays), `@capture` sources, and a worked multi-step flow based on the
  petstore example.

## [0.2.1] - 2026-10-03

### Fixed

- Desktop app (Linux AppImage): requests failed with `curl: symbol lookup
  error ... libnghttp2` because request files inherited the AppImage's
  `LD_LIBRARY_PATH`, which pointed the system `curl` at older bundled
  libraries. Request files now get the environment without the AppImage's
  paths.

## [0.2.0] - 2026-10-03

### Added

- **Desktop app** for macOS, Windows and Linux (Tauri 2). It is the web UI in
  a native window with a native folder picker. The server runs in-process on
  a random loopback port behind a per-launch token, and the app opens the
  saved workspace. Installers are attached to the GitHub release and are not
  code signed yet.
- **Workspaces**: `sankh serve` shows several collections side by side, each
  with its own environments, captured values, trust and runs.
  `sankh workspace add|list|remove` manages the saved workspace
  (`~/.config/sankh/workspace.toml`). `sankh serve A B` opens a session-only
  workspace.
- **Scratch**, a built-in, always-trusted collection for trying requests
  without a folder, plus **Copy to…** to move a request into a real
  collection.
- **`sankh import postman`** converts Postman v2.0/v2.1 collections and
  environments into a Sankh folder. Common test scripts become `@expect` and
  `@capture`, and secrets go to `.env.example` instead of being written to
  disk.
- UI: add-folder dialog with a directory browser, and per-collection
  sections in the sidebar.

### Changed

- The server API is now per collection, under `/api/c/{id}/...`.

## [0.1.1] - 2026-10-01

- Windows fixes for script paths and CLI tests.

## [0.1.0] - 2026-10-01

- First release: `sankh run`, `sankh serve`, `sankh init`, `sankh trust`.
