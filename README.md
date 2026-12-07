![Laravel Rust Quebec Requests](banners/laravel-rust-quebec-requests.png)

# Laravel Rust Quebec Requests

[![Release](https://img.shields.io/github/v/release/jeffersongoncalves/laravel-rust-quebec-requests?style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-quebec-requests/releases)
[![Tests](https://img.shields.io/github/actions/workflow/status/jeffersongoncalves/laravel-rust-quebec-requests/tests.yml?branch=main&label=tests&style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-quebec-requests/actions/workflows/tests.yml)
[![License](https://img.shields.io/github/license/jeffersongoncalves/laravel-rust-quebec-requests?style=flat-square)](LICENSE.md)

Quebec Law 25 privacy requests (ss. 27 to 34) for [Laravel for Rust](https://laravel.com/rust): open a request, verify the requester, fulfil access and portability (a JSON export in a structured, commonly used format written to a disk, s. 27) and deletion (the privacy engine's anonymization, s. 28) on their own, answer the other rights by hand, track the 30-day deadline (an unanswered request is deemed refused, s. 32) and list overdue requests. Exports and deletion run on [laravel-rust-privacy](https://github.com/jeffersongoncalves/laravel-rust-privacy) over the models declared on [laravel-rust-quebec](https://github.com/jeffersongoncalves/laravel-rust-quebec).

Rust port of [jeffersongoncalves/laravel-quebec-requests](https://github.com/jeffersongoncalves/laravel-quebec-requests).

> Laravel for Rust is in beta (0.x). This crate follows it and may break with it until 1.0.

## Installation

```toml
[dependencies]
laravel-rust-quebec = { git = "https://github.com/jeffersongoncalves/laravel-rust-quebec" }
laravel-rust-quebec-requests = { git = "https://github.com/jeffersongoncalves/laravel-rust-quebec-requests" }
```

```rust
use laravel_rust_quebec::{Field, ModelSpec, QuebecServiceProvider, Strategy};
use laravel_rust_quebec_requests::QuebecRequestsServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(
            QuebecServiceProvider::new()
                .model(ModelSpec::new("User", "users").field(Field::new("email").anonymize(Strategy::Mask)))
                .model(ModelSpec::new("Order", "orders").field(Field::new("address"))),
        );
        // A person's data: their own row (a model named like the subject's kind) plus related rows.
        providers.add(QuebecRequestsServiceProvider::new().related("Order", "user_id"));
    })
```

The provider adds the `quebec_requests` migration and `quebec:requests-overdue` (schedule it daily if you want a reminder).

| Env | Default | |
|---|---|---|
| `QUEBEC_REQUESTS_DEADLINE_DAYS` | `30` | Days to answer in writing (s. 32) |
| `QUEBEC_REQUESTS_EXTENSION_DAYS` | unset | The private sector act has no extension: `extend` refuses unless you set one |
| `QUEBEC_REQUESTS_DISK` | default disk | Where exports are written |
| `QUEBEC_REQUESTS_DIRECTORY` | `quebec/requests` | Directory of the export files |

## Usage

Types: `Access`, `Portability` (s. 27), `Rectification`, `Deletion` (s. 28), `Deindexation` (s. 28.1), `AutomatedDecision` (s. 12.1).

```rust
use laravel_rust_quebec_requests::{self as requests, RequestType, Requester};
use laravel_rust_privacy::Subject;

let mut request = requests::open(RequestType::Access, None, Requester {
    name: Some("Ana".into()),
    email: Some("ana@example.com".into()),
    details: None,
}).await?;

requests::verify(&mut request, Some(&Subject::new("User", user.id))).await?;  // identity checked
requests::fulfil(&mut request, Some("Sent by email")).await?;                   // writes quebec/requests/request-1.json
request.export_path;                                                             // Some("quebec/requests/request-1.json")

// Deletion: fulfil() anonymizes every record of the person.
// Rectification, de-indexation and automated decisions are answered by hand:
requests::complete(&mut request, Some("Link de-indexed.")).await?;
requests::reject(&mut request, "Identity not confirmed").await?;   // give the reasons and the remedy (s. 34)

requests::overdue().await?;                 // open requests past due_at: deemed refused
requests::export(&subject).await?;          // {"User": [{..}], "Order": [{..}, {..}]}
requests::erase(&subject).await?;           // number of records anonymized
```

## Errors

Every function returns `laravel::Result`. `fulfil` fails for a closed or unverified request, a type answered by hand, or a request without a person; `complete` and `reject` fail for a closed request; `extend` fails without `QUEBEC_REQUESTS_EXTENSION_DAYS`, and for a closed, already extended or overdue request. Deletion follows each field's strategy and is tombstoned and audited by the engine.

Differences from the PHP package: subjects are `Subject { kind, id }` (no morph relation) and related records are declared with `.related(model, column)` instead of a `ResolvesPerson` contract; there are no events (read the returned request, or call `overdue()`).

## Testing

```bash
cargo test
```

On Windows, run the database tests in Docker (`rust:1`); SQLite paths on `D:\` trip the test database.

## License

The MIT License (MIT). See [LICENSE](LICENSE.md).
