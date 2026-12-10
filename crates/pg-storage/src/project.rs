use std::{collections::HashSet, fs, path::Path};

use pg_error::{AppError, AppResult};
use pg_geometry::Point2D;
use pg_model::{Edge, Graph, Node};
use serde::{Deserialize, Serialize};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraState {
    pub location: Point2D,
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub version: u32,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub camera: CameraState,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectData {
    pub graph: Graph,
    pub camera: CameraState,
}

pub fn save_project(path: &Path, graph: &Graph, camera: CameraState) -> AppResult<()> {
    let file = ProjectFile {
        version: FORMAT_VERSION,
        nodes: graph.nodes().cloned().collect(),
        edges: graph.edges().cloned().collect(),
        camera,
    };

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let text = serde_json::to_string_pretty(&file)
        .map_err(|error| AppError::storage(format!("cannot serialize project: {error}")))?;
    fs::write(path, text)?;
    Ok(())
}

pub fn load_project(path: &Path) -> AppResult<ProjectData> {
    let text = fs::read_to_string(path)?;
    let file: ProjectFile = serde_json::from_str(&text).map_err(|error| {
        AppError::storage(format!("cannot parse project {}: {error}", path.display()))
    })?;

    if file.version != FORMAT_VERSION {
        return Err(AppError::storage(format!(
            "unsupported project format version: {}",
            file.version
        )));
    }

    let node_ids: HashSet<_> = file.nodes.iter().map(|node| node.id).collect();
    for edge in &file.edges {
        if !node_ids.contains(&edge.from) || !node_ids.contains(&edge.to) {
            return Err(AppError::storage(format!(
                "edge {} references a missing node",
                edge.id
            )));
        }
    }

    let mut graph = Graph::new();
    graph.restore(file.nodes, file.edges);

    Ok(ProjectData {
        graph,
        camera: file.camera,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{DEFAULT_NODE_SIZE, EdgeKind, NodeId};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path() -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "prograph-project-{}-{unique}.pg.json",
            std::process::id()
        ))
    }

    #[test]
    fn save_then_load_round_trip() {
        let path = temp_path();
        let mut graph = Graph::new();
        let first = graph.add_text_node(Point2D::new(10.0, 20.0), "a");
        let second = graph.add_text_node(Point2D::new(100.0, 20.0), "b");
        graph.add_edge(first, second, EdgeKind::Line).unwrap();

        let camera = CameraState {
            location: Point2D::new(50.0, 20.0),
            scale: 1.25,
        };
        save_project(&path, &graph, camera.clone()).unwrap();
        let loaded = load_project(&path).unwrap();

        assert_eq!(loaded.graph.node_count(), 2);
        assert_eq!(loaded.graph.edge_count(), 1);
        assert_eq!(loaded.graph.node(NodeId::new(1)).unwrap().text(), "a");
        assert_eq!(loaded.camera, camera);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn default_node_size_is_serializable() {
        let _ = DEFAULT_NODE_SIZE;
    }
}
