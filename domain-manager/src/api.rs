//! HTTP API. Every route expects the `xnode-auth-user` header injected by the
//! reverse proxy and enforces ownership against PostgreSQL.

use actix_web::{HttpResponse, get, post, web};
use serde::{Deserialize, Serialize};

use crate::{
    auth::{self, AuthenticatedUser},
    db::{Db, NewRecord, Record},
    dns,
    error::{AppError, AppResult},
};

const DEFAULT_TTL: i64 = 3600;

#[derive(Clone, Debug)]
pub struct Domains(Vec<String>);

impl Domains {
    pub fn new(value: Vec<String>) -> Self {
        Self(value)
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }
}

#[derive(Deserialize)]
struct SubdomainPath {
    domain: String,
    subdomain: String,
}

#[derive(Deserialize)]
struct RecordPath {
    domain: String,
    subdomain: String,
    id: i64,
}

#[derive(Deserialize)]
struct RecordRequest {
    name: String,
    #[serde(rename = "type")]
    record_type: String,
    content: String,
    #[serde(default)]
    ttl: Option<i64>,
    #[serde(default)]
    prio: Option<i32>,
}

#[derive(Deserialize)]
struct TransferRequest {
    owner: String,
}

#[derive(Serialize)]
struct AvailableResponse {
    available: bool,
    subdomain: String,
}

#[derive(Serialize)]
struct MessageResponse {
    message: String,
}

#[derive(Serialize)]
struct RecordsResponse {
    records: Vec<Record>,
}

pub fn configure(config: &mut web::ServiceConfig) {
    config.service(
        web::scope("/api/domains/{domain}/subdomains/{subdomain}")
            .service(available)
            .service(list_records)
            .service(reserve)
            .service(add_record)
            .service(update_record)
            .service(remove_record)
            .service(transfer),
    );
}

fn resolve_subdomain(
    path_domain: &str,
    path_subdomain: &str,
    domains: &Domains,
) -> AppResult<(String, String)> {
    let zone = dns::managed_zone(path_domain, domains.as_slice())?;
    let subdomain = dns::canonical_subdomain(path_subdomain, &zone)?;
    Ok((zone, subdomain))
}

#[get("/available")]
async fn available(
    path: web::Path<SubdomainPath>,
    db: web::Data<Db>,
    domains: web::Data<Domains>,
    _user: AuthenticatedUser,
) -> AppResult<HttpResponse> {
    let (_zone, subdomain) = resolve_subdomain(&path.domain, &path.subdomain, &domains)?;
    let available = db.owner(&subdomain).await?.is_none();

    Ok(HttpResponse::Ok().json(AvailableResponse {
        available,
        subdomain,
    }))
}

#[post("/reserve")]
async fn reserve(
    path: web::Path<SubdomainPath>,
    db: web::Data<Db>,
    domains: web::Data<Domains>,
    user: AuthenticatedUser,
) -> AppResult<HttpResponse> {
    let (zone, subdomain) = resolve_subdomain(&path.domain, &path.subdomain, &domains)?;

    db.reserve(&zone, &subdomain, user.as_str()).await?;

    log::info!("Subdomain {subdomain} reserved by {}", user.as_str());
    Ok(HttpResponse::Created().json(MessageResponse {
        message: format!("Subdomain {subdomain} reserved"),
    }))
}

#[get("/records")]
async fn list_records(
    path: web::Path<SubdomainPath>,
    db: web::Data<Db>,
    domains: web::Data<Domains>,
    user: AuthenticatedUser,
) -> AppResult<HttpResponse> {
    let (_zone, subdomain) = resolve_subdomain(&path.domain, &path.subdomain, &domains)?;
    require_owner(&db, &subdomain, &user).await?;
    let records = db.list_records(&subdomain).await?;

    Ok(HttpResponse::Ok().json(RecordsResponse { records }))
}

#[post("/records/add")]
async fn add_record(
    path: web::Path<SubdomainPath>,
    body: web::Json<RecordRequest>,
    db: web::Data<Db>,
    domains: web::Data<Domains>,
    user: AuthenticatedUser,
) -> AppResult<HttpResponse> {
    let (_zone, subdomain) = resolve_subdomain(&path.domain, &path.subdomain, &domains)?;
    require_owner(&db, &subdomain, &user).await?;
    let record = build_record(&body, &subdomain)?;

    db.add_record(&subdomain, &record).await?;
    Ok(HttpResponse::Created().json(MessageResponse {
        message: format!("Record {} added", record.name),
    }))
}

