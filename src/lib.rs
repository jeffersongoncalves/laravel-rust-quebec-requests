//! Quebec Law 25 privacy requests (ss. 27 to 34) for Laravel for Rust: open a request, verify the
//! requester, fulfil access and portability (a JSON export on a disk) or deletion (the privacy
//! engine's anonymization) on its own, answer the other rights by hand, track the 30-day
//! deadline (an unanswered request is deemed refused, s. 32; no extension unless you set one)
//! and list overdue requests (`quebec:requests-overdue`).

use laravel::config::{Config, Env};
use laravel::console::clap;
use laravel::container::Registrar;
use laravel::db::{self, col};
use laravel::foundation::ServiceProvider;
use laravel::model::{create, model, update};
use laravel::time::{Timestamp, ToSpan};
use laravel_rust_privacy::{Key, Record, Subject};
use serde_json::{Map, Value};

/// Rights of the person concerned under Quebec's private sector privacy act (Law 25).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestType {
    /// s. 27: access the information.
    Access,
    /// s. 27: in a structured, commonly used technological format.
    Portability,
    /// s. 28: rectify inaccurate, incomplete or equivocal information.
    Rectification,
    /// s. 28: delete outdated, unjustified or illegally collected information.
    Deletion,
    /// s. 28.1: cease dissemination, de-index a hyperlink.
    Deindexation,
    /// s. 12.1: the information, reasons and factors behind an automated decision.
    AutomatedDecision,
}

