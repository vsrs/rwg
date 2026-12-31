//! Rebase large logical extents into bounded physical scroll coordinates. Only
//! gaps are compressed; materialized rows keep their measured CSS heights.

use super::*;
use rwg_value::names::ident;

fn scrollport(d: &DocInner, body: NodeId) -> NodeId {
    d.dom
        .ancestors(body)
        .find(|n| {
            d.styles
                .get(n)
                .is_some_and(|s| s.overflow_y.is_scroll_frame())
        })
        .unwrap_or(d.root)
}

impl DocInner {
    pub(crate) fn defer_table_thumb(&self, port: NodeId) -> bool {
        self.tables.values().any(|s| {
            s.virtual_body && s.heights.count > PAGE_ROWS && scrollport(self, s.body) == port
        })
    }
}

pub(super) fn viewport(d: &DocInner, body: NodeId) -> (NodeId, rwg_geom::Rect) {
    let scroll = scrollport(d, body);
    let mut port = if scroll == d.root {
        d.page_port()
    } else {
        d.viewport_rect_of(scroll).unwrap_or_default()
    };
    if let Some(table) = std::iter::once(body)
        .chain(d.dom.ancestors(body))
        .find(|&n| {
            d.dom
                .node(n)
                .as_element()
                .is_some_and(|e| e.name == ident::TABLE)
        })
    {
        // The layout pass already indexed every sticky box. A source may
        // unmount a row between polls, before that list is rebuilt.
        let mut headers: Vec<_> = d
            .sticky_nodes
            .iter()
            .copied()
            .filter(|&n| {
                if d.dom.get(n).is_none() {
                    return false;
                }
                let own = d.dom.ancestors(n).find(|&a| {
                    d.dom
                        .node(a)
                        .as_element()
                        .is_some_and(|e| e.name == ident::TABLE)
                }) == Some(table);
                own && (control::header(d, table, n)
                    || d.dom
                        .node(n)
                        .as_element()
                        .is_some_and(|e| e.name == ident::THEAD))
                    && d.styles
                        .get(&n)
                        .is_some_and(|s| s.position == rwg_css::properties::Position::Sticky)
            })
            .filter_map(|n| d.viewport_rect_of(n))
            .collect();
        headers.sort_by(|a, b| a.y.total_cmp(&b.y));
        for header in headers {
            if header.y <= port.y + 1.0 && header.bottom() > port.y {
                let bottom = port.bottom();
                port.y = header.bottom().min(bottom);
                port.h = (bottom - port.y).max(0.0);
            }
        }
    }
    (scroll, port)
}

pub(super) fn reveal_delta(
    rect: rwg_geom::Rect,
    port: rwg_geom::Rect,
    restore: bool,
    offset: f64,
) -> f32 {
    if restore {
        return rect.y - port.y + offset as f32;
    }
    if rect.h > port.h && rect.y < port.y && rect.bottom() > port.bottom() {
        return 0.0;
    }
    if rect.y < port.y || rect.h > port.h {
        rect.y - port.y
    } else if rect.bottom() > port.bottom() {
        rect.bottom() - port.bottom()
    } else {
        0.0
    }
}

#[test]
fn viewport_uses_only_live_sticky_headers_of_this_table() {
    let mut doc = Document::new();
    doc.set_viewport(rwg_geom::Size::new(480., 300.));
    doc.load_html(
        "<style>body{margin:0}thead{position:sticky;top:0}
         div{height:100px;overflow:auto}#other{position:absolute;top:0}</style>
         <div id=port><table><thead id=head><tr><th>Title</th></tr></thead>
         <tbody id=rows><tr><td>Cell</td></tr></tbody></table></div>
         <table id=other><thead><tr><th style='height:80px'>Other</th></tr></thead></table>",
    );
    doc.pump(&mut crate::CrudeText);
    let rows = doc.query("#rows").unwrap();
    let head = doc.query("#head").unwrap();
    let port = doc.viewport_rect_of(doc.query("#port").unwrap()).unwrap();
    let title = doc.viewport_rect_of(head).unwrap();
    assert!(title.h > 0.);
    assert_eq!(viewport(&doc.inner.borrow(), rows).1.y, title.bottom());
    // The second poll can run before layout has rebuilt sticky_nodes.
    doc.remove(head);
    assert_eq!(viewport(&doc.inner.borrow(), rows).1, port);
}

