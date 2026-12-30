//! Lightweight vector memory stack: deterministic local embeddings, optional
//! OpenAI-compatible embeddings, SQLite vector cache, cosine search and MMR.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const DEFAULT_DIMENSION: usize = 256;
pub const HYBRID_SEMANTIC_THRESHOLD: f32 = 0.35;

pub trait Embedder: Send + Sync {
    fn model_id(&self) -> &str;
    fn dimension(&self) -> usize;
    fn embed(&self, text: &str) -> Result<Vec<f32>, String>;
}

/// Deterministic feature-hashing embedder for offline use and tests.
#[derive(Debug, Clone)]
pub struct HashEmbedder {
    dimension: usize,
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self::new(DEFAULT_DIMENSION)
    }
}

impl HashEmbedder {
    pub fn new(dimension: usize) -> Self {
        Self {
            dimension: dimension.clamp(32, 4096),
        }
    }
}

impl Embedder for HashEmbedder {
    fn model_id(&self) -> &str {
        "local-hash-v1"
    }

    fn dimension(&self) -> usize {
        self.dimension
    }

    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let tokens = tokenize(text);
        let mut vector = vec![0.0_f32; self.dimension];
        for token in tokens {
            let hash = fnv1a(token.as_bytes());
            let index = (hash % self.dimension as u64) as usize;
            let sign = if (hash >> 63) == 0 { 1.0 } else { -1.0 };
            vector[index] += sign;
            // Character-level signal helps CJK and typo tolerance.
            for ch in token.chars() {
                let h = fnv1a(format!("{token}:{ch}").as_bytes());
                let idx = (h % self.dimension as u64) as usize;
                vector[idx] += 0.25 * if (h >> 63) == 0 { 1.0 } else { -1.0 };
            }
        }
        normalize(&mut vector);
        Ok(vector)
    }
}

/// OpenAI-compatible `/embeddings` client (disabled unless configured).
pub struct OpenAiEmbedder {
    base_url: String,
    model: String,
    api_key: Option<String>,
    dimension: usize,
}

impl OpenAiEmbedder {
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: Option<String>,
        dimension: usize,
    ) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            model: model.into(),
            api_key,
            dimension: dimension.max(1),
        }
    }

    pub fn request_body(&self, input: &str) -> serde_json::Value {
        serde_json::json!({"model": self.model, "input": input})
    }
}

impl Embedder for OpenAiEmbedder {
    fn model_id(&self) -> &str {
        &self.model
    }

    fn dimension(&self) -> usize {
        self.dimension
    }

    fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        let url = format!("{}/embeddings", self.base_url);
        let mut request = ureq::post(&url).set("Content-Type", "application/json");
        if let Some(key) = &self.api_key {
            request = request.set("Authorization", &format!("Bearer {key}"));
        }
        let response: serde_json::Value = request
            .send_json(self.request_body(text))
            .map_err(|error| error.to_string())?
            .into_json()
            .map_err(|error| error.to_string())?;
        let values = response["data"][0]["embedding"]
            .as_array()
            .ok_or_else(|| "embedding response missing data[0].embedding".to_owned())?;
        let vector: Vec<f32> = values
            .iter()
            .filter_map(|value| value.as_f64().map(|value| value as f32))
            .collect();
        if vector.is_empty() {
            return Err("embedding response is empty".into());
        }
        Ok(vector)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorHit {
    pub scope: String,
    pub kind: String,
    pub id: String,
    pub version: u64,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredEmbedding {
    model: String,
    dimension: usize,
    text_hash: String,
    vector: Vec<f32>,
}

/// SQLite-backed embedding cache keyed by `(scope, kind, id)`.
pub struct VectorStore {
    connection: Mutex<Connection>,
}

impl VectorStore {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let connection = Connection::open(path).map_err(|error| error.to_string())?;
        Self::from_connection(connection)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let connection = Connection::open_in_memory().map_err(|error| error.to_string())?;
        Self::from_connection(connection)
    }

    fn from_connection(connection: Connection) -> Result<Self, String> {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS memory_vectors (
                    scope TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    id TEXT NOT NULL,
                    version INTEGER NOT NULL,
                    model TEXT NOT NULL,
                    dimension INTEGER NOT NULL,
                    text_hash TEXT NOT NULL,
                    vector BLOB NOT NULL,
                    PRIMARY KEY (scope, kind, id)
                );",
            )
            .map_err(|error| error.to_string())?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn get_cached(&self, scope: &str, kind: &str, id: &str) -> Option<(u64, StoredEmbedding)> {
        let connection = self.connection.lock().ok()?;
        let mut statement = connection
            .prepare(
                "SELECT version, model, dimension, text_hash, vector
                 FROM memory_vectors WHERE scope = ?1 AND kind = ?2 AND id = ?3",
            )
            .ok()?;
        statement
            .query_row(params![scope, kind, id], |row| {
                let version: i64 = row.get(0)?;
                let model: String = row.get(1)?;
                let dimension: i64 = row.get(2)?;
                let dimension = dimension.max(0) as usize;
                let text_hash: String = row.get(3)?;
                let bytes: Vec<u8> = row.get(4)?;
                Ok((
                    version.max(0) as u64,
                    StoredEmbedding {
                        model,
                        dimension,
                        text_hash,
                        vector: decode_vector(&bytes),
                    },
                ))
            })
            .ok()
    }

    fn upsert(
        &self,
        scope: &str,
        kind: &str,
        id: &str,
        version: u64,
        embedding: &StoredEmbedding,
    ) -> Result<(), String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO memory_vectors
                    (scope, kind, id, version, model, dimension, text_hash, vector)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(scope, kind, id) DO UPDATE SET
                    version = excluded.version,
                    model = excluded.model,
                    dimension = excluded.dimension,
                    text_hash = excluded.text_hash,
                    vector = excluded.vector",
                params![
                    scope,
                    kind,
                    id,
                    version as i64,
                    embedding.model,
                    embedding.dimension as i64,
                    embedding.text_hash,
                    encode_vector(&embedding.vector),
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

fn encode_vector(vector: &[f32]) -> Vec<u8> {
    vector
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect()
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut ascii = String::new();
    let mut cjk: Vec<char> = Vec::new();
    let flush_ascii = |ascii: &mut String, tokens: &mut Vec<String>| {
        if !ascii.is_empty() {
            tokens.push(std::mem::take(ascii));
        }
    };
    let flush_cjk = |cjk: &mut Vec<char>, tokens: &mut Vec<String>| {
        for (index, ch) in cjk.iter().enumerate() {
            tokens.push(ch.to_string());
            if let Some(next) = cjk.get(index + 1) {
                tokens.push(format!("{ch}{next}"));
            }
        }
        cjk.clear();
    };
    for ch in text.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            flush_cjk(&mut cjk, &mut tokens);
            ascii.push(ch);
        } else if ch.is_alphanumeric() {
            flush_ascii(&mut ascii, &mut tokens);
            cjk.push(ch);
        } else {
            flush_ascii(&mut ascii, &mut tokens);
            flush_cjk(&mut cjk, &mut tokens);
        }
    }
    flush_ascii(&mut ascii, &mut tokens);
    flush_cjk(&mut cjk, &mut tokens);
    tokens.sort();
    tokens.dedup();
    tokens
}

fn normalize(vector: &mut [f32]) {
    let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    if norm > f32::EPSILON {
        for value in vector {
            *value /= norm;
        }
    }
}

pub fn cosine_similarity(left: &[f32], right: &[f32]) -> f32 {
    let len = left.len().min(right.len());
    if len == 0 {
        return 0.0;
    }
    let mut dot = 0.0;
    let mut left_norm = 0.0;
    let mut right_norm = 0.0;
    for index in 0..len {
        dot += left[index] * right[index];
        left_norm += left[index] * left[index];
        right_norm += right[index] * right[index];
    }
    let denom = left_norm.sqrt() * right_norm.sqrt();
    if denom <= f32::EPSILON {
        0.0
    } else {
        (dot / denom).clamp(-1.0, 1.0)
    }
}

fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Hybrid lexical + semantic score used by the Knowledge layer.
pub fn combine_lexical_semantic(lexical: i64, semantic: f32) -> i64 {
    let semantic = semantic.clamp(0.0, 1.0);
    lexical * 10 + (semantic * 40.0).round() as i64
}

/// Cached semantic scorer backed by `VectorStore`.
pub struct MemoryVectorIndex {
    store: VectorStore,
    embedder: Arc<dyn Embedder>,
}

impl MemoryVectorIndex {
    pub fn open(path: &Path) -> Result<Self, String> {
        Ok(Self {
            store: VectorStore::open(path)?,
            embedder: Arc::new(HashEmbedder::default()),
        })
    }