impl RequestType {
    pub const ALL: [Self; 6] = [
        Self::Access,
        Self::Portability,
        Self::Rectification,
        Self::Deletion,
        Self::Deindexation,
        Self::AutomatedDecision,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Access => "access",
            Self::Portability => "portability",
            Self::Rectification => "rectification",
            Self::Deletion => "deletion",
            Self::Deindexation => "deindexation",
            Self::AutomatedDecision => "automated_decision",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    /// Types [`fulfil`] handles on its own; the others are answered by hand, then [`complete`].
    #[must_use]
    pub fn is_automatic(self) -> bool {
        matches!(self, Self::Access | Self::Portability | Self::Deletion)
    }
}

/// `pending`, `completed` or `rejected`.
pub const PENDING: &str = "pending";
pub const COMPLETED: &str = "completed";
pub const REJECTED: &str = "rejected";

#[model(table = "quebec_requests")]
pub struct PrivacyRequest {
    pub id: i64,
    pub subject_type: Option<String>,
    pub subject_id: Option<String>,
    pub requester_name: Option<String>,
    pub requester_email: Option<String>,
    /// A [`RequestType`] as text.
    pub r#type: String,
    /// [`PENDING`], [`COMPLETED`] or [`REJECTED`].
    pub status: String,
    pub details: Option<String>,
    pub response: Option<String>,
    pub export_path: Option<String>,
    pub due_at: Timestamp,
    pub extended_at: Option<Timestamp>,
    pub extension_reason: Option<String>,
    pub verified_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl PrivacyRequest {
    #[must_use]
    pub fn kind(&self) -> Option<RequestType> {
        RequestType::parse(&self.r#type)
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.status == PENDING
    }

    #[must_use]
    pub fn is_verified(&self) -> bool {
        self.verified_at.is_some()
    }

    #[must_use]
    pub fn is_overdue(&self) -> bool {
        self.is_open() && self.due_at < Timestamp::now()
    }

    #[must_use]
    pub fn subject(&self) -> Option<Subject> {
        Some(Subject::new(
            self.subject_type.clone()?,
            self.subject_id.clone()?,
        ))
    }
}

/// Who asks, when not (yet) a known user.
#[derive(Debug, Clone, Default)]
pub struct Requester {
    pub name: Option<String>,
    pub email: Option<String>,
    pub details: Option<String>,
}

/// Package config, from `QUEBEC_REQUESTS_*`.
#[derive(Debug, Clone)]
pub struct RequestsConfig {
    /// `QUEBEC_REQUESTS_DEADLINE_DAYS`, default 30 (s. 32).
    pub deadline_days: i64,
    /// `QUEBEC_REQUESTS_EXTENSION_DAYS`, unset by default: the private sector act has no
    /// extension, so [`extend`] refuses unless you set one.
    pub extension_days: Option<i64>,
    /// `QUEBEC_REQUESTS_DISK` (the default disk when unset) and `QUEBEC_REQUESTS_DIRECTORY`
    /// (`quebec/requests`).
    pub disk: Option<String>,
    pub directory: String,
    /// Other models holding a subject's data: (privacy model name, column holding the subject id).
    pub related: Vec<(String, String)>,
}

fn config() -> RequestsConfig {
    laravel::config::config()
        .section::<RequestsConfig>()
        .clone()
}

fn closed(request: &PrivacyRequest) -> laravel::Result<()> {
    if request.is_open() {
        return Ok(());
    }
    Err(laravel::Error::msg(format!(
        "Request [{}] is already closed.",
        request.id
    )))
}

fn add_days(at: Timestamp, days: i64) -> laravel::Result<Timestamp> {
    Ok(at
        .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
        .checked_add(days.days())?
        .timestamp())
}

/// Open a request, due in `deadline_days`.
///
/// # Errors
///
/// When the insert fails.
pub async fn open(
    kind: RequestType,
    subject: Option<&Subject>,
    requester: Requester,
) -> laravel::Result<PrivacyRequest> {
    let due_at = add_days(Timestamp::now(), config().deadline_days)?;
    create!(PrivacyRequest {
        subject_type: subject.map(|s| s.kind.clone()),
        subject_id: subject.map(|s| s.id.clone()),
        requester_name: requester.name,
        requester_email: requester.email,
        r#type: kind.as_str(),
        status: PENDING,
        details: requester.details,
        response: None::<String>,
        export_path: None::<String>,
        due_at,
        extended_at: None::<Timestamp>,
        extension_reason: None::<String>,
        verified_at: None::<Timestamp>,
        completed_at: None::<Timestamp>,
    })
    .await
}

/// Mark the requester's identity as checked, attaching the subject when given.
///
/// # Errors
///
/// When the update fails.
pub async fn verify(
    request: &mut PrivacyRequest,
    subject: Option<&Subject>,
) -> laravel::Result<()> {
    let (kind, id) = match subject {
        Some(s) => (Some(s.kind.clone()), Some(s.id.clone())),
        None => (request.subject_type.clone(), request.subject_id.clone()),
    };
    update!(request {
        verified_at: Some(Timestamp::now()),
        subject_type: kind,
        subject_id: id,
    })
    .await
}

/// Push the deadline back once by `extension_days`, only when it is set: the private sector act
/// has none (s. 32), so by default this refuses.
///
/// # Errors
///
/// Without `extension_days`; when the request is closed, already extended or past its deadline;
/// or when the update fails.
pub async fn extend(request: &mut PrivacyRequest, reason: &str) -> laravel::Result<()> {
    let Some(extension_days) = config().extension_days else {
        return Err(laravel::Error::msg(
            "The private sector act sets no extension: answer within 30 days (s. 32).",
        ));
    };
    if !request.is_open() || request.extended_at.is_some() {
        return Err(laravel::Error::msg(format!(
            "Request [{}] is closed or was already extended.",
            request.id
        )));
    }
    if request.due_at < Timestamp::now() {
        return Err(laravel::Error::msg(format!(
            "Request [{}] is past its deadline: extend it within the initial period.",
            request.id
        )));
    }
    let due_at = add_days(request.due_at, extension_days)?;
    update!(request {
        due_at: due_at,
        extended_at: Some(Timestamp::now()),
        extension_reason: Some(reason.to_owned()),
    })
    .await
}

/// Handle an automatic request (access and portability: export to a file; deletion: anonymize),
/// then complete it.
///
/// # Errors
///
/// When the request is closed, unverified, answered by hand, or has no subject; or when the
/// export or deletion fails.
pub async fn fulfil(request: &mut PrivacyRequest, response: Option<&str>) -> laravel::Result<()> {
    closed(request)?;
    if !request.is_verified() {
        return Err(laravel::Error::msg(format!(
            "Verify the requester's identity before fulfilling request [{}].",
            request.id
        )));
    }
    let kind = request
        .kind()
        .filter(|kind| kind.is_automatic())
        .ok_or_else(|| {
            laravel::Error::msg(format!(
                "Requests of type [{}] are answered by hand: call complete() when done.",
                request.r#type
            ))
        })?;
    let subject = request.subject().ok_or_else(|| {
        laravel::Error::msg(format!(
            "Request [{}] has no person: pass one to verify().",
            request.id
        ))
    })?;
    if matches!(kind, RequestType::Access | RequestType::Portability) {
        let path = export_to_file(&subject, &format!("request-{}.json", request.id)).await?;
        update!(request {
            export_path: Some(path)
        })
        .await?;
    } else {
        erase(&subject).await?;
    }
    close(request, COMPLETED, response).await
}

/// Close a request answered by hand.
///
/// # Errors
///
/// When the request is closed or the update fails.
pub async fn complete(request: &mut PrivacyRequest, response: Option<&str>) -> laravel::Result<()> {
    closed(request)?;
    close(request, COMPLETED, response).await
}

/// Refuse a request, with the reasons and the remedy before the Commission (s. 34).
///
/// # Errors
///
/// When the request is closed or the update fails.
pub async fn reject(request: &mut PrivacyRequest, reason: &str) -> laravel::Result<()> {
    closed(request)?;
    close(request, REJECTED, Some(reason)).await
}

async fn close(
    request: &mut PrivacyRequest,
    status: &str,
    response: Option<&str>,
) -> laravel::Result<()> {
    update!(request {
        status: status,
        response: response.map(str::to_owned),
        completed_at: Some(Timestamp::now()),
    })
    .await
}

/// A key as the column most likely holds it: an integer when it parses as one.
fn key(id: &str) -> Key {
    id.parse::<i64>().map_or_else(|_| Key::from(id), Key::from)
}

/// Every record of the subject: `(privacy model name, key)`. The subject's own row when its
/// `kind` is a registered privacy model, plus the related models' rows pointing at it.
///
/// # Errors
///
/// When a query fails or a related model isn't registered.
pub async fn records(subject: &Subject) -> laravel::Result<Vec<(String, Key)>> {
    let privacy = laravel::config::config()
        .section::<laravel_rust_privacy::PrivacyConfig>()
        .clone();
    let mut found = Vec::new();
    if privacy.model(&subject.kind).is_ok() {
        found.push((subject.kind.clone(), key(&subject.id)));
    }
    for (name, column) in config().related {
        let spec = privacy.model(&name)?;
        let filter = match key(&subject.id) {
            Key::Int(id) => col(column.as_str()).eq(id),
            Key::Text(id) => col(column.as_str()).eq(id),
        };
        let rows: Vec<Record> = db::table(spec.table.as_str())
            .select([spec.key.as_str()])
            .filter(filter)
            .order_by(spec.key.as_str())
            .get()
            .await?;
        for row in rows {
            match row.0.get(&spec.key) {
                Some(Value::Number(n)) if n.is_i64() => {
                    found.push((name.clone(), Key::Int(n.as_i64().unwrap_or_default())))
                }
                Some(Value::String(text)) => found.push((name.clone(), Key::from(text.as_str()))),
                _ => {}
            }
        }
    }
    Ok(found)
}

/// The subject's declared personal data, grouped by privacy model: `{"User": [{..}], "Order": [..]}`.
///
/// # Errors
///
/// When a query fails.
pub async fn export(subject: &Subject) -> laravel::Result<Map<String, Value>> {
    let mut data = Map::new();
    for (model, id) in records(subject).await? {
        if let Some(row) = laravel_rust_privacy::export(&model, id).await? {
            let list = data
                .entry(model)
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(list) = list {
                list.push(Value::Object(row));
            }
        }
    }
    Ok(data)
}

/// [`export`] as pretty JSON at `<directory>/<filename>` on the configured disk. Returns the path.
///
/// # Errors
///
/// When the export or the write fails.
pub async fn export_to_file(subject: &Subject, filename: &str) -> laravel::Result<String> {
    let config = config();
    let path = format!("{}/{filename}", config.directory.trim_matches('/'));
    let json = serde_json::to_vec_pretty(&export(subject).await?)
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    let disk = match &config.disk {
        Some(name) => laravel::storage::disk(name)?,
        None => laravel::storage::default_disk()?,
    };
    disk.put(&path, json).await?;
    Ok(path)
}

/// Anonymize every record of the subject (each field's strategy; tombstoned and audited by the
/// engine). Returns how many records.
///
/// # Errors
///
/// When a query fails.
pub async fn erase(subject: &Subject) -> laravel::Result<usize> {
    let records = records(subject).await?;
    for (model, id) in &records {
        laravel_rust_privacy::anonymize(model, id.clone()).await?;
    }
    Ok(records.len())
}

/// Open requests past their deadline, oldest first.
///
/// # Errors
///
/// When the query fails.
pub async fn overdue() -> laravel::Result<Vec<PrivacyRequest>> {
    PrivacyRequest::query()
        .filter(PrivacyRequest::status.eq(PENDING) & PrivacyRequest::due_at.lt(Timestamp::now()))
        .order_by(PrivacyRequest::due_at.asc())
        .get()
        .await
}

/// `quebec:requests-overdue`: count the open requests past their deadline.
#[derive(clap::Parser)]
#[command(
    name = "quebec:requests-overdue",
    about = "List overdue Law 25 privacy requests"
)]
pub struct OverdueCommand;

#[laravel::console::command]
impl OverdueCommand {
    async fn handle(self) -> laravel::Result<()> {
        let requests = overdue().await?;
        if requests.is_empty() {
            println!("No overdue requests.");
        } else {
            for request in &requests {
                println!("#{} {} due {}", request.id, request.r#type, request.due_at);
            }
            println!(
                "{} overdue request(s): deemed refused (s. 32).",
                requests.len()
            );
        }
        Ok(())
    }
}

/// Registers the `quebec_requests` migration and `quebec:requests-overdue`.
#[derive(Debug, Clone, Default)]
pub struct QuebecRequestsServiceProvider {
    related: Vec<(String, String)>,
}

impl QuebecRequestsServiceProvider {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records of the privacy model `model` whose `column` holds the subject's id belong to the
    /// subject too: `.related("Order", "user_id")`.
    #[must_use]
    pub fn related(mut self, model: impl Into<String>, column: impl Into<String>) -> Self {
        self.related.push((model.into(), column.into()));
        self
    }
}

impl ServiceProvider for QuebecRequestsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(RequestsConfig {
            deadline_days: env.get("QUEBEC_REQUESTS_DEADLINE_DAYS").unwrap_or(30),
            extension_days: env.get("QUEBEC_REQUESTS_EXTENSION_DAYS"),
            disk: env
                .get::<String>("QUEBEC_REQUESTS_DISK")
                .filter(|disk| !disk.is_empty()),
            directory: env
                .get("QUEBEC_REQUESTS_DIRECTORY")
                .unwrap_or_else(|| "quebec/requests".into()),
            related: self.related.clone(),
        });
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.commands().add::<OverdueCommand>();
    }
}

laravel::db::migrations!(fn migrations = "database/migrations");
