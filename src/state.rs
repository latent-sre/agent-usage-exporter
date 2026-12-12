use crate::{Result, provider::Key};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::Path,
};

// One writer owns the whole namespace, including SQLite's temporary sidecars.
pub struct State {
    pub db: SqliteConnection,
    pub secret: Key,
    _lock: File,
}
impl State {
    pub async fn open(dir: &Path) -> Result<Self> {
        let lock = private_directory(dir)?;
        let file = dir.join("live.sqlite");
        for entry in fs::read_dir(dir)? {
            let item = entry?;
            let meta = fs::symlink_metadata(item.path())?;
            if meta.uid() != rustix::process::getuid().as_raw()
                || meta.mode() & 0o077 != 0
                || !meta.is_file()
                || meta.nlink() != 1
                || !matches!(
                    item.file_name().to_str(),
                    Some("live.sqlite" | "live.sqlite-journal")
                )
            {
                return Err("dedicated directory required".into());
            }
        }
        if !file.try_exists()? {
            use std::os::unix::fs::OpenOptionsExt;
            File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&file)?;
        }
        let mut db =
            SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(file)).await?;
        let mut tx = db.begin().await?;
        sqlx::raw_sql("CREATE TABLE IF NOT EXISTS settings(version INTEGER PRIMARY KEY, secret BLOB NOT NULL);
 CREATE TABLE IF NOT EXISTS cursors(source BLOB PRIMARY KEY, cursor TEXT NOT NULL) WITHOUT ROWID;
 CREATE TABLE IF NOT EXISTS streams(id BLOB PRIMARY KEY, totals TEXT NOT NULL) WITHOUT ROWID;
 CREATE TABLE IF NOT EXISTS seen(id BLOB PRIMARY KEY, evidence BLOB NOT NULL) WITHOUT ROWID;").execute(&mut *tx).await?;
        let secret =
            match sqlx::query_as::<_, (i64, Vec<u8>)>("SELECT version, secret FROM settings")
                .fetch_optional(&mut *tx)
                .await?
            {
                None => {
                    let mut k = [0; 32];
                    getrandom::fill(&mut k).map_err(|_| "random")?;
                    sqlx::query("INSERT INTO settings VALUES (1,?)")
                        .bind(k.to_vec())
                        .execute(&mut *tx)
                        .await?;
                    k
                }
                Some((1, k)) => k.try_into().map_err(|_| "invalid state")?,
                _ => return Err("unknown schema".into()),
            };
        tx.commit().await?;
        Ok(Self {
            db,
            secret,
            _lock: lock,
        })
    }
}

pub fn private_directory(dir: &Path) -> Result<File> {
    use crate::reader::directory;
    let lock = match directory(dir) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let parent = dir
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            rustix::fs::mkdirat(
                directory(parent)?,
                dir.file_name().ok_or("missing name")?,
                rustix::fs::Mode::RWXU,
            )?;
            directory(dir)?
        }
        Err(e) => return Err(e.into()),
    };
    let m = lock.metadata()?;
    if m.uid() != rustix::process::getuid().as_raw() || m.mode() & 0o077 != 0 {
        return Err("private directory required".into());
    }
    lock.try_lock()?;
    Ok(lock)
}
