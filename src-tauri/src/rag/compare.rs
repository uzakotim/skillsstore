//! Comparison of three exact-or-production retrieval indexes.
//!
//! * `listIndexing` scans every vector and ranks by cosine similarity.
//! * `vectorIndexing` is the app's flat vector store, which ranks by squared L2.
//! * `treeIndexing` is a vantage-point tree over angular distance. Angular
//!   distance ranks vectors the same way cosine similarity does, and it is a
//!   metric, so the tree can prune safely.

use super::faiss::VectorIndex;
use crate::books::{chunk_with_overlap, extract_cleaned_pages};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Neighbor {
    pub id: usize,
    pub cosine_similarity: f32,
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    let mut dot = 0.0;
    let mut norm_a = 0.0;
    let mut norm_b = 0.0;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 {
        0.0
    } else {
        (dot / denom).clamp(-1.0, 1.0)
    }
}

fn angular_distance(a: &[f32], b: &[f32]) -> f32 {
    cosine_similarity(a, b).acos()
}

pub struct ListIndexing {
    vectors: Vec<Vec<f32>>,
}

impl ListIndexing {
    pub fn build(vectors: Vec<Vec<f32>>) -> Self {
        Self { vectors }
    }

    pub fn search(&self, query: &[f32], k: usize) -> Vec<Neighbor> {
        let mut scored: Vec<Neighbor> = self
            .vectors
            .iter()
            .enumerate()
            .map(|(id, vector)| Neighbor {
                id,
                cosine_similarity: cosine_similarity(query, vector),
            })
            .collect();
        scored.sort_by(|a, b| b.cosine_similarity.total_cmp(&a.cosine_similarity));
        scored.truncate(k);
        scored
    }
}

pub struct VectorIndexing {
    index: VectorIndex,
    vectors: Vec<Vec<f32>>,
}

impl VectorIndexing {
    pub fn build(vectors: Vec<Vec<f32>>) -> Self {
        let dimension = vectors.first().map(|vector| vector.len() as u32).unwrap_or(0);
        let mut index = VectorIndex::new(dimension);
        for vector in &vectors {
            index.add(vector);
        }
        Self { index, vectors }
    }

    /// Nearest neighbors in the app's squared-L2 order. The reported score is
    /// the cosine similarity of each L2 neighbor, not the L2 distance itself.
    pub fn search(&self, query: &[f32], k: usize) -> Vec<Neighbor> {
        self.index
            .search(query, k)
            .into_iter()
            .map(|id| {
                let id = id as usize;
                Neighbor {
                    id,
                    cosine_similarity: cosine_similarity(query, &self.vectors[id]),
                }
            })
            .collect()
    }
}

struct TreeNode {
    vantage: usize,
    threshold: f32,
    left: Option<usize>,
    right: Option<usize>,
    /// Points kept on this node and compared directly.
    extras: Vec<usize>,
}

pub struct TreeIndexing {
    vectors: Vec<Vec<f32>>,
    nodes: Vec<TreeNode>,
    root: Option<usize>,
}

impl TreeIndexing {
    pub fn build(vectors: Vec<Vec<f32>>) -> Self {
        let mut nodes = Vec::new();
        let ids: Vec<usize> = (0..vectors.len()).collect();
        let root = build_node(&vectors, &ids, &mut nodes);
        Self {
            vectors,
            nodes,
            root,
        }
    }

    pub fn search(&self, query: &[f32], k: usize) -> Vec<Neighbor> {
        let mut best: Vec<(usize, f32)> = Vec::new();
        if let Some(root) = self.root {
            self.search_node(root, query, k, &mut best);
        }
        best.sort_by(|a, b| a.1.total_cmp(&b.1));
        best.into_iter()
            .take(k)
            .map(|(id, _distance)| Neighbor {
                id,
                cosine_similarity: cosine_similarity(query, &self.vectors[id]),
            })
            .collect()
    }

    fn search_node(&self, node_idx: usize, query: &[f32], k: usize, best: &mut Vec<(usize, f32)>) {
        let vantage = self.nodes[node_idx].vantage;
        let threshold = self.nodes[node_idx].threshold;
        let left = self.nodes[node_idx].left;
        let right = self.nodes[node_idx].right;
        let extras = self.nodes[node_idx].extras.clone();

        consider(best, k, vantage, angular_distance(query, &self.vectors[vantage]));
        for id in extras {
            consider(best, k, id, angular_distance(query, &self.vectors[id]));
        }

        if left.is_none() && right.is_none() {
            return;
        }

        let distance = angular_distance(query, &self.vectors[vantage]);
        // The second child is the farther side. `second_is_outside` selects the
        // pruning rule for that side.
        let (first, second_is_outside) = if distance <= threshold {
            (left, true)
        } else {
            (right, false)
        };

        if let Some(child) = first {
            self.search_node(child, query, k, best);
        }

        let tau = tau(best, k);
        let prune_second = if second_is_outside {
            distance + tau <= threshold
        } else {
            distance >= threshold + tau
        };
        if prune_second {
            return;
        }
        let second = if second_is_outside { right } else { left };
        if let Some(child) = second {
            self.search_node(child, query, k, best);
        }
    }
}

