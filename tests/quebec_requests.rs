use laravel::config::Env;
use laravel::db::{self, values};
use laravel::testing::prelude::*;
use laravel_rust_privacy::Subject;
use laravel_rust_quebec::{Field, ModelSpec, QuebecServiceProvider, Strategy};
use laravel_rust_quebec_requests::{
    QuebecRequestsServiceProvider, RequestType, Requester, complete, export, extend, fulfil, open,
    overdue, reject, verify,
};

fn app(days: &'static str, extension: &'static str) -> Application {
    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "testing"),
            (
                "APP_KEY",
                "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            ),
            ("SESSION_DRIVER", "memory"),
            ("DB_CONNECTION", "primary"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("QUEBEC_REQUESTS_DEADLINE_DAYS", days),
            ("QUEBEC_REQUESTS_EXTENSION_DAYS", extension),
        ]))
        .with_providers(|providers| {
            providers.add(
                QuebecServiceProvider::new()
                    .model(
                        ModelSpec::new("User", "users")
                            .field(Field::new("email").anonymize(Strategy::Mask)),
                    )
                    .model(ModelSpec::new("Order", "orders").field(Field::new("address"))),
            );
            providers.add(QuebecRequestsServiceProvider::new().related("Order", "user_id"));
        })
        .refresh_database()
        .create()
}

async fn seed() -> laravel::Result<()> {
    let connection = db::default_connection()?;
    connection
        .schema()
        .create("users", |table| {
            table.id();
            table.string("email").nullable();
            table.timestamps();
        })
        .await?;
    connection
        .schema()
        .create("orders", |table| {
            table.id();
            table.big_integer("user_id");
            table.string("address").nullable();
            table.timestamps();
        })
        .await?;
    db::table("users")
        .insert(values! { email: "ana@example.com" })
        .await?;
    for address in ["Rue A, 1", "Rue B, 2"] {
        db::table("orders")
            .insert(values! { user_id: 1_i64, address: address })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn access_exports_and_deletion_erases_the_persons_records() {
    app("30", "")
        .scope(async || {
            seed().await?;
            laravel::storage::fake("local")?;
            let ana = Subject::new("User", 1);

            let mut access = open(RequestType::Access, None, Requester::default()).await?;
            assert!(fulfil(&mut access, None).await.is_err(), "not verified yet");
            verify(&mut access, Some(&ana)).await?;
            fulfil(&mut access, Some("Sent by email")).await?;
            assert_eq!(access.status, "completed");
            assert_eq!(
                access.export_path.as_deref(),
                Some("quebec/requests/request-1.json")
            );
            let file = laravel::storage::default_disk()?
                .get(access.export_path.as_deref().unwrap())
                .await?;
            assert!(String::from_utf8_lossy(&file).contains("Rue B, 2"));

            let mut deletion =
                open(RequestType::Deletion, Some(&ana), Requester::default()).await?;
            verify(&mut deletion, None).await?;
            fulfil(&mut deletion, None).await?;
            let data = export(&ana).await?;
            assert_eq!(data["User"][0]["email"], "a**************");
            assert!(data["Order"][0]["address"].is_null());
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn thirty_days_and_no_extension_by_default() {
    app("30", "")
        .scope(async || {
            let mut request = open(RequestType::Deindexation, None, Requester::default()).await?;
            let days = request.due_at.duration_since(request.created_at).as_secs() / 86_400;
            assert!((29..=30).contains(&days), "30 days, got {days}");
            assert!(
                extend(&mut request, "Complex").await.is_err(),
                "the act has no extension"
            );
            verify(&mut request, Some(&Subject::new("User", 1))).await?;
            assert!(
                fulfil(&mut request, None).await.is_err(),
                "answered by hand"
            );
            complete(&mut request, Some("Link de-indexed.")).await?;

            let mut rectification =
                open(RequestType::Rectification, None, Requester::default()).await?;
            reject(&mut rectification, "Identity not confirmed").await?;
            assert_eq!(rectification.status, "rejected");
            assert!(complete(&mut rectification, None).await.is_err());
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn overdue_and_an_optional_extension() {
    app("0", "10")
        .scope(async || {
            let mut late = open(RequestType::AutomatedDecision, None, Requester::default()).await?;
            assert_eq!(overdue().await?.len(), 1, "deadline of 0 days");
            assert!(
                extend(&mut late, "Complex").await.is_err(),
                "past its deadline"
            );
            complete(&mut late, None).await?;
            assert!(overdue().await?.is_empty());
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
    app("30", "10")
        .scope(async || {
            let mut request = open(RequestType::Portability, None, Requester::default()).await?;
            extend(&mut request, "Numerous requests").await?;
            let days = request.due_at.duration_since(request.created_at).as_secs() / 86_400;
            assert!((39..=40).contains(&days), "40 days, got {days}");
            assert!(extend(&mut request, "Again").await.is_err(), "only once");
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}
