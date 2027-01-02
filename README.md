# dearest

A basic Rust web API.

## Stack

- Rust (edition 2024), tokio, axum
- Postgres 18 with SeaORM
- SeaORM migrations in the `migration` crate
- `tower-http` request tracing
- Docker Compose to run the full stack

## Start the stack

```bash
docker compose up --build
```

The API listens on port 3000. To use a different host port, set `API_PORT`:

```bash
API_PORT=3002 docker compose up --build
```

Check that the API runs:

```bash
curl -i localhost:3000/health
```

The endpoint returns `200` and `{"status":"ok","db":"up"}` when the database is reachable. It returns `503` when the database is down.

Docker Compose also starts Mailpit, a local email server. The API sends email to it. Open `http://localhost:8025` to read the email, for example the verification email after a signup.

## Auth API

All bodies are JSON. An error has the body `{"error": "<code>"}`. A session cookie (`dearest_session`) identifies the user. A user must verify the email before the routes that are marked "Verified" work.

| Method and path | Who | Purpose |
| --- | --- | --- |
| `POST /auth/signup` | anyone | Create an account and a session. Send the verification email. |
| `POST /auth/login` | anyone | Start a session. |
| `POST /auth/logout` | anyone | End the session. |
| `GET /auth/me` | session | The user and the tenants of the user. |
| `POST /auth/verify-email` | anyone | Verify the email with a token. |
| `POST /auth/verify-email/resend` | session | Send a new verification email. |
| `POST /auth/password-reset` | anyone | Send a reset email. Always `202`. |
| `POST /auth/password-reset/confirm` | anyone | Set a new password with a token. Ends all sessions. |
| `GET /invites/{token}` | anyone | Show the tenant and the inviter of an invite. |
| `POST /invites/{token}/accept` | anyone | Accept an invite. A new user sends `name` and `password`. |
| `POST /tenants` | Verified | Create a tenant. |
| `GET /tenants/{tenant_id}` | Verified member | Tenant details. |
| `PUT /tenants/{tenant_id}` | Verified member | Set the `name` (1 to 200 characters) and the `wedding_date` (`YYYY-MM-DD`, year 2000 to 2100). The body must have both fields. A `wedding_date` of `null` removes the date. |
| `GET /tenants/{tenant_id}/members` | Verified member | List the members. |
| `GET /tenants/{tenant_id}/invites` | Verified member | List the open invites. |
| `POST /tenants/{tenant_id}/invites` | Verified member | Create an invite, or send it again. |
| `DELETE /tenants/{tenant_id}/invites/{invite_id}` | Verified member | Cancel an invite. |
| `GET /tenants/{tenant_id}/parties` | Verified member | All parties of the guest list, with their `name`, `tags`, guests and the `invite_token` of the personal invite link. Each guest has `tags` and `plus_ones`. |
| `POST /tenants/{tenant_id}/parties` | Verified member | Add 1 to 500 parties. Each party has 1 to 50 guests, and this count includes each plus one. A party can have a `name` and `tags`, and a guest can have `tags` and `plus_ones`. The API saves all of them or none of them. |
| `PUT /tenants/{tenant_id}/parties/{party_id}` | Verified member | Replace the `name`, the `tags`, the address and the guests of a party. A guest with an `id` keeps that `id`. A guest with the `id` `null` is new. A plus one stays with its host, and the API deletes it with the host. |
| `DELETE /tenants/{tenant_id}/parties/{party_id}` | Verified member | Delete a party and its guests. |
| `POST /tenants/{tenant_id}/events`, `PUT /tenants/{tenant_id}/events/{event_id}` | Verified member | Add or change an event. The body must have a `time_zone`, which is the IANA name of the time zone of the place, for example `Europe/London`. |
| `PUT /tenants/{tenant_id}/events/{event_id}/questions` | Verified member | Replace the `questions` of an event, in the order of the body: 20 or fewer. Each has an `id` (`null` for a new one), a `kind` (`text` or `choice`), a `label` (1 to 200 characters), `required` and `options`. A `choice` has 2 to 20 options with different labels, and a `text` has none. Each option has an `id` and a `label` (1 to 100 characters). The `kind` cannot change. The API deletes a question that is not in the body, with its answers. It also deletes the answers of a removed option. The save goes live without a publish. Each route that gives an event also gives its `questions`. |
| `GET /tenants/{tenant_id}/events/{event_id}/replies` | Verified member | The replies to an event, with `guest_id`, `attending`, `updated_at` and `answers`, in the order of `guest_id`. A guest without a reply is not in the list. |
| `GET /tenants/{tenant_id}/site` | Verified member | The site of the tenant, with its draft. `site` is `null` before the first save. |
| `PUT /tenants/{tenant_id}/site/settings` | Verified member | Set the `slug`, the `security_level` (`open` or `password`) and the `password`. Each field is optional, and the API does not change a field that is not in the body. The first save must have the `slug`. It makes the site and publishes it. The level `password` needs a password of 1 to 100 characters. |
| `PUT /tenants/{tenant_id}/site/draft` | Verified member | Save the draft. Send the `updated_at` of the draft that you changed. `409` if a different save occurred. `413` if the document is larger than 512 KB. |
| `POST /tenants/{tenant_id}/site/publish` | Verified member | Publish the draft. Send its `updated_at`. `409` if the draft is different. |