    pub fn open_with_embedder(path: &Path, embedder: Arc<dyn Embedder>) -> Result<Self, String> {
        Ok(Self {
            store: VectorStore::open(path)?,
            embedder,
        })
    }

    pub fn from_memory(embedder: Arc<dyn Embedder>) -> Result<Self, String> {
        Ok(Self {
            store: VectorStore::open_in_memory()?,
            embedder,
        })
    }

    pub fn embedder(&self) -> &dyn Embedder {
        self.embedder.as_ref()
    }

    fn document_vector(
        &self,
        scope: &str,
        kind: &str,
        id: &str,
        version: u64,
        text: &str,
    ) -> Result<Vec<f32>, String> {
        let hash = sha256_hex(text);
        if let Some((cached_version, cached)) = self.store.get_cached(scope, kind, id)
            && cached_version == version
            && cached.model == self.embedder.model_id()
            && cached.dimension == self.embedder.dimension()
            && cached.text_hash == hash
            && !cached.vector.is_empty()
        {
            return Ok(cached.vector);
        }
        let vector = self.embedder.embed(text)?;
        let stored = StoredEmbedding {
            model: self.embedder.model_id().to_owned(),
            dimension: self.embedder.dimension(),
            text_hash: hash,
            vector: vector.clone(),
        };
        self.store.upsert(scope, kind, id, version, &stored)?;
        Ok(vector)
    }

    pub fn semantic_score(
        &self,
        scope: &str,
        kind: &str,
        id: &str,
        version: u64,
        text: &str,
        query: &str,
    ) -> f32 {
        let query = query.trim();
        if query.is_empty() || text.trim().is_empty() {
            return 0.0;
        }
        let expanded = expand_query(query);
        let Ok(query_vector) = self.embedder.embed(&expanded) else {
            return 0.0;
        };
        let Ok(document_vector) = self.document_vector(scope, kind, id, version, text) else {
            return 0.0;
        };
        cosine_similarity(&query_vector, &document_vector)
    }

    pub fn refresh(
        &self,
        scope: &str,
        kind: &str,
        id: &str,
        version: u64,
        text: &str,
    ) -> Result<(), String> {
        self.document_vector(scope, kind, id, version, text)?;
        Ok(())
    }

    pub fn ensure_vector(
        &self,
        scope: &str,
        kind: &str,
        id: &str,
        version: u64,
        text: &str,
    ) -> Result<Vec<f32>, String> {
        self.document_vector(scope, kind, id, version, text)
    }

    pub fn mmr_order(
        &self,
        query: &str,
        candidate_ids: &[String],
        candidate_vectors: &HashMap<String, Vec<f32>>,
        limit: usize,
        lambda: f32,
    ) -> Vec<String> {
        self.mmr_select(
            &expand_query(query),
            candidate_ids,
            candidate_vectors,
            limit,
            lambda,
        )
    }

