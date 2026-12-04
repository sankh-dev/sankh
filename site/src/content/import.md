# Import

Sankh converts a Postman collection or an OpenAPI 3 document into a folder of
curl files. To bring a single request into the UI instead, choose **+** (new
request) on a collection or folder and paste its `curl` command.

## Postman

```
sankh import postman COLLECTION.json|URL [--env ENV.json]... [-o DIR] [--force] [--json]
```

Converts a Postman Collection v2.0 or v2.1 export into a Sankh folder. The
collection argument can be a file or an `http`/`https` URL. Environment
exports stay files.

```bash
sankh import postman "My API.postman_collection.json" \
  --env dev.postman_environment.json --env prod.postman_environment.json \
  -o my-api
sankh run my-api --env dev --check
sankh run my-api --env dev
```

## From the app

The [web UI](serve.md) and the [desktop app](desktop.md) do the same
conversion without a terminal:

1. Choose **Add collection > Import from Postman…** or **Import from OpenAPI…**
   in the header.
2. Pick the exported collection, or type its URL and choose **Load**. Add
   environment exports only for a Postman import. An OpenAPI import has no
   environment files: servers in the spec become the environments. The URL is
   downloaded by the Sankh server (a browser fetch is blocked by CORS on most
   public specs). Only `http` and `https` are accepted, and a link-local
   address such as the cloud metadata service is refused.
3. Under **Where to create it**, choose the parent folder in **Save in**
   (**Browse...** in the web UI, **Choose...** in the desktop app) and the
   **Folder name**. It defaults to `~/sankh-collections/<collection-name>`
   (created on the first import), and the dialog shows the full path it will
   create. If that folder is not
   empty, tick the overwrite box to write into it anyway.
4. Review the import report: request and folder counts, renamed variables,
   the values to set in `.env.local`, and warnings for each file. Nothing is
   written yet.
5. Choose **Import** (the button names the folder). The new collection is added to the workspace
   and selected.

The destination cannot be inside, or contain, a collection that is already
open.

### Environments into an existing collection

To add Postman environments to a collection you already have, choose
**Import Postman environments…** in the collection's **⋯** menu and pick one
or more environment exports. Before anything is written, the dialog lists per
environment which variables will be added, updated or left unchanged.
Secrets can go to `.env.local` instead of the committed env file. Variable
names are renamed the same way as in a full import (`baseUrl` becomes
`BASE_URL`).

## What gets converted

| Postman | Sankh |
| --- | --- |
| Folders | Directories |
| Requests | Numbered `.sh` files, one `curl` command each |
| Collection and environment variables | `environments/*.env` |
| `{{baseUrl}}` | `${BASE_URL}` |
| Auth (bearer, basic, API key) | Explicit headers, `-u`, or a query parameter |
| Common test-script statements | `@expect` and `@capture` |

Test-script statements that convert include:

- `pm.response.to.have.status(201)` becomes `@expect status 201`.
- `pm.environment.set("token", pm.response.json().token)` becomes
  `@capture TOKEN=.token`.
- Simple `pm.expect(...).to.eql(...)` checks become `@expect json ...`.

Sankh does not run JavaScript. Anything else in a script is kept as comments in
the request file and listed in the import report, so you can see what still
needs a manual look.

## OpenAPI

```
sankh import openapi SPEC.yaml|URL [-o DIR] [--force] [--json]
```

Reads an OpenAPI 3.0 or 3.1 document, JSON or YAML, from a file or an
`http`/`https` URL. Swagger 2.0 is rejected;
convert it to OpenAPI 3 first. One operation becomes one request. The import
report lists anything that was dropped or approximated.

```bash
sankh import openapi openapi.yaml -o my-api
sankh import openapi https://example.com/openapi.json -o my-api
sankh run my-api --check
```

| OpenAPI | Sankh |
| --- | --- |
| `info.title` | Collection name |
| Tags | Directories (an operation goes in its first tag) |
| Operations | Numbered `.sh` files, one `curl` command each |
| `servers` | `environments/*.env`, each with `BASE_URL` |
| `{id}` path parameters | `${ID}` |
| Security (bearer, basic, API key, OAuth2, OpenID) | `Authorization`, `-u`, a query parameter, or `-b` |
| A success response | `@expect status`, the lowest 2xx code |
| GET and HEAD | `@safe` |

A server URL such as `https://{host}/v1` uses the variable's default. A
variable with no default stays inside `BASE_URL` as `${HOST}`. Environment
values are not expanded again, so set `BASE_URL` itself when that happens.

Request bodies prefer `application/json`, then form bodies, then plain text.
The body is the spec's example when it has one, otherwise a small sample
generated from the schema. Optional parameters are included only when they
have an example or a default. Local `#/` references are resolved. External
files, webhooks, callbacks, and response bodies are not imported; the report
says so.

## Secrets

Secret values and literal credentials are never written to disk. Their names
go into `.env.example`; set the values in `.env.local`, which the generated
`.gitignore` excludes.

Variables that requests use but neither the collection nor an imported
environment defines are listed the same way, so nothing goes missing silently
when you import without environment files.

Import also creates `.env.local` with a sample value for each of these
variables, guessed from its name: `http://localhost:8080` for `*_URL` and
`*_HOST`, `1` for `*_ID`, `user@example.com` for `*_EMAIL`, and `changeme` for
tokens, keys, passwords and anything else. Replace them before real use, in the
file or from **Manage environments…** in the collection's **⋯** menu in the UI.

## Safety

Import never writes into a non-empty folder unless you pass `--force`. An
existing `.env.local` is never overwritten, even with `--force`. Use
`--json` to get the import report in machine-readable form.