A user who is not a member of a tenant gets `404` on the routes of that tenant.

The API runs behind a proxy. It reads the client IP for the rate limits from the last entry of `X-Forwarded-For`. Do not open the API port to the internet.

## Internal port

The API also listens on a second port, 3001. The `sites` server reads a published site and saves the replies of a party on this port, over the private network.

| Method and path | Purpose |
| --- | --- |
| `GET /internal/sites/{slug}` | The published document, the publish date, the security level, the password, the tenant name, and the wedding date. `404` for an unknown slug and for a site that is not published. |
| `GET /internal/sites/{slug}/invites/{token}` | The party of a personal invite link: its `id`, and the `id`, `name` and `plus_ones` of each guest. A plus one has an `id` and a `name`, which is `null` until it is known. `404` for an unknown token and for a site that is not published. |
| `POST /internal/sites/{slug}/party-lookup` | Send `name`. The parties that have a guest with that full name, in the same form. The match ignores capital letters, accents and extra spaces. An empty list for no match. |
| `GET /internal/sites/{slug}/parties/{party_id}/rsvp` | The `names` of the party and its `events`, with the `questions` of each event and the `people` that have an invite. Each person has an `attending` reply and `answers`. `attending` is `null` without a reply. `answers` is an object from a question ID to a value. For a `choice` question, the value is the ID of the option. `404` for an unknown party and for a site that is not published. |
| `PUT /internal/sites/{slug}/parties/{party_id}/rsvp` | Send `replies` (`event_id`, `guest_id`, `attending`, `answers`) and `plus_one_names` (`guest_id`, `name`). A blank `name` removes the name. The API saves all of them or none of them, and gives the same body as the `GET`. `409` with `rsvp_changed` if an invite, a guest or a question is not there now. `400` with `invalid_reply` for bad answers (see below). |

Each item of `replies` must have `answers`, which can be empty. A save replaces the answers of each pair of an event and a guest in `replies`. A pair that is not in `replies` keeps its reply and its answers. With `attending: false`, the API ignores the `answers` of the body and deletes the old ones.

The API removes the spaces at the ends of each answer, and a blank answer is no answer. A required question needs an answer. A `text` answer has 500 characters or fewer. A `choice` answer is the ID of an option of the question. If answers are bad, the API saves nothing and gives one problem for each of them. The `code` is `required`, `too_long` or `unknown_option`:

```json
{
  "error": "invalid_reply",
  "problems": [{ "event_id": "…", "guest_id": "…", "question_id": "…", "code": "required" }]
}
```

This port has no session check, and its routes are not in the OpenAPI spec. In production, do not give the internal port a domain or a published port. Its responses hold the site password, the gated pages and the names of guests.

Docker Compose publishes the port only on `127.0.0.1`. To use a different host port, set `INTERNAL_PORT`.

## Environment variables

The API reads these in `src/config.rs`. It also loads a `.env` file if one exists. See `.env.example`.

| Name | Default | Use |
| --- | --- | --- |
| `DATABASE_URL` | none (required) | Postgres connection string |
| `BIND_ADDR` | `0.0.0.0:3000` | Address the API binds to |
| `INTERNAL_BIND_ADDR` | `0.0.0.0:3001` | Address of the internal port. Only the private network must reach it |
| `DB_MAX_CONNECTIONS` | `10` | Maximum size of the database connection pool |
| `CORS_ALLOWED_ORIGINS` | `https://app.dearest.rsvp` | Browser origins that may call the API. Separate origins with a comma |
| `APP_BASE_URL` | `https://app.dearest.rsvp` | Base URL for links in email |
| `SMTP_HOST` | none (required) | SMTP server |
| `SMTP_PORT` | `465` | SMTP port |
| `SMTP_USERNAME` | none | SMTP user |
| `SMTP_PASSWORD` | none | SMTP password. Keep it secret |
| `SMTP_TLS` | `true` | Use TLS. Set to `false` for Mailpit |
| `EMAIL_FROM` | `Dearest <hello@dearest.rsvp>` | Sender of email |
| `COOKIE_SECURE` | `true` | Set the `Secure` attribute on the session cookie |
| `RUST_LOG` | `info,tower_http=debug` | Log filter |
| `API_PORT` | `3000` | Host port that Docker Compose publishes |
| `INTERNAL_PORT` | `3001` | Host port on `127.0.0.1` that Docker Compose publishes for the internal port |

