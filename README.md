# AI Business Engine

[繁體中文](README.zh-TW.md)

An AI-first code generation platform for full-stack applications. Developers describe their business in natural language, and AI assembles building blocks through MCP. The platform validates a single specification, then generates an independently deployable frontend, backend, database migrations and tests.

**Rust specification validation is implemented today.** This repository provides the [product and technical specification](SPEC.md) (in Traditional Chinese) and a [payment demo specification example](examples/payment-demo.json). The Builder MCP is available. Real payment processing is not yet integrated.

## Validating a Specification

Run `cargo test --locked` with a stable toolchain that supports Rust 2024. The currently supported format is the SQLite simulated payment format defined by [JSON Schema 0.1](schema.json), limited to the Taipei time zone and integer amounts in New Taiwan dollars.

```rust
let spec = business_engine::parse(include_str!("examples/payment-demo.json"))?;
assert_eq!(spec["spec_version"], "0.1");
```

For JSON that is already loaded, call `business_engine::validate(&spec)`. Structural or reference errors return the JSON Pointer of the first failing location and the reason, for example `/payments/0/entity: unknown entity`. After validating the operations a role may reference, the Runtime MCP allows only the queries that role has been granted.

When `payments` and `reports` are empty arrays and `seed` is omitted, the generator switches to data entity mode (optionally declare `required`, `unique` and `references` for required fields, tenant-scoped unique keys and cross-entity references). It produces only SQLite migrations, a generic CRUD API and Vue list and form views, with no order, ledger or payment entry points.

## The First Demo Scenario

> Build a payment management back office. Let sales staff view their own orders and let managers view team revenue. Use simulated transactions to demonstrate payments, refunds and report updates, then have AI query the same report.

1. The developer creates a project with the Builder MCP, previews the changes and generates Rust and Vue source code.
2. The presenter runs the executable for their platform and the browser opens the management interface. SQLite stores resettable fictional transactions, so the demo needs neither Docker nor an external database.
3. The presenter simulates a payment, a duplicate notification and a partial refund, then checks the orders and reports directly.
4. A manager queries the results through the Runtime MCP. With the same identity, period and currency, the AI and the screen should return the same figures.

## Design Highlights

| Aspect | Design direction |
| --- | --- |
| Business building blocks | Compose data models, operations, permissions, reports and pages, with field references checked across layers |
| Technology choices | Rust, Axum, Vue 3, TypeScript; SQLite first, PostgreSQL to be validated later |
| AI operations | The Builder MCP manages projects and the Runtime MCP performs business operations according to the signed-in identity; the first version uses stdio |
| Source code delivery | Builds independently and preserves handwritten code on regeneration |
| Security and acceptance | Deny by default, tenant isolation, idempotent transactions, reproducible tests and report reconciliation |

