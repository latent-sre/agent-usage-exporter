use serde_json::json;
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};
use std::path::Path;
pub async fn database(path: &Path) -> SqliteConnection {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE session_v2(id TEXT PRIMARY KEY, time_created INTEGER, fork_session_id TEXT);
        CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT, type TEXT,
          seq INTEGER, time_created INTEGER, time_updated INTEGER, data TEXT);
        INSERT INTO session_v2 VALUES ('PRIVATE-child',2000,'absent-parent'),('other',1000,NULL);",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db
}

pub async fn row_in(
    db: &mut SqliteConnection,
    id: &str,
    session: &str,
    created: i64,
    provider: &str,
    done: Option<i64>,
) {
    let data = json!({
        "time":{"created":created,"completed":done},
        "content":[{"text":"PRIVATE transcript"}],"agent":"PRIVATE",
        "model":{"id":"gpt-5","providerID":provider},
        "tokens":{"input":400,"cache":{"read":600,"write":0},"output":50,"reasoning":30}
    });
    sqlx::query("INSERT INTO session_message VALUES (?,?,'assistant',1,?,1000,?)")
        .bind(id)
        .bind(session)
        .bind(created)
        .bind(data.to_string())
        .execute(db)
        .await
        .unwrap();
}
