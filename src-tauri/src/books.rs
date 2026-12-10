use crate::ollama::{embed_with_model, ModelConfigState};
use crate::rag::compare::TreeIndexing; // adjust module path if TreeIndexing is in another submodule
use crate::rag::faiss::VectorIndex;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

#[derive(Serialize, FromRow)]
pub struct Chunk {
    pub id: i32,
    pub book_id: String,
    pub chunk_index: i32,
    pub content: String,
    pub page_number: i32,
}

#[derive(Serialize, Clone)]
pub struct SearchHit {
    pub content: String,
    pub page_number: i32,
    pub chunk_index: i32,
}

impl SearchHit {
    pub fn labeled(&self) -> String {
        if self.page_number > 0 {
            format!("[page {}] {}", self.page_number, self.content)
        } else {
            self.content.clone()
        }
    }
}

#[derive(Serialize, FromRow)]
pub struct Book {
    pub id: String,
    pub title: String,
}

pub struct AppStorage {
    pub dir: std::path::PathBuf,
}

pub fn load_or_create_faiss(storage_dir: &std::path::Path) -> VectorIndex {
    let path = storage_dir.join("faiss.index");
    if path.exists() {
        VectorIndex::load(path.to_str().unwrap())
    } else {
        VectorIndex::new(768) // nomic-embed-text dimension
    }
}

#[derive(Serialize)]
struct OllamaEmbedRequest<'a> {
    model: &'a str,
    input: &'a [String],
}

#[derive(Deserialize)]
struct OllamaEmbedResponse {
    embeddings: Vec<Vec<f32>>,
}

fn encode_embedding(embedding: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(std::mem::size_of_val(embedding));
    for &val in embedding {
        bytes.extend_from_slice(&val.to_le_bytes());
    }
    bytes
}

fn decode_embedding(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() % 4 != 0 {
        return None;
    }
    Some(
        bytes
            .chunks_exact(4)
            .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect(),
    )
}

fn split_sentences(text: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0;

    for (idx, ch) in text.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next_idx = idx + ch.len_utf8();
            let rest = &text[next_idx..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                let s = text[start..next_idx].trim();
                if !s.is_empty() {
                    sentences.push(s);
                }
                start = next_idx + (rest.len() - rest.trim_start().len());
            }
        }
    }

    let tail = text[start..].trim();
    if !tail.is_empty() {
        sentences.push(tail);
    }
    sentences
}

fn cosine_distance(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();

    if norm_a == 0.0 || norm_b == 0.0 {
        return 1.0;
    }
    1.0 - (dot / (norm_a * norm_b))
}

fn percentile_threshold(distances: &[f32], percentile: f32) -> f32 {
    if distances.is_empty() {
        return 1.0;
    }
    let mut sorted = distances.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));

    let clamped = percentile.clamp(0.0, 100.0);
    let idx =
        (((clamped / 100.0) * (sorted.len() - 1) as f32).round() as usize).min(sorted.len() - 1);
    sorted[idx]
}

fn split_long_chunk(text: &str, max_words: usize) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= max_words || max_words == 0 {
        return vec![text.to_string()];
    }
    words.chunks(max_words).map(|w| w.join(" ")).collect()
}