The design is inspired by the building blocks, whole-system validation and automated playtesting workflow of [AI RPG Engine](https://github.com/chiisen/ai-rpg-engine). Each project maintains its own business rules, and enterprise applications do not depend on the game engine.

## Builder MCP

After running `cargo install --path . --locked`, run `business-engine new payment-demo`, then start the stdio service with `business-engine mcp` inside the new directory. You can also start it in an empty directory and call `init_project`. The file is always `project.json` in the working directory.

Use `get_summary` to read the specification, and `list_blocks` and `get_schema` to look up supported fields. Call `validate` to check the current specification, or pass `spec` to try a candidate version. The following is input for `apply_changes`, which only performs a dry run by default. Once confirmed, add `"dry_run": false`. All existing values targeted by the JSON Pointers are replaced and written in one operation, only after validation passes.

```json
{"changes":[{"path":"/seed/orders","value":500}]}
```

`preview_diff` returns the lists of additions, removals and changes, along with a `revision`. Pass that value to `generate_code`, which replaces `generated/` only after the staged tests pass. The engine manages this directory, so keep handwritten files outside it. If there is a conflict, back up and move your manual edits out, restore the original generated files, then try again. Start builds only in a trusted working directory, because Cargo may read toolchain settings from parent directories.

## SQLite Migrations

The demo template uses the bundled SQLite of rusqlite 0.44 to run STRICT tables, foreign keys and transactional migrations. After evaluating the asynchronous entity mapping of SeaORM 2.0.4 and the cross-database query building of SeaQuery 1.0.2, the first version uses rusqlite directly to control connection PRAGMAs and SQLite-specific constraints. The cross-database behavior of those two packages has not been verified.

Currently a single orders entity is generated. New fields are added as nullable columns to preserve old data, while deletions and type changes require a backup and manual review first. On every startup, missing migrations are applied according to user_version, and databases with a newer version are rejected.

## Running the Orders Page

Install Node.js 26, npm and Rust before generating. Copy `generated/` to a separate directory and run the following commands inside it. The first build needs a network connection to download dependencies.

```sh
cd web
npm ci --ignore-scripts
npm run build
cd ..
cargo run --locked
```

Open the local URL listed in the terminal. This version uses local SQLite, and the order list of the demo specification is query-only. From the project root, you can run `cargo build --locked` followed by `python3 tests/browser.py`, which requires Playwright Chromium or a browser specified by CHROMIUM_PATH.

## Runtime MCP

The demo program and the Runtime MCP use the same demo SQLite database. Select a simulated identity with the `DEMO_ROLE` environment variable and run `payment-demo mcp`. When using portable demo data, run `payment-demo --portable mcp` from that working directory. sales can use list_orders, and manager can additionally use get_revenue_report. These are local simulated identities. Reports support Taipei time from 1980 onwards, with the start date inclusive and the end date exclusive.

`generate_seed` creates demo data in memory and returns figures for verification. `launch_preview` recompiles from the built-in templates and opens a loopback preview in a separate temporary directory, which is cleaned up on the next launch or when stdio ends. Neither accepts external databases, endpoints or credentials.

## Standalone Delivery

From the parent directory of the project, run `business-engine build payment-demo`. After specification validation, generation, the frontend build and Rust tests pass, the native executable is placed in `payment-demo/dist/`. The home page embeds the frontend, Noto Sans TC and the SQLite migrations. Include `web/FONT-LICENSE.txt` when distributing it.

Calling the Builder's `export_project` creates `export/` inside a generated project and does not overwrite an existing directory. The export contains only managed source code, migrations, lock files and build resources. Follow the steps in "Running the Orders Page" to rebuild from the export directory.

## Demo Data Maintenance

By default, the executable starts the demo and opens a browser. Set `DEMO_HEADLESS=1` to skip opening it automatically. The fixed data root is `.ai-business-engine` in the user's home directory (`%USERPROFILE%\.ai-business-engine` on Windows), or an absolute path set with `BUSINESS_ENGINE_HOME`. Demo data is at `apps/<project-id>/demo/demo.sqlite` and standalone data is at `apps/<project-id>/standalone/business.sqlite`. The fixed data is still used after the working directory or executable location changes. Builds with the same project identifier share that application data. Copies that need independent data should use a different project identifier or a different portable directory.

If the startup directory contains the old directory for that mode (`.payment-demo` or `.payment-standalone`), the program stops first and asks you to choose. Use `payment-demo --portable` or `payment-demo --portable standalone` to use the data in the working directory. Use `payment-demo --user-data` or `payment-demo --user-data standalone` to explicitly use the fixed directory. You must choose explicitly even if both locations already contain data, and the program keeps both for you to handle.

Stop all programs and MCP services connected to the same demo database before running the following commands. To maintain portable data, add `--portable` before `demo`. If the working directory contains old data but you want to maintain the fixed database, add `--user-data` before `demo`.

- `payment-demo demo --backup` creates a consistent backup.sqlite. Move any existing backup out first.
- `payment-demo demo --reset` shows the target, and rebuilds from the fixed seed only after you type YES.
- `payment-demo demo --restore` restores a backup of the same version after confirmation. It checks the demo identifier, integrity and foreign keys before restoring, and verifies record counts and amounts afterwards.

## Native Build Acceptance

The Native workflow can be run manually. Linux x64, Windows x64 and macOS ARM64 are each compiled and run on their corresponding runners, and packaged only after passing. A version tag requires all three to succeed and the release environment to have the necessary reviewers configured. A draft release is created only after approval. Releasing is blocked when this is not configured.

Windows ARM64 first requires validation of the native Rust, Node and browser toolchains. macOS x64 requires an available Intel runner. Linux ARM64 requires an ARM64 browser and native packages. These three are not yet part of acceptance, and cross-compilation is not treated as evidence of execution.

## Revenue Export

Add `"export":["csv","xlsx"]` to the revenue report and grant the role `revenue.read` and `revenue.export` individually. Download with `GET /revenue/csv?start=2026-01-31&end=2026-02-02`, or change csv to xlsx. The system rechecks authorization for the daily totals, with a maximum of 3,660 rows; narrow the period if you exceed it. The file omits order identifiers and personal data, and the audit table records only necessary information such as the operation identifier, format and row count.

`payment-demo standalone` uses a separate single-machine data directory, starts from an empty database and is limited to the sales identity. The build verifies the mode identifier of the database. For the optional server build and its configuration, see the [PostgreSQL documentation](POSTGRES.md) (in Traditional Chinese). It stops when the configuration is missing.

## Studio

Running `business-engine` (or `business-engine platform`) directly starts the standalone platform entry point, which shows the home dashboard, project creation and opening, recent projects and system settings. Modules that are not yet available are clearly marked "Coming soon" in the navigation, and `payment-demo` remains an independently runnable demo build. By default, the platform stores preferences and recent projects in `.ai-business-engine/preferences.sqlite` under the user's directory (set the data directory with `BUSINESS_ENGINE_HOME`, or the preferences database with `BUSINESS_ENGINE_STUDIO_PREFERENCES`).

The platform's database panel manages the portable data in the current project directory. Demo data in the fixed directory is backed up, reset and restored through the build's command line. The Builder and Studio preview databases each use their own temporary directory.

Run `business-engine studio` in the demo project directory to rearrange home page blocks by dragging or by moving them up and down. Statistic cards and trend charts can show gross receipts, refunds or net receipts. The preview uses isolated seed data and the same Vue components. Saving only updates the specification and does not overwrite generated builds. If a version saved by another tool is detected, the write is rejected; restart the editor to load the latest version. To test, run `node templates/web/studio-check.mjs <preview-url>` to verify dragging, binding and version conflicts. Run this test only in a disposable project.

Open "Settings" in Studio or the local management interface to choose system, light or dark theme, and Traditional Chinese or English. On first use it follows the system theme and displays Traditional Chinese. Switching keeps the open project, order filters, pagination and unsaved content. Language resources are embedded in the build and work offline.

Studio preferences are stored by default in `.ai-business-engine/preferences.sqlite` under the user's directory and are shared by that user's Studio projects. Use `BUSINESS_ENGINE_STUDIO_PREFERENCES` to specify another file. Generated local applications store preferences in the data directory of each mode, separate from transaction data.

To add an interface language, update these three places in order and run `npm run build` to verify that the translation keys are complete:

1. Add the language dictionary to `messages` in `templates/web/i18n.ts` (missing keys are checked at compile time with `Record<Message, string>`, and missing translations still fall back to `zh-TW` at runtime), and add the language code to `languages` and `setLanguage`.
2. Add the corresponding serialized value to the `Language` enum in `templates/src/preferences.rs` so that the local preferences API accepts the new language code.
3. Regenerate or rebuild to make sure Vite embeds the language resources, and add switching, fallback and narrow-screen checks to `templates/web/browser.mjs` and `templates/web/studio-check.mjs`.


Builder maintenance tools: use `find_references` with `target` (such as orders.amount) to look up reference locations, or use `diagnose` with a candidate `spec` to see the first error and a suggested fix. A .undo.json copy is kept before every write. `undo` verifies the version and previews the differences after restoring, without changing the database. `build_release` with no arguments only builds a local release and does not publish.

Advanced tools are exposed only when listed explicitly in `runtime_mcp.tools`. get_order uses the order scope and masks identifiers. get_dashboard, compare_periods, get_payment_statistics, list_failed_payments and get_reconciliation_report use the report scope, and the growth rate is null when the base period is zero. Reconciliation only checks local simulated ledger entries and transaction attempts for the specified period, with no provider transaction inquiry. export_report also requires a separate export grant, takes period and format, and returns the file bytes.

## Simulated Refund Requests

Add request_refund to runtime_mcp.tools, grant the requester role orders.list and checkout.request_refund, and set up a separate reviewer role with checkout.review. Create a request with order, request_key, amount and currency. The amount, transaction and currency cannot be modified in place; submit a new request instead. A request is valid for 15 minutes. The Runtime provides no approval or execution tools.

In a separate interactive terminal, run `payment-demo review <request-id>`, check the transaction and amount, then type APPROVE or REJECT. This entry point only changes the request and audit status and does not execute the refund automatically. The demo roles are simulated by local processes and cannot serve as formal proof of a person's identity.

## License

The engine is licensed under either of [Apache License 2.0](LICENSE-APACHE) or the [MIT License](LICENSE-MIT), at your option.

Templates, examples, `src/stdio.rs` and the code the engine writes into your projects and generated applications are also available under [MIT-0](LICENSE-MIT-0), so no attribution is required. Third-party materials keep their own licenses.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project, as defined in the Apache-2.0 license, shall be licensed as above (including MIT-0 for the parts listed), without any additional terms or conditions.
