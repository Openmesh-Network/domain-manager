//! PostgreSQL storage using the generic SQL schema understood by coredns-pdsql.

use serde::Serialize;
use sqlx::{FromRow, PgConnection, PgPool, postgres::PgPoolOptions};

use crate::error::{AppError, AppResult};

#[derive(Clone, Debug, FromRow, Serialize)]
pub struct Record {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    #[sqlx(rename = "type")]
    pub record_type: String,
    pub content: String,
    pub ttl: i64,
    pub prio: i32,
}

#[derive(Clone, Debug)]
pub struct NewRecord {
    pub name: String,
    pub record_type: String,
    pub content: String,
    pub ttl: i64,
    pub prio: i32,
}

#[derive(Clone)]
pub struct Db {
    pool: PgPool,
}

impl Db {
    pub async fn connect(database_url: &str) -> AppResult<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect(database_url)
            .await?;
        Ok(Self { pool })
    }

    pub async fn migrate(database_url: &str) -> AppResult<()> {
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect(database_url)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(())
    }

    /// Return the owner registered on this one-level subdomain.
    pub async fn owner(&self, name: &str) -> AppResult<Option<String>> {
        let owner = sqlx::query_scalar::<_, String>("SELECT owner FROM owners WHERE name = $1")
            .bind(name)
            .fetch_optional(&self.pool)
            .await?;
        Ok(owner)
    }

    pub async fn reserve(&self, base_domain: &str, subdomain: &str, owner: &str) -> AppResult<()> {
        let mut transaction = self.pool.begin().await?;

        ensure_domain(&mut transaction, base_domain).await?;
        ensure_domain(&mut transaction, subdomain).await?;

        let inserted = sqlx::query(
            "INSERT INTO owners (name, owner) VALUES ($1, $2)
             ON CONFLICT (name) DO NOTHING",
        )
        .bind(subdomain)
        .bind(owner)
        .execute(&mut *transaction)
        .await?
        .rows_affected();
        if inserted == 0 {
            return Err(AppError::Conflict(format!(
                "Subdomain {subdomain} is already owned"
            )));
        }

        transaction.commit().await?;
        Ok(())
    }

    pub async fn set_owner(&self, name: &str, owner: &str) -> AppResult<bool> {
        let changed = sqlx::query("UPDATE owners SET owner = $2 WHERE name = $1")
            .bind(name)
            .bind(owner)
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(changed == 1)
    }

    pub async fn list_records(&self, subdomain: &str) -> AppResult<Vec<Record>> {
        let pattern = format!("%.{subdomain}");
        let records = sqlx::query_as::<_, Record>(
            "SELECT id, name, type, content, ttl, prio FROM records
             WHERE (name = $1 OR name LIKE $2) AND disabled = FALSE
             ORDER BY id",
        )
        .bind(subdomain)
        .bind(pattern)
        .fetch_all(&self.pool)
        .await?;
        Ok(records)
    }

    pub async fn get_record(&self, id: i64) -> AppResult<Option<Record>> {
        let record = sqlx::query_as::<_, Record>(
            "SELECT id, name, type, content, ttl, prio FROM records
             WHERE id = $1 AND disabled = FALSE",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(record)
    }

    pub async fn add_record(&self, subdomain: &str, record: &NewRecord) -> AppResult<()> {
        let mut connection = self.pool.acquire().await?;
        insert_record(&mut connection, subdomain, record).await
    }

    pub async fn update_record(&self, id: i64, record: &NewRecord) -> AppResult<bool> {
        let changed = sqlx::query(
            "UPDATE records SET name = $2, type = $3, content = $4, ttl = $5, prio = $6
             WHERE id = $1 AND disabled = FALSE",
        )
        .bind(id)
        .bind(&record.name)
        .bind(&record.record_type)
        .bind(&record.content)
        .bind(record.ttl)
        .bind(record.prio)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(changed == 1)
    }

    pub async fn remove_record(&self, id: i64) -> AppResult<bool> {
        let changed =
            sqlx::query("UPDATE records SET disabled = TRUE WHERE id = $1 AND disabled = FALSE")
                .bind(id)
                .execute(&self.pool)
                .await?
                .rows_affected();
        Ok(changed == 1)
    }

    pub async fn import_zone(
        &self,
        base_domain: &str,
        import: &crate::dns::ZoneImport,
    ) -> AppResult<()> {
        let mut transaction = self.pool.begin().await?;

        ensure_domain(&mut transaction, base_domain).await?;
        ensure_domain(&mut transaction, &import.subdomain).await?;

        if let Some(owner) = &import.owner {
            sqlx::query(
                "INSERT INTO owners (name, owner) VALUES ($1, $2)
                 ON CONFLICT (name) DO NOTHING",
            )
            .bind(&import.subdomain)
            .bind(owner)
            .execute(&mut *transaction)
            .await?;
        }

        for record in &import.records {
            let record = NewRecord {
                name: record.name.clone(),
                record_type: record.record_type.clone(),
                content: record.content.clone(),
                ttl: record.ttl,
                prio: record.prio,
            };
            sqlx::query(
                "INSERT INTO records (domain_id, name, type, content, ttl, prio)
                 SELECT $1, $2, $3, $4, $5, $6
                 WHERE NOT EXISTS (
                     SELECT 1 FROM records
                     WHERE name = $2 AND type = $3 AND content = $4 AND disabled = FALSE
                 )",
            )
            .bind(domain_id(&mut transaction, &import.subdomain).await?)
            .bind(&record.name)
            .bind(&record.record_type)
            .bind(&record.content)
            .bind(record.ttl)
            .bind(record.prio)
            .execute(&mut *transaction)
            .await?;
        }

        transaction.commit().await?;
        Ok(())
    }
}

async fn ensure_domain(connection: &mut PgConnection, name: &str) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO domains (name, type) VALUES ($1, 'NATIVE')
         ON CONFLICT (name) DO NOTHING",
    )
    .bind(name)
    .execute(connection)
    .await?;
    Ok(())
}

async fn domain_id(connection: &mut PgConnection, name: &str) -> AppResult<i64> {
    let id = sqlx::query_scalar::<_, i64>("SELECT id FROM domains WHERE name = $1")
        .bind(name)
        .fetch_one(connection)
        .await?;
    Ok(id)
}

async fn insert_record(
    connection: &mut PgConnection,
    subdomain: &str,
    record: &NewRecord,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO records (domain_id, name, type, content, ttl, prio)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(domain_id(connection, subdomain).await?)
    .bind(&record.name)
    .bind(&record.record_type)
    .bind(&record.content)
    .bind(record.ttl)
    .bind(record.prio)
    .execute(connection)
    .await?;
    Ok(())
}