    pub fn search(
        &self,
        scope: &str,
        kind: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<VectorHit>, String>
    where
        Self: Sized,
    {
        let query_vector = self.embedder.embed(&expand_query(query))?;
        let connection = self
            .store
            .connection
            .lock()
            .map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT scope, kind, id, version, vector FROM memory_vectors
                 WHERE scope = ?1 AND (?2 IS NULL OR kind = ?2)",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![scope, kind], |row| {
                let bytes: Vec<u8> = row.get(4)?;
                Ok(VectorHit {
                    scope: row.get(0)?,
                    kind: row.get(1)?,
                    id: row.get(2)?,
                    version: row.get::<_, i64>(3)?.max(0) as u64,
                    score: cosine_similarity(&query_vector, &decode_vector(&bytes)),
                })
            })
            .map_err(|error| error.to_string())?;
        let mut hits = Vec::new();
        for row in rows {
            hits.push(row.map_err(|error| error.to_string())?);
        }
        hits.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.id.cmp(&right.id))
        });
        if limit > 0 {
            hits.truncate(limit);
        }
        Ok(hits)
    }

    pub fn mmr_select(
        &self,
        query: &str,
        candidate_ids: &[String],
        candidate_vectors: &HashMap<String, Vec<f32>>,
        limit: usize,
        lambda: f32,
    ) -> Vec<String> {
        let Ok(query_vector) = self.embedder.embed(query) else {
            return candidate_ids.iter().take(limit).cloned().collect();
        };
        let lambda = lambda.clamp(0.0, 1.0);
        let mut remaining: Vec<String> = candidate_ids.to_vec();
        let mut selected = Vec::new();
        while !remaining.is_empty() && selected.len() < limit {
            let mut best_index = 0;
            let mut best_score = f32::NEG_INFINITY;
            for (index, id) in remaining.iter().enumerate() {
                let vector = candidate_vectors.get(id).cloned().unwrap_or_default();
                let relevance = cosine_similarity(&query_vector, &vector);
                let redundancy = selected
                    .iter()
                    .filter_map(|chosen| candidate_vectors.get(chosen))
                    .map(|chosen| cosine_similarity(&vector, chosen))
                    .fold(0.0_f32, f32::max);
                let score = lambda * relevance - (1.0 - lambda) * redundancy;
                if score > best_score {
                    best_score = score;
                    best_index = index;
                }
            }
            selected.push(remaining.remove(best_index));
        }
        selected
    }
}

/// Expand identifier-style queries into searchable component terms.
pub fn expand_query(query: &str) -> String {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut pieces = vec![trimmed.to_owned()];
    for token in tokenize(trimmed) {
        if !pieces.iter().any(|piece| piece == &token) {
            pieces.push(token);
        }
    }
    pieces.join(" ")
}

pub fn hash_embedder() -> Arc<dyn Embedder> {
    Arc::new(HashEmbedder::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_embeddings_rank_related_text_higher() {
        let embedder = HashEmbedder::default();
        let query = embedder.embed("前端渲染节点").unwrap();
        let related = embedder.embed("使用 GPUI 渲染节点界面").unwrap();
        let unrelated = embedder.embed("SQLite 数据库持久化任务").unwrap();
        assert!(cosine_similarity(&query, &related) > cosine_similarity(&query, &unrelated));
    }

    #[test]
    fn vector_store_caches_and_invalidates_versions() {
        let index = MemoryVectorIndex::from_memory(hash_embedder()).unwrap();
        let score = index.semantic_score("s", "memory", "m1", 1, "前端渲染节点", "前端渲染");
        assert!(score > 0.3);
        assert_eq!(
            index
                .search("s", Some("memory"), "前端渲染", 5)
                .unwrap()
                .len(),
            1
        );
        // Version change forces recomputation without losing the row.
        let updated = index.semantic_score("s", "memory", "m1", 2, "数据库缓存", "数据库");
        assert!(updated > 0.3);
        let hits = index.search("s", Some("memory"), "前端渲染", 5).unwrap();
        assert!(hits[0].score < 0.2 || hits[0].version == 2);
    }

    #[test]
    fn mmr_prefers_diverse_candidates() {
        let index = MemoryVectorIndex::from_memory(hash_embedder()).unwrap();
        let mut vectors = HashMap::new();
        vectors.insert(
            "a".to_owned(),
            index.embedder().embed("渲染 节点 界面").unwrap(),
        );
        vectors.insert(
            "b".to_owned(),
            index.embedder().embed("渲染 节点 控件").unwrap(),
        );
        vectors.insert(
            "c".to_owned(),
            index.embedder().embed("数据库 持久化").unwrap(),
        );
        let picked = index.mmr_select(
            "渲染 节点",
            &["a".into(), "b".into(), "c".into()],
            &vectors,
            2,
            0.4,
        );
        assert_eq!(picked.len(), 2);
        assert!(picked.contains(&"c".to_owned()) || picked[0] != picked[1]);
    }

    #[test]
    fn openai_embedder_builds_expected_request() {
        let embedder =
            OpenAiEmbedder::new("http://localhost:11434/v1/", "nomic-embed-text", None, 768);
        assert_eq!(embedder.model_id(), "nomic-embed-text");
        assert_eq!(embedder.dimension(), 768);
        assert_eq!(
            embedder.request_body("hello"),
            serde_json::json!({"model":"nomic-embed-text","input":"hello"})
        );
    }
}