## Run the API on the host

You need a Rust toolchain and a macOS or Linux C toolchain. Start only the database:

```bash
docker compose up -d db
export DATABASE_URL=postgres://postgres:postgres@localhost:5432/dearest
cargo run
```

The API applies pending migrations when it starts.

## Migrations

The migration list is in `migration/src/lib.rs`. It has these migrations:

| Migration | Tables |
| --- | --- |
| `m20261114_000001_create_auth_tables` | `users`, `tenants`, `user_tenant_memberships`, `sessions`, `email_tokens`, `invites` |
| `m20261127_000001_create_sites_table` | `sites` |
| `m20261229_000001_add_wedding_date` | `tenants` (adds the `wedding_date` column) |
| `m20261229_000002_create_guest_tables` | `parties`, `guests` |
| `m20270101_000001_add_guest_invite_links` | `parties` (adds the `invite_token` column), `sites` (removes the level `pin`) |
| `m20270101_000002_add_party_names_and_plus_ones` | `parties` (adds `name` and `tags`), `guests` (adds `tags` and `plus_one_of_guest_id`) |
| `m20270101_000003_create_event_tables` | `wedding_events`, `event_invites` |
| `m20270102_000001_add_event_time_zone` | `wedding_events` (adds the `time_zone` column) |
| `m20270102_000002_create_rsvps_table` | `rsvps` |
| `m20270103_000001_create_question_tables` | `event_questions`, `rsvp_answers` |

Install the SeaORM CLI one time:

```bash
cargo install sea-orm-cli
```

Create a migration:

```bash
sea-orm-cli migrate generate create_example_table
```

Add the new migration to `Migrator::migrations()` in `migration/src/lib.rs`. Then run the migrations:

```bash
sea-orm-cli migrate up
```

`sea-orm-cli` reads `DATABASE_URL` from the environment.

### Roll back the API

The database stores the name of each migration that ran. After the API deploys, the new API runs `m20270103_000001_create_question_tables` at its first start. The previous API image does not have the file of this migration. If you deploy it again, it stops at the start (`Migrator::up`) with an error such as `Migration file of version 'm20270103_000001_create_question_tables' is missing`. The whole API is then down.

Prefer to roll forward: correct the fault, and deploy a new image.

Warning: `down` deletes all questions of all events and all answers of the guests. The events, the invites, the replies, the parties, the guests and the sites stay.

Warning: `migration down -n 1` removes the last migration that ran. If the new migration did not run, the last migration is an older one, and its `down` deletes data. For `m20270102_000002_create_rsvps_table`, all replies of the guests are lost. For `m20270102_000001_add_event_time_zone`, the time zones of all events are lost. For `m20270101_000003_create_event_tables`, all events and invites are lost. For `m20270101_000002_add_party_names_and_plus_ones`, all party names, all tags, all guests without a name and all links from a plus one to its host are lost. Always do step 4 before step 5.

To go back to the previous API image:

1. Roll back the two web images (web and `sites`) before you change the API. In Dokploy, set the image tag of each application to the last commit SHA before the change for questions, and deploy it. CI builds an image only for a commit that changes it, so the two SHAs can be different. Find them in the GitHub packages of the web repository. The new web images need the questions in the responses of the API. The old API does not give them, so the new pages do not work correctly with it. Until step 6, the new API rejects each reply from the old `sites` image, and the guest sees "We could not save your reply. Try again." This also occurs at a release, after the API deploys and before `sites` deploys. No saved data is lost.
2. Keep the new API image. The old image cannot run `down` or `status`, because it does not have the migration files.
3. In Dokploy, stop the new API service. If the service stays active, an automatic restart runs the migrations again after `down`.
4. Check the migrations in a temporary container of the new image. The container must reach the database. In a default Dokploy setup, the network is `dokploy-network`. Check the name on the server. Get `DATABASE_URL` from the environment of the API application.

   ```bash
   docker run --rm --network <database network> -e DATABASE_URL='<connection string>' \
     ghcr.io/<owner>/dearest.rsvp-api:<new commit SHA> migration status
   ```

   The output shows the status of each migration. This is the output when the latest migration ran:

   ```text
   Migration 'm20261114_000001_create_auth_tables'... Applied
   Migration 'm20261127_000001_create_sites_table'... Applied
   Migration 'm20261229_000001_add_wedding_date'... Applied
   Migration 'm20261229_000002_create_guest_tables'... Applied
   Migration 'm20270101_000001_add_guest_invite_links'... Applied
   Migration 'm20270101_000002_add_party_names_and_plus_ones'... Applied
   Migration 'm20270101_000003_create_event_tables'... Applied
   Migration 'm20270102_000001_add_event_time_zone'... Applied
   Migration 'm20270102_000002_create_rsvps_table'... Applied
   Migration 'm20270103_000001_create_question_tables'... Applied
   ```