#[post("/records/{id}/update")]
async fn update_record(
    path: web::Path<RecordPath>,
    body: web::Json<RecordRequest>,
    db: web::Data<Db>,
    domains: web::Data<Domains>,
    user: AuthenticatedUser,
) -> AppResult<HttpResponse> {
    let (_zone, subdomain) = resolve_subdomain(&path.domain, &path.subdomain, &domains)?;
    require_owner(&db, &subdomain, &user).await?;

    let existing = db
        .get_record(path.id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Record {} not found", path.id)))?;
    if !dns::in_scope(&existing.name, &subdomain) {
        return Err(AppError::NotFound(format!("Record {} not found", path.id)));
    }

    let record = build_record(&body, &subdomain)?;
    if !db.update_record(path.id, &record).await? {
        return Err(AppError::NotFound(format!("Record {} not found", path.id)));
    }

    Ok(HttpResponse::Ok().json(MessageResponse {
        message: format!("Record {} updated", path.id),
    }))
}

#[post("/records/{id}/remove")]
async fn remove_record(
    path: web::Path<RecordPath>,
    db: web::Data<Db>,
    domains: web::Data<Domains>,
    user: AuthenticatedUser,
) -> AppResult<HttpResponse> {
    let (_zone, subdomain) = resolve_subdomain(&path.domain, &path.subdomain, &domains)?;
    require_owner(&db, &subdomain, &user).await?;

    let existing = db
        .get_record(path.id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Record {} not found", path.id)))?;
    if !dns::in_scope(&existing.name, &subdomain) {
        return Err(AppError::NotFound(format!("Record {} not found", path.id)));
    }

    if !db.remove_record(path.id).await? {
        return Err(AppError::NotFound(format!("Record {} not found", path.id)));
    }

    Ok(HttpResponse::Ok().json(MessageResponse {
        message: format!("Record {} removed", path.id),
    }))
}

#[post("/transfer")]
async fn transfer(
    path: web::Path<SubdomainPath>,
    body: web::Json<TransferRequest>,
    db: web::Data<Db>,
    domains: web::Data<Domains>,
    user: AuthenticatedUser,
) -> AppResult<HttpResponse> {
    let (_zone, subdomain) = resolve_subdomain(&path.domain, &path.subdomain, &domains)?;

    let owner = db
        .owner(&subdomain)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Subdomain {subdomain} is not owned")))?;
    auth::require_owner(user.as_str(), &owner)?;

    let new_owner = body.owner.trim();
    if new_owner.is_empty() {
        return Err(AppError::BadRequest("Owner must not be empty".into()));
    }

    if !db.set_owner(&subdomain, new_owner).await? {
        return Err(AppError::NotFound(format!(
            "Subdomain {subdomain} is not owned"
        )));
    }

    Ok(HttpResponse::Ok().json(MessageResponse {
        message: format!("Subdomain {subdomain} transferred"),
    }))
}

async fn require_owner(db: &Db, subdomain: &str, user: &AuthenticatedUser) -> AppResult<()> {
    let owner = db
        .owner(subdomain)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Subdomain {subdomain} is not owned")))?;
    auth::require_owner(user.as_str(), &owner)
}

fn build_record(body: &RecordRequest, subdomain: &str) -> AppResult<NewRecord> {
    let content = body.content.trim();
    if content.is_empty() {
        return Err(AppError::BadRequest(
            "Record content must not be empty".into(),
        ));
    }

    let ttl = body.ttl.unwrap_or(DEFAULT_TTL);
    if !(1..=2_147_483_647).contains(&ttl) {
        return Err(AppError::BadRequest("Invalid TTL".into()));
    }
    let prio = body.prio.unwrap_or(0);
    if !(0..=65_535).contains(&prio) {
        return Err(AppError::BadRequest("Invalid priority".into()));
    }

    Ok(NewRecord {
        name: dns::record_name(&body.name, subdomain)?,
        record_type: dns::validate_record_type(&body.record_type)?,
        content: content.to_string(),
        ttl,
        prio,
    })
}