impl State {
    pub(super) fn source_anchor(&self, d: &DocInner) -> Option<(RowId, f64)> {
        if !self.locatable {
            return None;
        }
        let body = d.viewport_rect_of(self.body)?;
        let (_, port) = viewport(d, self.body);
        if body.y >= port.y {
            return None;
        }
        self.blocks.values().find_map(|b| {
            b.data.iter().zip(&b.nodes).find_map(|(record, &row)| {
                let rect = d.viewport_rect_of(row)?;
                (rect.y <= port.y && rect.bottom() > port.y)
                    .then_some((record.id, (port.y - rect.y) as f64))
            })
        })
    }
    pub(super) fn physical_gap_prefix(&self, position: u64) -> f64 {
        let mut logical = 0;
        let mut total = 0.0;
        for (&start, block) in self.mounted() {
            if position <= start {
                break;
            }
            total += self.gap_height(logical, start);
            logical = (start + block.data.len() as u64).min(position);
            if logical == position {
                return total;
            }
        }
        total + self.gap_height(logical, position)
    }
    pub(super) fn physical_prefix(&self, position: u64) -> f64 {
        let mut logical = 0;
        let mut physical = 0.0;
        for (&start, block) in self.mounted() {
            if position <= start {
                break;
            }
            physical += self.gap_height(logical, start);
            let end = (start + block.data.len() as u64).min(position);
            physical += self.heights.prefix(end) - self.heights.prefix(start);
            logical = end;
            if position == end {
                return physical;
            }
        }
        physical + self.gap_height(logical, position)
    }
    pub(super) fn physical_seek(&self, offset: f64) -> u64 {
        let mut logical = 0;
        let mut physical = 0.0;
        for (&start, block) in self.mounted() {
            let gap = self.gap_height(logical, start);
            if offset < physical + gap {
                return self
                    .heights
                    .gap_seek(self.heights.gap_prefix(logical) + (offset - physical));
            }
            physical += gap;
            let end = start + block.data.len() as u64;
            let height = self.heights.prefix(end) - self.heights.prefix(start);
            if offset < physical + height {
                return self
                    .heights
                    .seek(self.heights.prefix(start) + offset - physical);
            }
            physical += height;
            logical = end;
        }
        self.heights
            .gap_seek(self.heights.gap_prefix(logical) + (offset - physical))
    }
    pub(super) fn at_body_end(&self, body: rwg_geom::Rect, port: rwg_geom::Rect) -> bool {
        self.navigation.is_none()
            && self.end.or(self.info.row_count).is_some()
            && body.y < port.y
            && (body.bottom() - port.bottom()).abs() <= 1.0
    }

    pub(super) fn capture_anchor(&mut self, d: &DocInner) {
        if self.pending_anchor.is_some()
            || !self.virtual_body
            || self.heights.count == 0
            || self.navigation.is_some()
        {
            return;
        }
        let Some(body) = d.viewport_rect_of(self.body) else {
            return;
        };
        let (_, port) = viewport(d, self.body);
        if body.y >= port.y {
            return;
        }
        // The end boundary, unlike the first visible record, is invariant
        // when the compressed tail expands into full-height rows.
        if self.at_body_end(body, port) {
            self.pending_anchor = Some((self.heights.count, (port.y - body.bottom()) as f64));
            return;
        }
        if let Some(anchor) = self.blocks.iter().find_map(|(&start, b)| {
            b.nodes.iter().enumerate().find_map(|(offset, &row)| {
                let rect = d.viewport_rect_of(row)?;
                (rect.y <= port.y && rect.bottom() > port.y)
                    .then_some((start + offset as u64, (port.y - rect.y) as f64))
            })
        }) {
            self.pending_anchor = Some(anchor);
            return;
        }
        let top = (port.y - body.y).max(0.0) as f64;
        let position = self.physical_seek(top);
        self.pending_anchor = Some((position, top - self.physical_prefix(position)));
    }
    pub(super) fn gap_height(&self, start: u64, end: u64) -> f64 {
        (self.heights.gap_prefix(end) - self.heights.gap_prefix(start)).max(0.0)
    }
}