/// Semantic chunking backed by local Ollama (`nomic-embed-text`).
///
/// Recommended defaults:
/// - `buffer_size`: `1` (1 sentence before + 1 after)
/// - `percentile`: `90.0` (splits on top 10% topic shifts)
/// - `max_words`: `350` (keeps chunks well inside nomic-embed-text's token window)
pub async fn semantic_chunk_ollama(
    client: &Client,
    text: &str,
    buffer_size: usize,
    percentile: f32,
    max_words: usize,
    embed_model: &str,
) -> Result<Vec<String>, reqwest::Error> {
    let sentences = split_sentences(text);
    if sentences.is_empty() {
        return Ok(Vec::new());
    }
    if sentences.len() == 1 {
        return Ok(split_long_chunk(sentences[0], max_words));
    }

    // 1. Build sliding windows with nomic document prefix
    let windows: Vec<String> = (0..sentences.len())
        .map(|i| {
            let start = i.saturating_sub(buffer_size);
            let end = usize::min(i + buffer_size + 1, sentences.len());
            format!("search_document: {}", sentences[start..end].join(" "))
        })
        .collect();

    // 2. Batch-embed all windows in one local Ollama request (chunked in batches of 64)
    let mut embeddings = Vec::with_capacity(windows.len());
    for batch in windows.chunks(64) {
        let resp = client
            .post("http://localhost:11434/api/embed")
            .json(&OllamaEmbedRequest {
                model: embed_model,
                input: batch,
            })
            .send()
            .await?
            .error_for_status()?
            .json::<OllamaEmbedResponse>()
            .await?;
        embeddings.extend(resp.embeddings);
    }

    // 3. Adjacent cosine distances & percentile breakpoint
    let distances: Vec<f32> = embeddings
        .windows(2)
        .map(|pair| cosine_distance(&pair[0], &pair[1]))
        .collect();
    let threshold = percentile_threshold(&distances, percentile);

    // 4. Group sentences & enforce max_words cap
    let mut chunks = Vec::new();
    let mut current: Vec<&str> = vec![sentences[0]];
    let mut current_words = sentences[0].split_whitespace().count();

    for (i, &dist) in distances.iter().enumerate() {
        let next_sentence = sentences[i + 1];
        let next_words = next_sentence.split_whitespace().count();

        if dist >= threshold || (max_words > 0 && current_words + next_words > max_words) {
            chunks.extend(split_long_chunk(&current.join(" "), max_words));
            current = vec![next_sentence];
            current_words = next_words;
        } else {
            current.push(next_sentence);
            current_words += next_words;
        }
    }

    if !current.is_empty() {
        chunks.extend(split_long_chunk(&current.join(" "), max_words));
    }

    Ok(chunks)
}

/// One cleaned page of a PDF. `page_number` is 1-based, matching the source file.
pub struct CleanedPage {
    pub page_number: i32,
    pub text: String,
}

pub fn extract_cleaned_pages(path: &str) -> Result<Vec<CleanedPage>, String> {
    let pages = pdf_extract::extract_text_by_pages(path).map_err(|e| e.to_string())?;
    let mut cleaned_pages = Vec::new();
    for (idx, page) in pages.iter().enumerate() {
        let cleaned = clear_markdown_formatting(page);
        let text = cleaned.trim().to_string();
        if text.is_empty() {
            continue;
        }
        cleaned_pages.push(CleanedPage {
            page_number: (idx as i32) + 1,
            text,
        });
    }
    Ok(cleaned_pages)
}

pub fn chunk_with_overlap(text: &str, size: usize, overlap: usize) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut chunks = Vec::new();
    let mut i = 0;

    while i < words.len() {
        let end = usize::min(i + size, words.len());
        chunks.push(words[i..end].join(" "));
        i += size - overlap;
    }

    chunks
}

