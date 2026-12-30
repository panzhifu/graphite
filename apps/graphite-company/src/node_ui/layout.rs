//! Two-pass layout. Measure horizontal constraints before assigning heights.
//! Each final rectangle is shared by painting, pointer dispatch and native editors.
use super::{GAP, HEADER, OPTION, PAD, Panel, Row, rect};
use pg_model::{NodeId, Point2D, Rect, Size2D};
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone, Default)]
pub(crate) struct View(Rc<BTreeMap<(NodeId, &'static str), usize>>);
impl View {
    pub(super) fn scroll(
        &mut self,
        spec: &Panel,
        id: NodeId,
        size: Size2D,
        at: Point2D,
        delta: f64,
    ) -> bool {
        if delta == 0. {
            return false;
        }
        for cell in spec.cells(id, size, self).into_iter().rev() {
            if let Row::ScrollArea { key, .. } = cell.row
                && cell.range > 0
                && cell.clip.contains(at)
            {
                let old = self.get(id, key).min(cell.range);
                let next = (old as f64 - delta).round().clamp(0., cell.range as f64) as usize;
                self.set(id, key, next);
                return true;
            }
        }
        false
    }
    pub(super) fn get(&self, id: NodeId, key: &'static str) -> usize {
        self.0.get(&(id, key)).copied().unwrap_or_default()
    }
    pub(super) fn set(&mut self, id: NodeId, key: &'static str, value: usize) {
        Rc::make_mut(&mut self.0).insert((id, key), value);
    }
}

/// Horizontal track size for a container row. `Fill` is the default for
/// non-container rows; `Fixed` / `Percent` / `Auto` are exercised by layout
/// unit tests that build local panel fixtures.
#[allow(
    dead_code,
    reason = "layout DSL superset covered by node_ui unit tests"
)]
#[derive(Clone, Copy)]
pub(crate) enum Length {
    Fixed(f64),
    Percent(f64),
    Fill(f64),
    Auto,
}

#[derive(Clone, Copy)]
pub(super) struct Cell {
    pub row: Row,
    pub bounds: Rect,
    pub clip: Rect,
    pub range: usize,
}
impl Cell {
    pub fn tab_at(self, at: Point2D, n: usize) -> Option<usize> {
        if n == 0 {
            return None;
        }
        let fraction = (at.x - self.bounds.origin.x).to_f64() / self.bounds.size.width.to_f64();
        Some(((fraction * n as f64) as usize).min(n - 1))
    }
}

#[derive(Clone, Copy, Default)]
struct Height {
    min: f64,
    natural: f64,
    flexible: bool,
}

impl Height {
    fn fixed(h: f64) -> Self {
        Self {
            min: h,
            natural: h,
            flexible: false,
        }
    }
    fn tallest(self, rhs: Self) -> Self {
        Self {
            min: self.min.max(rhs.min),
            natural: self.natural.max(rhs.natural),
            flexible: self.flexible || rhs.flexible,
        }
    }
    fn append(self, rhs: Self) -> Self {
        Self {
            min: self.min + rhs.min,
            natural: self.natural + rhs.natural,
            flexible: self.flexible || rhs.flexible,
        }
    }
}

fn gaps(n: usize, gap: f64) -> f64 {
    n.saturating_sub(1) as f64 * gap
}

fn width_of(rows: &[Row]) -> f64 {
    rows.iter().map(Row::min_width).fold(0., f64::max)
}

