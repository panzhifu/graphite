//! Employee node panel: renders the employee's fixed GLB avatar as a
//! static rasterised portrait plus a name / employee-id summary line.
//!
//! The avatar bytes come from the node's `avatar` [`AssetRef`] (stored in the
//! document asset store) and fall back to `<home>/organization/avatars/<id>.glb`.
//! Rasterising a mesh is comparatively expensive, so each `(node, side, yaw)`
//! result is cached as encoded PNG bytes and only re-rendered when the avatar
//! identity changes. Decoding the PNG and uploading it to the GPU is handled by
//! GPUI's own asset cache keyed on the byte hash.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use graphite_company_model::{CompanyContent, EmployeeNode};
use pg_model::{AssetRef, Document, Node, NodeId};

use super::{Panel, Row};

/// Rasterised portrait edge length in device pixels.
const SIDE: u32 = 512;
/// Default yaw applied to every employee portrait, in degrees.
const DEFAULT_YAW: f64 = 28.;
/// File size ceiling for a fallback GLB loaded from disk (matches the encoder).
const MAX_GLB_BYTES: u64 = 16 * 1024 * 1024;
/// Upper bound on cached portraits; the roster is small so this is generous.
const CACHE_CAP: usize = 256;

/// Summary shown under the portrait: `name` then `employee_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub name: String,
    pub employee_id: String,
}

fn payload_of(node: &Node) -> Option<EmployeeNode> {
    match CompanyContent::read(node).ok()? {
        CompanyContent::Employee(value) => Some(*value),
        _ => None,
    }
}

pub(crate) fn summary_of(node: &Node) -> Option<Summary> {
    let payload = payload_of(node)?;
    Some(Summary {
        name: payload.profile.name,
        employee_id: payload.employee_id.as_str().to_owned(),
    })
}

/// The node's avatar reference, if the payload carries one.
fn avatar_of(node: &Node) -> Option<AssetRef> {
    payload_of(node)?.avatar
}

/// Resolve the GLB bytes for an employee node. Prefers the document asset store
/// (the fixed avatar written by the directory writer); falls back to
/// `<home>/organization/avatars/<employee_id>.glb`.
fn glb_bytes(doc: &Document, node: &Node, summary: &Summary) -> Result<Vec<u8>, String> {
    if let Some(asset) = avatar_of(node)
        && let Some(bytes) = doc.assets().get_by_hash(&asset.hash)
    {
        return Ok(bytes.to_vec());
    }
    let path = avatar_path(&summary.employee_id)?;
    read_limited(&path, MAX_GLB_BYTES)
}

fn avatar_path(employee_id: &str) -> Result<PathBuf, String> {
    let home = pg_employee::roster::resolve_home()?;
    Ok(home
        .join("organization")
        .join("avatars")
        .join(format!("{employee_id}.glb")))
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let meta =
        std::fs::metadata(path).map_err(|e| format!("无法读取形象 {}，{e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("形象 {} 不是普通文件", path.display()));
    }
    if meta.len() > limit {
        return Err(format!("形象文件超过 {limit} 字节上限"));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(path)
        .map_err(|e| format!("无法打开形象 {}，{e}", path.display()))?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("读取形象失败，{e}"))?;
    Ok(bytes)
}

/// Rasterise `bytes` (a GLB) at `side` px and `yaw` degrees, returning encoded
/// PNG bytes. Kept free of filesystem access so it is easy to test directly.
pub(crate) fn rasterise(
    bytes: &[u8],
    employee_id: &str,
    side: u32,
    yaw_deg: f64,
) -> Result<Vec<u8>, String> {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder};
    let model = pg_employee::Model::from_glb(bytes, employee_id)?;
    let rgba = model.render(side, yaw_deg.to_radians() as f32)?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, side, side, ExtendedColorType::Rgba8)
        .map_err(|e| format!("PNG 编码失败，{e}"))?;
    Ok(png)
}

/// Identity of a rendered portrait, used as the cache key.
#[derive(Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    node: u128,
    avatar: String,
    side: u32,
    yaw_deg: u32,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<CacheKey, Result<Vec<u8>, String>>,
    order: Vec<CacheKey>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Encoded PNG (or an error message) for the employee portrait of `node`.
