use gpui_base::StyledExt;
use gpui_kit::component::button::*;
use gpui_kit::*;
use pg_geometry::{Point2D, Vector2D};
use pg_model::{EdgeKind, Graph};

struct AppState {
    graph: Graph,
    next_node_x: f32,
}

impl AppState {
    fn new() -> Self {
        let mut graph = Graph::new();
        let first = graph.add_text_node(Point2D::new(0.0, 0.0), "第一个想法");
        let second = graph.add_text_node(Point2D::new(240.0, 0.0), "第二个想法");
        let _ = graph.add_edge(first, second, EdgeKind::Line);

        Self {
            graph,
            next_node_x: 480.0,
        }
    }

    fn add_node(&mut self) {
        let label = format!("新想法 {}", self.graph.node_count() + 1);
        self.graph
            .add_text_node(Point2D::new(self.next_node_x, 0.0), label);
        self.next_node_x += 80.0;
    }
}

impl Render for AppState {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child("ProGraph - Rust Native Node Graph")
            .child(format!(
                "nodes: {}, edges: {}",
                self.graph.node_count(),
                self.graph.edge_count()
            ))
            .child(
                Button::new("add-node")
                    .primary()
                    .label("Add Node")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.add_node();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("move-node")
                    .label("Move First Node")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.graph.move_node(1.into(), Vector2D::new(10.0, 10.0));
                        cx.notify();
                    })),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| AppState::new())
            })
            .detach();
        });
}
