use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    SqlitePool,
};

pub async fn init_db(options: SqliteConnectOptions) -> Result<SqlitePool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;

    // Enable foreign keys
    sqlx::query("PRAGMA foreign_keys = ON;")
        .execute(&pool)
        .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS books (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            file_path TEXT NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP
        );
        "#,
    )
    .execute(&pool)
    .await?;

    ensure_books_sort_order(&pool).await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            book_id TEXT NOT NULL,
            chunk_index INTEGER NOT NULL,
            content TEXT NOT NULL,
            faiss_id INTEGER NOT NULL DEFAULT 0,
            page_number INTEGER NOT NULL DEFAULT 0,
            embedding BLOB
        );
        "#,
    )
    .execute(&pool)
    .await?;

    let has_page: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('chunks') WHERE name = 'page_number'",
    )
    .fetch_one(&pool)
    .await?;
    if has_page == 0 {
        sqlx::query("ALTER TABLE chunks ADD COLUMN page_number INTEGER NOT NULL DEFAULT 0")
            .execute(&pool)
            .await?;
    }

    let has_embedding: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('chunks') WHERE name = 'embedding'",
    )
    .fetch_one(&pool)
    .await?;
    if has_embedding == 0 {
        sqlx::query("ALTER TABLE chunks ADD COLUMN embedding BLOB")
            .execute(&pool)
            .await?;
    }

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS learning_paths (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            book_id TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (book_id) REFERENCES books(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS lessons (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            book_id TEXT NOT NULL,
            concept TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            FOREIGN KEY (book_id) REFERENCES books(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(&pool)
    .await?;

    Ok(pool)
}

pub async fn ensure_books_sort_order(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let has_sort_order: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('books') WHERE name = 'sort_order'",
    )
    .fetch_one(pool)
    .await?;
    if has_sort_order == 0 {
        sqlx::query("ALTER TABLE books ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await?;
        sqlx::query(
            "UPDATE books SET sort_order = (SELECT COUNT(*) FROM books b2 WHERE b2.rowid <= books.rowid) - 1",
        )
        .execute(pool)
        .await?;
    }
    Ok(())
}