fn is_unusual_symbol(ch: char) -> bool {
    matches!(
        ch,
        '\u{FFFD}' // Unicode replacement character ()
            | '\u{E000}'..='\u{F8FF}' // BMP Private Use Area
            | '\u{F0000}'..='\u{FFFFD}' // Supplementary Private Use Area-A
            | '\u{100000}'..='\u{10FFFD}' // Supplementary Private Use Area-B
            | '\u{200B}'..='\u{200F}' // Zero-width spaces and direction marks
            | '\u{202A}'..='\u{202E}' // Directional formatting characters
            | '\u{FEFF}' // Byte order mark / zero-width no-break space
    ) || (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
}

fn clear_markdown_formatting(markdown: &str) -> String {
    // 1. Remove ***, ###, and multi-line code blocks inside ``` ```
    let md_re = Regex::new(r"(?s)\*\*\*|###|```.*?```").unwrap();
    let cleaned = md_re.replace_all(markdown, "");

    // 2. Remove clusters of 3 or more 1-to-2 letter gibberish tokens in a row
    // e.g., matches "s d s se" or "s s s s a e" without deleting normal words like "is a"
    let gibberish_re = Regex::new(r"\b[a-zA-Z]{1,2}(?:\s+[a-zA-Z]{1,2}){2,}\b").unwrap();
    let cleaned = gibberish_re.replace_all(&cleaned, "");

    // 3. Remove unusual/corrupted symbols (e.g. , control chars, private-use glyphs, zero-width chars)
    let cleaned: String = cleaned
        .chars()
        .filter(|&ch| !is_unusual_symbol(ch))
        .collect();

    // 4. Clean up any double spaces left behind
    let space_re = Regex::new(r" {2,}").unwrap();
    space_re.replace_all(cleaned.trim(), " ").to_string()
}

#[tauri::command]
pub async fn upload_pdf(
    path: String,
    pool: tauri::State<'_, SqlitePool>,
    _storage: tauri::State<'_, AppStorage>,
    model_config: tauri::State<'_, ModelConfigState>,
) -> Result<(), String> {
    let book_id = uuid::Uuid::new_v4().to_string();
    let title = std::path::Path::new(&path)
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .to_string();

    let pages = extract_cleaned_pages(&path)?;
    if pages.is_empty() {
        return Err("No text extracted. PDF might be scanned/image-only.".into());
    }

    sqlx::query(
        "INSERT INTO books (id, title, file_path, sort_order)
         VALUES (?, ?, ?, (SELECT COALESCE(MAX(sort_order), -1) + 1 FROM books))",
    )
        .bind(book_id.clone())
        .bind(title)
        .bind(path)
        .execute(pool.inner())
        .await
        .map_err(|e| e.to_string())?;

    let embed_model = {
        let cfg = model_config.config.lock().unwrap();
        cfg.embed_model.clone()
    };

    let client = Client::new();
    let mut chunks: Vec<(i32, String)> = Vec::new();
    for page in &pages {
        let page_chunks = semantic_chunk_ollama(&client, &page.text, 1, 90.0, 350, &embed_model)
            .await
            .map_err(|e| e.to_string())?;
        for chunk in page_chunks {
            let chunk = chunk.trim().to_string();
            if !chunk.is_empty() {
                chunks.push((page.page_number, chunk));
            }
        }
    }
    if chunks.is_empty() {
        return Err("No text extracted. PDF might be scanned/image-only.".into());
    }

    for (i, (page_number, chunk)) in chunks.iter().enumerate() {
        let embedding = embed_with_model(chunk, &embed_model).await?;
        let embedding_bytes = encode_embedding(&embedding);

        sqlx::query(
            "INSERT INTO chunks (book_id, chunk_index, content, page_number, embedding)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(book_id.clone())
        .bind(i as i32)
        .bind(chunk)
        .bind(page_number)
        .bind(embedding_bytes)
        .execute(pool.inner())
        .await
        .map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[tauri::command]
pub async fn search_context(
    query: String,
    book_id: Option<String>,
    pool: tauri::State<'_, SqlitePool>,
    _storage: tauri::State<'_, AppStorage>,
    model_config: tauri::State<'_, ModelConfigState>,
) -> Result<Vec<SearchHit>, String> {
    let embed_model = {
        let cfg = model_config.config.lock().unwrap();
        cfg.embed_model.clone()
    };

    #[derive(FromRow)]
    struct IndexedChunk {
        content: String,
        page_number: i32,
        chunk_index: i32,
        embedding: Vec<u8>,
    }

    let chunks: Vec<IndexedChunk> = if let Some(ref bid) = book_id {
        sqlx::query_as::<_, IndexedChunk>(
            "SELECT content, page_number, chunk_index, embedding FROM chunks WHERE book_id = ?",
        )
        .bind(bid)
        .fetch_all(pool.inner())
        .await
        .map_err(|e| e.to_string())?
    } else {
        sqlx::query_as::<_, IndexedChunk>(
            "SELECT content, page_number, chunk_index, embedding FROM chunks",
        )
        .fetch_all(pool.inner())
        .await
        .map_err(|e| e.to_string())?
    };

    if chunks.is_empty() {
        return Ok(Vec::new());
    }

    let mut results = Vec::new();

    // 1. Build vantage-point tree over angular distance for scoped chunks
    if let Ok(query_embedding) = embed_with_model(&query, &embed_model).await {
        let mut tree_chunks = Vec::with_capacity(chunks.len());
        let mut vectors = Vec::with_capacity(chunks.len());

        for chunk in &chunks {
            if let Some(vec) = decode_embedding(&chunk.embedding) {
                if !vec.is_empty() && vec.len() == query_embedding.len() {
                    vectors.push(vec);
                    tree_chunks.push(chunk);
                }
            }
        }

        if !vectors.is_empty() {
            let tree = TreeIndexing::build(vectors);
            let hits = tree.search(&query_embedding, 20);
            for hit in hits {
                if let Some(chunk) = tree_chunks.get(hit.id) {
                    results.push(SearchHit {
                        content: chunk.content.clone(),
                        page_number: chunk.page_number,
                        chunk_index: chunk.chunk_index,
                    });
                }
            }
        }
    }

    // 2. Fallback: Lexical / keyword search if tree search found 0 passages
    if results.is_empty() {
        let query_lower = query.to_lowercase();
        let query_words: Vec<&str> = query_lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() >= 2)
            .collect();

        let mut scored_chunks: Vec<(&IndexedChunk, usize)> = chunks
            .iter()
            .filter_map(|chunk| {
                let content_lower = chunk.content.to_lowercase();
                let mut score = 0;
                if content_lower.contains(&query_lower) {
                    score += 100;
                }
                for word in &query_words {
                    if content_lower.contains(word) {
                        score += 10;
                    }
                }
                if score > 0 {
                    Some((chunk, score))
                } else {
                    None
                }
            })
            .collect();

        scored_chunks.sort_by(|a, b| b.1.cmp(&a.1));
        for (chunk, _) in scored_chunks.into_iter().take(5) {
            results.push(SearchHit {
                content: chunk.content.clone(),
                page_number: chunk.page_number,
                chunk_index: chunk.chunk_index,
            });
        }
    }

    Ok(results)
}

#[tauri::command]
pub async fn get_chunks(
    book_id: Option<String>,
    pool: tauri::State<'_, SqlitePool>,
) -> Result<Vec<Chunk>, String> {
    if let Some(bid) = book_id {
        sqlx::query_as::<_, Chunk>(
            "SELECT id, book_id, chunk_index, content, page_number FROM chunks WHERE book_id = ?",
        )
        .bind(bid)
        .fetch_all(pool.inner())
        .await
        .map_err(|e| e.to_string())
    } else {
        sqlx::query_as::<_, Chunk>(
            "SELECT id, book_id, chunk_index, content, page_number FROM chunks",
        )
        .fetch_all(pool.inner())
        .await
        .map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn get_books(pool: tauri::State<'_, SqlitePool>) -> Result<Vec<Book>, String> {
    sqlx::query_as::<_, Book>(
        "SELECT id, title FROM books ORDER BY sort_order ASC, created_at ASC, rowid ASC",
    )
    .fetch_all(pool.inner())
    .await
    .map_err(|e| e.to_string())
}

pub async fn reorder_books_in_db(
    pool: &SqlitePool,
    book_ids: &[String],
) -> Result<(), String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    for (idx, book_id) in book_ids.iter().enumerate() {
        sqlx::query("UPDATE books SET sort_order = ? WHERE id = ?")
            .bind(idx as i64)
            .bind(book_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn reorder_books(
    book_ids: Vec<String>,
    pool: tauri::State<'_, SqlitePool>,
) -> Result<(), String> {
    reorder_books_in_db(pool.inner(), &book_ids).await
}

pub async fn purge_ghost_vectors(
    pool: &SqlitePool,
    storage_dir: &std::path::Path,
) -> Result<(), String> {
    let mut index = load_or_create_faiss(storage_dir);
    if index.ntotal() == 0 {
        return Ok(());
    }

    let active_chunks: Vec<(i32, i64)> =
        sqlx::query_as::<_, (i32, i64)>("SELECT id, faiss_id FROM chunks ORDER BY id ASC")
            .fetch_all(pool)
            .await
            .map_err(|e| e.to_string())?;

    if active_chunks.is_empty() {
        index.clear();
        index.save(storage_dir.join("faiss.index").to_str().unwrap());
        return Ok(());
    }

    let mut new_vectors = Vec::with_capacity(active_chunks.len());
    let mut id_updates: Vec<(i32, i64)> = Vec::new();

    for (chunk_id, old_faiss_id) in active_chunks {
        if let Some(vec) = index.get_vector(old_faiss_id as usize) {
            let new_faiss_id = new_vectors.len() as i64;
            new_vectors.push(vec.clone());
            if new_faiss_id != old_faiss_id {
                id_updates.push((chunk_id, new_faiss_id));
            }
        }
    }

    if !id_updates.is_empty() {
        let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
        for (chunk_id, new_faiss_id) in id_updates {
            sqlx::query("UPDATE chunks SET faiss_id = ? WHERE id = ?")
                .bind(new_faiss_id)
                .bind(chunk_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
        }
        tx.commit().await.map_err(|e| e.to_string())?;
    }

    index.set_vectors(new_vectors);
    index.save(storage_dir.join("faiss.index").to_str().unwrap());

    Ok(())
}

#[tauri::command]
pub async fn delete_book(
    book_id: String,
    pool: tauri::State<'_, SqlitePool>,
    storage: tauri::State<'_, AppStorage>,
) -> Result<(), String> {
    let _ = sqlx::query("DELETE FROM lessons WHERE book_id = ?")
        .bind(&book_id)
        .execute(pool.inner())
        .await;

    let _ = sqlx::query("DELETE FROM learning_paths WHERE book_id = ?")
        .bind(&book_id)
        .execute(pool.inner())
        .await;

    sqlx::query("DELETE FROM chunks WHERE book_id = ?")
        .bind(&book_id)
        .execute(pool.inner())
        .await
        .map_err(|e| e.to_string())?;

    sqlx::query("DELETE FROM books WHERE id = ?")
        .bind(&book_id)
        .execute(pool.inner())
        .await
        .map_err(|e| e.to_string())?;

    let _ = purge_ghost_vectors(pool.inner(), &storage.dir).await;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{clear_markdown_formatting, reorder_books_in_db, Book};
    use crate::sqlx_db::init_db;
    use sqlx::sqlite::SqliteConnectOptions;
    use std::str::FromStr;

    #[test]
    fn removes_unusual_symbols_and_markdown() {
        let input = "### Title \u{FFFD}\u{FFFD}\u{FFFD} with \u{E001}private\u{0007} and\u{200B} zero-width *** text.";
        let output = clear_markdown_formatting(input);
        assert_eq!(output, "Title with private and zero-width text.");
    }

    #[test]
    fn preserves_normal_text_and_punctuation() {
        let input = "RAG (Retrieval-Augmented Generation) costs $0.01 — it’s \"fast\" & accurate!";
        let output = clear_markdown_formatting(input);
        assert_eq!(output, input);
    }

    #[tokio::test]
    async fn reorders_books_in_sqlite() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:").unwrap();
        let pool = init_db(options).await.unwrap();

        for (idx, id) in ["b1", "b2", "b3"].iter().enumerate() {
            sqlx::query("INSERT INTO books (id, title, file_path, sort_order) VALUES (?, ?, ?, ?)")
                .bind(id)
                .bind(format!("Book {id}"))
                .bind(format!("/tmp/{id}.pdf"))
                .bind(idx as i64)
                .execute(&pool)
                .await
                .unwrap();
        }

        let new_order = vec!["b3".to_string(), "b1".to_string(), "b2".to_string()];
        reorder_books_in_db(&pool, &new_order).await.unwrap();

        let books: Vec<Book> = sqlx::query_as(
            "SELECT id, title FROM books ORDER BY sort_order ASC, created_at ASC, rowid ASC",
        )
        .fetch_all(&pool)
        .await
        .unwrap();

        let ids: Vec<String> = books.into_iter().map(|b| b.id).collect();
        assert_eq!(ids, new_order);
    }
}