5. Read the status of `m20270103_000001_create_question_tables`.
   - If the status is `Applied`, run the same command with `migration down -n 1` in place of `migration status`. The output must say `Rolling back migration 'm20270103_000001_create_question_tables'`. If it names a different migration, stop and ask for help.
   - If the status is `Pending`, do not run `down`. The new tables do not exist. Go to step 6.
6. Deploy the old API image: in Dokploy, set the image tag to the old commit SHA. Start the service.
7. Revert the change on API `main`. If you do not, the next deploy applies the migrations again.
8. After the revert deploys, set the image tag of the API in Dokploy to `latest` again. Do not leave the old commit SHA as the tag.
9. Revert the change on web `main`. After the revert deploys, set the image tags of web and `sites` to `latest` again.

`-n 1` removes only the last migration that ran. If a later release adds more migrations, count them and change the number.

Do not only delete the rows in `seaql_migrations`. The tables stay, so the next deploy of the new code fails when it tries to make them (`relation "event_questions" already exists`).

## Tests

Some tests use a mock database. The integration tests need Postgres. Start it first:

```bash
docker compose up -d db
cargo test --workspace
```

Each integration test makes its own database on the server in `TEST_DATABASE_URL`. The default is `postgres://postgres:postgres@localhost:5432/postgres`. Run `docker compose down -v` to remove the test databases.

## OpenAPI spec

The server sends the API spec at `GET /openapi.json`. The code builds the spec in `src/openapi.rs`. No file in this repository holds a copy.

Other repositories make their API client from the deployed spec at `https://api.dearest.rsvp/openapi.json`. They do not keep a copy. A change to the API reaches a client after the API deploys.

```mermaid
flowchart LR
    code["Rust code and utoipa annotations"] --> route["GET /openapi.json"]
    route --> live["api.dearest.rsvp"]
    live --> web["dearest.rsvp-web: yarn install makes the client"]
    live --> other["Future repository: makes its own client"]
```

Run the API on your computer and read `http://localhost:3000/openapi.json` to see a change before it deploys.

Two checks keep the spec usable:

- The tests in `tests/openapi_route.rs` and `src/openapi.rs` run in CI on each pull request.
- The `publish` job calls the deployed `/openapi.json` after each deploy and fails if the spec is not usable.

## Git hooks

The repository has Git hooks in `.githooks/`. Turn them on one time in each clone:

```bash
git config core.hooksPath .githooks
```

- `pre-commit` runs `cargo fmt --all --check`.
- `pre-push` runs `cargo clippy --workspace --all-targets -- -D warnings`.

These are the same checks that CI runs on a pull request. To skip a hook one time, add `--no-verify` to the Git command.

## Layout

- `src/config.rs`: configuration struct, read from the environment
- `src/lib.rs`: router, health route, and state
- `src/main.rs`: start-up, database connection, server, and shutdown
- `src/error.rs`: `AppError` and the error codes
- `src/auth/`: passwords, tokens, sessions, extractors, and the `/auth` routes
- `src/email/`: `EmailSender` trait, SMTP sender, test sender, and templates
- `src/tenants.rs`: `/tenants` routes
- `src/invites.rs`: `/invites` routes and the invite routes of a tenant
- `src/identify.rs`: how a guest proves which party they are: the invite link and the name search
- `src/sites.rs`: the site routes of a tenant, the slug rules, the default document, the document checks, and the publish
- `src/internal.rs`: the routes of the internal port
- `src/rsvps.rs`: the replies and the answers of one party to its events, and the replies to one event
- `src/questions.rs`: the questions of an event
- `src/rate_limit.rs`: client IP extractor and rate limits
- `src/cleanup.rs`: the hourly task that deletes old rows
- `src/entities/`: SeaORM entities, generated from the database. `src/entities/sites.rs` and `src/entities/event_questions.rs` are exceptions: a person writes them by hand. If you generate the entities again, keep their enums (`SecurityLevel`, `QuestionKind`), the `QuestionOptions` type and their derives
- `migration/`: migration crate and its CLI binary
- `tests/`: integration tests
- `.githooks/`: Git hooks for format and lint checks
- `Dockerfile`: multi-stage build with cargo-chef dependency caching