fn consider(best: &mut Vec<(usize, f32)>, k: usize, id: usize, distance: f32) {
    if k == 0 || best.iter().any(|(existing, _)| *existing == id) {
        return;
    }
    if best.len() < k {
        best.push((id, distance));
        best.sort_by(|a, b| a.1.total_cmp(&b.1));
        return;
    }
    if distance < best.last().map(|(_, worst)| *worst).unwrap_or(f32::INFINITY) {
        best.pop();
        best.push((id, distance));
        best.sort_by(|a, b| a.1.total_cmp(&b.1));
    }
}

fn tau(best: &[(usize, f32)], k: usize) -> f32 {
    if best.len() < k {
        f32::INFINITY
    } else {
        best.last().map(|(_, distance)| *distance).unwrap_or(f32::INFINITY)
    }
}

fn build_node(vectors: &[Vec<f32>], ids: &[usize], nodes: &mut Vec<TreeNode>) -> Option<usize> {
    if ids.is_empty() {
        return None;
    }
    if ids.len() <= 8 {
        let node_idx = nodes.len();
        nodes.push(TreeNode {
            vantage: ids[0],
            threshold: 0.0,
            left: None,
            right: None,
            extras: ids[1..].to_vec(),
        });
        return Some(node_idx);
    }

    let vantage = ids[0];
    let mut ranked: Vec<(usize, f32)> = ids[1..]
        .iter()
        .map(|&id| (id, angular_distance(&vectors[vantage], &vectors[id])))
        .collect();
    ranked.sort_by(|a, b| a.1.total_cmp(&b.1));
    let median = ranked[ranked.len() / 2].1;
    let mut inside = Vec::new();
    let mut outside = Vec::new();
    for (id, distance) in ranked {
        if distance <= median {
            inside.push(id);
        } else {
            outside.push(id);
        }
    }

    if inside.is_empty() || outside.is_empty() {
        let node_idx = nodes.len();
        nodes.push(TreeNode {
            vantage,
            threshold: 0.0,
            left: None,
            right: None,
            extras: ids[1..].to_vec(),
        });
        return Some(node_idx);
    }

    let left = build_node(vectors, &inside, nodes);
    let right = build_node(vectors, &outside, nodes);
    let node_idx = nodes.len();
    nodes.push(TreeNode {
        vantage,
        threshold: median,
        left,
        right,
        extras: Vec::new(),
    });
    Some(node_idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_vectors() -> Vec<Vec<f32>> {
        (0..36)
            .map(|i| {
                let mut vector = vec![0.05; 12];
                vector[i % 12] = 1.0 + (i as f32) * 0.01;
                vector[(i * 5) % 12] += 0.4;
                vector
            })
            .collect()
    }

    #[test]
    fn tree_indexing_matches_list_indexing_cosine() {
        let vectors = sample_vectors();
        let list = ListIndexing::build(vectors.clone());
        let tree = TreeIndexing::build(vectors.clone());
        let vector = VectorIndexing::build(vectors.clone());

        for (i, query) in vectors.iter().enumerate() {
            let list_hit = &list.search(query, 1)[0];
            let tree_hit = &tree.search(query, 1)[0];
            assert!(
                (list_hit.cosine_similarity - tree_hit.cosine_similarity).abs() < 1e-4,
                "query {i}: list {} tree {}",
                list_hit.cosine_similarity,
                tree_hit.cosine_similarity
            );
            assert!(list_hit.cosine_similarity > 0.99);

            let vector_hit = &vector.search(query, 1)[0];
            assert!(vector_hit.cosine_similarity <= list_hit.cosine_similarity + 1e-4);
        }
    }

    #[tokio::test]
    async fn compare_indexing_methods_on_rag_pdf() {
        let pdf = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../sample_pdf/RAG-1.pdf");
        let pages = extract_cleaned_pages(pdf.to_str().expect("pdf path is utf-8"))
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", pdf.display()));
        assert!(!pages.is_empty(), "RAG-1.pdf produced no extractable pages");

        let mut chunks = Vec::new();
        for page in &pages {
            for piece in chunk_with_overlap(&page.text, 180, 30) {
                let text = piece.trim().to_string();
                if text.split_whitespace().count() >= 20 {
                    chunks.push((page.page_number, text));
                }
            }
        }
        assert!(
            chunks.len() >= 5,
            "expected several chunks from RAG-1.pdf, got {}",
            chunks.len()
        );

        let model = std::env::var("EMBED_MODEL").unwrap_or_else(|_| "nomic-embed-text".to_string());
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(180))
            .build()
            .unwrap();
        let mut embeddings = Vec::with_capacity(chunks.len());
        for batch in chunks.chunks(32) {
            let input: Vec<String> = batch.iter().map(|(_, text)| text.clone()).collect();
            embeddings.extend(embed_batch(&client, &model, &input).await.unwrap_or_else(|error| {
                panic!(
                    "embedding {model} failed ({error}). Start Ollama and run `ollama pull {model}`."
                )
            }));
        }
        let query = "What is RAG?";
        let query_embedding = embed_batch(&client, &model, &[query.to_string()])
            .await
            .unwrap()
            .pop()
            .expect("query embedding");

        let started = Instant::now();
        let list = ListIndexing::build(embeddings.clone());
        let list_build = started.elapsed();

        let started = Instant::now();
        let vector = VectorIndexing::build(embeddings.clone());
        let vector_build = started.elapsed();

        let started = Instant::now();
        let tree = TreeIndexing::build(embeddings.clone());
        let tree_build = started.elapsed();

        let repeats = 40;
        let (list_hit, list_query) = timed_search(repeats, || list.search(&query_embedding, 1));
        let (vector_hit, vector_query) = timed_search(repeats, || vector.search(&query_embedding, 1));
        let (tree_hit, tree_query) = timed_search(repeats, || tree.search(&query_embedding, 1));

        let list_hit = list_hit.into_iter().next().expect("list hit");
        let vector_hit = vector_hit.into_iter().next().expect("vector hit");
        let tree_hit = tree_hit.into_iter().next().expect("tree hit");

        println!("\nIndexing comparison for {query:?} on {} chunks from RAG-1.pdf", chunks.len());
        println!(
            "{:<16} {:>10} {:>12} {:>10} {:>6}  preview",
            "method", "build", "query avg", "cosine", "page"
        );
        for (name, build, query_time, hit) in [
            ("listIndexing", list_build, list_query, &list_hit),
            ("vectorIndexing", vector_build, vector_query, &vector_hit),
            ("treeIndexing", tree_build, tree_query, &tree_hit),
        ] {
            let (page, text) = &chunks[hit.id];
            let preview: String = text.chars().take(72).collect();
            println!(
                "{:<16} {:>10.3?} {:>12.3?} {:>10.4} {:>6}  {}",
                name, build, query_time, hit.cosine_similarity, page, preview
            );
        }

        assert!(
            (list_hit.cosine_similarity - tree_hit.cosine_similarity).abs() < 1e-3,
            "treeIndexing should match listIndexing cosine ({} vs {})",
            tree_hit.cosine_similarity,
            list_hit.cosine_similarity
        );
        assert!(
            vector_hit.cosine_similarity <= list_hit.cosine_similarity + 1e-3,
            "vectorIndexing cosine {} exceeded the exact cosine {}",
            vector_hit.cosine_similarity,
            list_hit.cosine_similarity
        );
        assert!(chunks[list_hit.id].0 >= 1);
        assert!(list_hit.cosine_similarity.is_finite());
    }

    fn timed_search<T>(repeats: usize, mut search: impl FnMut() -> T) -> (T, std::time::Duration) {
        let warmup = search();
        let started = Instant::now();
        let mut last = warmup;
        for _ in 0..repeats {
            last = search();
        }
        (last, started.elapsed() / repeats as u32)
    }

    async fn embed_batch(
        client: &reqwest::Client,
        model: &str,
        input: &[String],
    ) -> Result<Vec<Vec<f32>>, String> {
        #[derive(serde::Serialize)]
        struct Request<'a> {
            model: &'a str,
            input: &'a [String],
        }
        #[derive(serde::Deserialize)]
        struct Response {
            embeddings: Vec<Vec<f32>>,
        }

        let response = client
            .post("http://127.0.0.1:11434/api/embed")
            .json(&Request { model, input })
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("{status}: {body}"));
        }
        let body: Response = response.json().await.map_err(|error| error.to_string())?;
        if body.embeddings.len() != input.len() {
            return Err(format!(
                "expected {} embeddings, got {}",
                input.len(),
                body.embeddings.len()
            ));
        }
        Ok(body.embeddings)
    }
}