/// Results are cached per `(node, avatar, side, yaw)`.
pub(crate) fn portrait(doc: &Document, id: NodeId, node: &Node) -> Result<Vec<u8>, String> {
    let Some(summary) = summary_of(node) else {
        return Err("员工节点数据缺失".into());
    };
    let avatar = avatar_of(node)
        .map(|a| a.hash)
        .unwrap_or_else(|| format!("file:{}", summary.employee_id));
    let key = CacheKey {
        node: id.get().as_u128(),
        avatar,
        side: SIDE,
        yaw_deg: DEFAULT_YAW as u32,
    };

    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(Cache::default);
    if let Some(hit) = cache.entries.get(&key) {
        return hit.clone();
    }
    let result = match glb_bytes(doc, node, &summary) {
        Ok(bytes) => rasterise(&bytes, &summary.employee_id, SIDE, DEFAULT_YAW),
        Err(e) => Err(e),
    };
    if cache.entries.len() >= CACHE_CAP
        && let Some(oldest) = cache.order.first().cloned()
    {
        cache.entries.remove(&oldest);
        cache.order.remove(0);
    }
    cache.order.push(key.clone());
    cache.entries.insert(key, result.clone());
    result
}

/// Panel used purely to give the employee node its default size. The portrait
/// and summary are drawn by a dedicated branch in `paint/company.rs`; this panel's row
/// is a fallback name projection that the branch lays out itself.
pub(crate) fn employee_panel() -> &'static Panel {
    // The portrait and summary are painted by a dedicated branch in `paint/company.rs`;
    // these rows only establish the node's default size. The tall `Preview` row
    // reserves room for the portrait, the `Text` row for the summary line.
    const ROWS: &[Row] = &[
        Row::Preview {
            inputs: &[],
            height: 220.,
            framing: |_| 0.5,
        },
        Row::Text {
            key: "employee.name",
            placeholder: "员工",
            lines: 1,
        },
    ];
    const PANEL: Panel = Panel {
        title: "员工",
        width: 240.,
        rows: ROWS,
    };
    &PANEL
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::Transform2D;

    fn test_node(json: Option<&str>) -> Node {
        let mut node = Node::new(
            graphite_company_model::DISPLAY_CARD,
            Transform2D::default(),
            pg_model::Revision::new(0, pg_model::ActorId::from_u128(1)),
        );
        if let Some(json) = json
            && let Ok(value) = serde_json::from_str(json)
        {
            node.content = CompanyContent::Employee(value).content().unwrap();
        }
        node
    }

    fn employee_json(name: &str, id: &str) -> String {
        format!(
            r#"{{"schema_version":1,"employee_id":"{id}","profile":{{"name":"{name}","status":"active","direction":"","role_ids":[],"skills":[],"appointments":[]}},"tags":[],"memories":[],"reviews":[]}}"#
        )
    }

    #[test]
    fn summary_reads_name_and_id() {
        let node = test_node(Some(&employee_json("李雷", "GH-0000")));
        let summary = summary_of(&node).expect("summary");
        assert_eq!(summary.name, "李雷");
        assert_eq!(summary.employee_id, "GH-0000");
    }

    #[test]
    fn summary_is_none_without_payload() {
        assert!(summary_of(&test_node(None)).is_none());
        assert!(summary_of(&test_node(Some("not json"))).is_none());
    }

    #[test]
    fn avatar_is_none_for_empty_payload() {
        let node = test_node(Some(&employee_json("无名", "GH-0007")));
        assert!(avatar_of(&node).is_none());
    }

    #[test]
    fn portrait_missing_payload_errors_without_panic() {
        let doc = Document::new(pg_model::DocumentId::new());
        let node = test_node(None);
        assert!(portrait(&doc, NodeId::new(), &node).is_err());
    }

    #[test]
    fn rasterise_rejects_garbage_without_panic() {
        assert!(rasterise(b"not a glb at all", "GH-0000", SIDE, DEFAULT_YAW).is_err());
    }

    /// Renders a real GLB when one is available on disk; skipped otherwise so
    /// the test stays hermetic on machines without the roster assets.
    #[test]
    fn rasterise_real_glb_when_available() {
        let Some(path) = std::env::var_os("GRAPHITE_HOME")
            .map(PathBuf::from)
            .map(|home| home.join("organization/avatars/GH-0000.glb"))
            .filter(|p| p.is_file())
        else {
            return;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let png = rasterise(&bytes, "GH-0000", 128, DEFAULT_YAW).expect("render");
        assert!(png.starts_with(b"\x89PNG"));
    }
}