impl Row {
    fn min_width(&self) -> f64 {
        match self {
            Self::Group { children, gap } => {
                children.iter().map(Self::min_width).sum::<f64>() + gaps(children.len(), *gap)
            }
            Self::Column { children, .. }
            | Self::Stack(children)
            | Self::Section { children, .. } => width_of(children),
            Self::Grid {
                columns,
                children,
                gap,
            } => {
                let n = (*columns).max(1).min(children.len());
                width_of(children) * n as f64 + gaps(n, *gap)
            }
            Self::Tabs { pages, .. } => pages
                .iter()
                .map(|(_, rows)| width_of(rows))
                .fold(pages.len() as f64 * 56., f64::max),
            Self::ScrollArea { children, .. } => width_of(children) + 10.,
            Self::Container {
                child,
                padding,
                width,
            } => {
                let min = child.min_width() + padding * 2.;
                if let Length::Fixed(w) = width {
                    w.max(min)
                } else {
                    min
                }
            }
            Self::Preview { .. } => 96.,
            Self::BlockStrip => 96.,
            Self::Number(_) => 108.,
            Self::Text { .. } => 64.,
            Self::Toggle { .. } => 72.,
            Self::Choice { .. } => 96.,
            Self::Button { .. } => 56.,
            Self::Divider | Self::Spacer(_) => 0.,
        }
    }
    fn length(&self) -> Length {
        match self {
            Self::Container { width, .. } => *width,
            _ => Length::Fill(1.),
        }
    }
    fn visit(self, callback: &mut impl FnMut(Row)) {
        callback(self);
        match self {
            Self::Container { child, .. } => child.visit(callback),
            Self::Group { children, .. }
            | Self::Column { children, .. }
            | Self::Grid { children, .. }
            | Self::Section { children, .. }
            | Self::ScrollArea { children, .. }
            | Self::Stack(children) => {
                for child in children {
                    child.visit(callback);
                }
            }
            Self::Tabs { pages, .. } => {
                for (_, children) in pages.iter() {
                    for child in *children {
                        child.visit(callback);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Allocate fixed and percentage tracks, then share free space by weight.
/// A minimum is reserved for every child before any preferred size is granted.
fn widths(rows: &[Row], width: f64, gap: f64) -> Vec<f64> {
    let available = (width - gaps(rows.len(), gap)).max(0.);
    let mut sizes: Vec<_> = rows.iter().map(Row::min_width).collect();
    let mut free = (available - sizes.iter().sum::<f64>()).max(0.);
    let mut fills = vec![];
    for (i, row) in rows.iter().enumerate() {
        match row.length() {
            Length::Percent(p) => {
                let grow = (available * p.clamp(0., 1.) - sizes[i]).clamp(0., free);
                sizes[i] += grow;
                free -= grow;
            }
            Length::Fixed(_) | Length::Auto => {}
            Length::Fill(weight) => fills.push((i, weight.max(0.01))),
        }
    }
    while !fills.is_empty() {
        let unit = (free + fills.iter().map(|(i, _)| sizes[*i]).sum::<f64>())
            / fills.iter().map(|(_, w)| w).sum::<f64>();
        let previous = fills.len();
        fills.retain(|(i, w)| unit * w >= sizes[*i]);
        if fills.len() == previous {
            for (i, w) in fills {
                sizes[i] = unit * w;
            }
            break;
        }
    }
    sizes
}

fn distribute(heights: &[Height], gap: f64, height: f64) -> Vec<f64> {
    let total = heights
        .iter()
        .copied()
        .fold(Height::fixed(gaps(heights.len(), gap)), Height::append);
    let flex = heights.iter().filter(|h| h.flexible).count().max(1) as f64;
    let room = height - total.natural;
    let shrink = (total.natural - total.min).max(f64::EPSILON);
    heights
        .iter()
        .map(|h| {
            if room < 0. {
                h.natural + room.max(-shrink) * (h.natural - h.min) / shrink
            } else if h.flexible {
                h.natural + room / flex
            } else {
                h.natural
            }
        })
        .collect()
}

struct Layout<'a> {
    id: NodeId,
    view: &'a View,
    cells: Vec<Cell>,
}

impl Layout<'_> {
    fn column(&self, rows: &[Row], gap: f64, w: f64) -> Height {
        rows.iter()
            .map(|r| self.measure(*r, w))
            .fold(Height::fixed(gaps(rows.len(), gap)), Height::append)
    }
    fn grid(
        &self,
        children: &[Row],
        columns: usize,
        gap: f64,
        w: f64,
    ) -> (usize, f64, Vec<Height>) {
        let n = columns.max(1).min(children.len().max(1));
        let cw = (w - gaps(n, gap)) / n as f64;
        let heights = children
            .chunks(n)
            .map(|band| {
                band.iter()
                    .map(|r| self.measure(*r, cw))
                    .fold(Height::default(), Height::tallest)
            })
            .collect();
        (n, cw, heights)
    }
    fn measure(&self, row: Row, w: f64) -> Height {
        match row {
            Row::Group { children, gap } => children
                .iter()
                .zip(widths(children, w, gap))
                .map(|(child, width)| self.measure(*child, width))
                .fold(Height::default(), Height::tallest),
            Row::Column { children, gap } => self.column(children, gap, w),
            Row::Container { child, padding, .. } => self
                .measure(*child, w - padding * 2.)
                .append(Height::fixed(padding * 2.)),
            Row::Grid {
                children,
                columns,
                gap,
            } => {
                let (_, _, heights) = self.grid(children, columns, gap, w);
                heights
                    .iter()
                    .copied()
                    .fold(Height::fixed(gaps(heights.len(), gap)), Height::append)
            }
            Row::Stack(children) => children
                .iter()
                .map(|r| self.measure(*r, w))
                .fold(Height::default(), Height::tallest),
            Row::Section { key, children, .. } => {
                if self.view.get(self.id, key) == 0 {
                    self.column(children, GAP, w)
                        .append(Height::fixed(32. + GAP))
                } else {
                    Height::fixed(32.)
                }
            }
            Row::Tabs { pages, .. } => pages
                .iter()
                .map(|(_, rows)| self.column(rows, GAP, w))
                .fold(Height::default(), Height::tallest)
                .append(Height::fixed(32. + GAP)),
            Row::ScrollArea { height, .. } => Height::fixed(height),
            Row::Preview { height, .. } => Height {
                min: height.min(72.),
                natural: height,
                flexible: true,
            },
            // `size_for` adds the block-strip height for composite nodes;
            // the strip absorbs exactly that room as the only flexible row.
            Row::BlockStrip => Height {
                min: 0.,
                natural: 0.,
                flexible: true,
            },
            Row::Text { lines, .. } if lines > 1 => Height::fixed(lines as f64 * 20. + 18.),
            Row::Number(n) => {
                Height::fixed((if w < 208. { 52. } else { 34. }) + if n.slider { 24. } else { 0. })
            }
            Row::Spacer(height) => Height {
                min: height,
                natural: height,
                flexible: true,
            },
            Row::Divider => Height::fixed(1.),
            _ => Height::fixed(34.),
        }
    }
    fn push(&mut self, row: Row, bounds: Rect, clip: Rect, range: usize) {
        if let Some(clip) = bounds.intersection(clip)
            && !clip.size.is_empty()
        {
            self.cells.push(Cell {
                row,
                bounds,
                clip,
                range,
            });
        }
    }
    fn place_column(&mut self, children: &[Row], gap: f64, r: Rect, clip: Rect) {
        let w = r.size.width.to_f64();
        let sizes: Vec<_> = children.iter().map(|row| self.measure(*row, w)).collect();
        let mut y = r.origin.y.to_f64();
        for (&row, height) in children
            .iter()
            .zip(distribute(&sizes, gap, r.size.height.to_f64()))
        {
            self.place(row, rect(r.origin.x.to_f64(), y, w, height), clip);
            y += height + gap;
        }
    }
    fn place(&mut self, row: Row, r: Rect, clip: Rect) {
        let Some(clip) = clip.intersection(r) else {
            return;
        };
        let x = r.origin.x.to_f64();
        let y = r.origin.y.to_f64();
        let w = r.size.width.to_f64();
        let h = r.size.height.to_f64();
        match row {
            Row::Group { children, gap } => {
                let mut left = x;
                for (child, width) in children.iter().zip(widths(children, w, gap)) {
                    self.place(*child, rect(left, y, width, h), clip);
                    left += width + gap;
                }
            }
            Row::Column { children, gap } => self.place_column(children, gap, r, clip),
            Row::Container { child, padding, .. } => self.place(
                *child,
                rect(x + padding, y + padding, w - 2. * padding, h - 2. * padding),
                clip,
            ),
            Row::Stack(children) => {
                for child in children {
                    self.place(*child, r, clip);
                }
            }
            Row::Grid {
                children,
                columns,
                gap,
            } => {
                let (n, cw, sizes) = self.grid(children, columns, gap, w);
                let mut top = y;
                for (band, height) in children.chunks(n).zip(distribute(&sizes, gap, h)) {
                    for (i, child) in band.iter().enumerate() {
                        self.place(
                            *child,
                            rect(x + (cw + gap) * i as f64, top, cw, height),
                            clip,
                        );
                    }
                    top += height + gap;
                }
            }
            Row::Section { key, children, .. } => {
                self.push(row, rect(x, y, w, 32.), clip, 0);
                if self.view.get(self.id, key) == 0 {
                    self.place_column(
                        children,
                        GAP,
                        rect(x, y + 32. + GAP, w, h - 32. - GAP),
                        clip,
                    );
                }
            }
            Row::Tabs { key, pages } => {
                self.push(row, rect(x, y, w, 32.), clip, 0);
                if let Some((_, rows)) = pages.get(self.view.get(self.id, key)) {
                    self.place_column(rows, GAP, rect(x, y + 32. + GAP, w, h - 32. - GAP), clip);
                }
            }
            Row::ScrollArea { key, children, .. } => {
                let height = self.column(children, GAP, w - 10.).natural;
                let range = (height - h).max(0.).ceil() as usize;
                let offset = self.view.get(self.id, key).min(range) as f64;
                self.push(row, r, clip, range);
                self.place_column(children, GAP, rect(x, y - offset, w - 10., height), clip);
            }
            Row::Spacer(_) => {}
            _ => {
                let metrics = self.measure(row, w);
                let actual = if metrics.flexible {
                    r
                } else {
                    rect(x, y, w, metrics.natural)
                };
                self.push(row, actual, clip, 0);
            }
        }
    }
}

impl Panel {
    pub(super) fn keys(&self) -> Vec<&'static str> {
        let mut keys = vec![];
        for row in self.rows {
            row.visit(&mut |r| keys.extend(r.key()));
        }
        keys
    }
    pub(crate) fn owns(&self, key: &str) -> bool {
        self.keys().contains(&key) || matches!(key, "asset_hash" | "mime")
    }
    fn measures(&self, width: f64) -> Height {
        Layout {
            id: NodeId::from_u128(0),
            view: &View::default(),
            cells: vec![],
        }
        .column(self.rows, GAP, width - 2. * PAD)
    }
    pub(super) fn minimum(&self) -> Size2D {
        let width = self.width.min(264.).max(width_of(self.rows) + PAD * 2.);
        Size2D::from_f64(width, HEADER + self.measures(width).min + PAD)
    }
    pub(crate) fn size(&self, folded: bool) -> Size2D {
        let width = self.width.max(width_of(self.rows) + 2. * PAD);
        let h = if folded {
            HEADER
        } else {
            HEADER + PAD + self.measures(width).natural
        };
        Size2D::from_f64(width, h)
    }
    pub(super) fn cells(&self, id: NodeId, size: Size2D, view: &View) -> Vec<Cell> {
        let mut layout = Layout {
            id,
            view,
            cells: vec![],
        };
        let body = rect(
            PAD,
            HEADER,
            size.width.to_f64() - 2. * PAD,
            size.height.to_f64() - HEADER - PAD,
        );
        layout.place_column(self.rows, GAP, body, body);
        layout.cells
    }
    pub(crate) fn visit_text(&self, node: &pg_model::Node, mut visit: impl FnMut(&str)) {
        if let Ok(data) = graphite_company_model::CompanyContent::read(node) {
            visit(data.title());
            match data {
                graphite_company_model::CompanyContent::Document(d) => {
                    visit(&graphite_company_model::render_markdown(&d.body).unwrap_or_default());
                }
                graphite_company_model::CompanyContent::Skill(skill) => {
                    visit(
                        &graphite_company_model::render_markdown(&skill.document.body)
                            .unwrap_or_default(),
                    );
                }
                _ => {}
            }
            return;
        }
        if graphite_notes::is_note(node.kind) {
            if let Some(text) =
                graphite_notes::searchable_text(node).filter(|text| !text.is_empty())
            {
                visit(&text);
            }
            return;
        }
        for row in self.rows {
            row.visit(&mut |row| {
                if let Row::Text { key, .. } = row
                    && let Some(text) = super::string(node, key)
                {
                    visit(text);
                }
            });
        }
    }

    pub(super) fn field(&self, key: &str) -> Option<Row> {
        let mut field = None;
        for row in self.rows {
            row.visit(&mut |r| {
                if r.key() == Some(key) {
                    field = Some(r)
                }
            });
        }
        field
    }
    #[cfg(test)]
    pub(super) fn rows(&self) -> impl Iterator<Item = (Row, Rect)> {
        self.fitted_rows(self.size(false))
    }
    #[cfg(test)]
    pub(super) fn fitted_rows(&self, size: Size2D) -> impl Iterator<Item = (Row, Rect)> {
        self.cells(NodeId::from_u128(0), size, &View::default())
            .into_iter()
            .map(|c| (c.row, c.bounds))
    }
    pub(super) fn fold(&self, width: f64) -> Rect {
        rect(width - 44., 5., 28., 28.)
    }
    #[cfg(test)]
    pub(super) fn options(
        &self,
        key: &str,
        size: Size2D,
    ) -> std::vec::IntoIter<(&'static str, Rect)> {
        self.menu(NodeId::from_u128(0), key, size, &View::default(), None)
    }
    pub(super) fn menu(
        &self,
        id: NodeId,
        key: &str,
        size: Size2D,
        view: &View,
        viewport: Option<Rect>,
    ) -> std::vec::IntoIter<(&'static str, Rect)> {
        let mut choices = vec![];
        for cell in self.cells(id, size, view) {
            if let Row::Choice { key: k, items, .. } = cell.row
                && k == key
                && !items.is_empty()
            {
                let r = cell.bounds;
                let mut width = r.size.width.to_f64();
                let mut x = r.origin.x.to_f64();
                let mut height = OPTION;
                let mut top = r.origin.y.to_f64() - items.len() as f64 * height - 3.;
                if let Some(area) = viewport {
                    let n = items.len() as f64;
                    width = width.min(area.size.width.to_f64());
                    x = x.clamp(
                        area.origin.x.to_f64(),
                        (area.max().x.to_f64() - width).max(area.origin.x.to_f64()),
                    );
                    height = height.min(area.size.height.to_f64() / n);
                    let y = area.origin.y.to_f64();
                    let end = area.max().y.to_f64() - n * height;
                    if top < y {
                        top = r.max().y.to_f64() + 3.;
                    }
                    top = top.clamp(y, end.max(y));
                }
                for (i, &text) in items.iter().enumerate() {
                    choices.push((text, rect(x, top + i as f64 * height, width, height)));
                }
            }
        }
        choices.into_iter()
    }
}
