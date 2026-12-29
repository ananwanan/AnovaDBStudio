use super::{catalog::name, files};
use anovadbstudio_core::{SchemaObjectKind as Kind, SchemaSnapshot};
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    fmt::Write as _,
};

pub(super) const WIDTH: f32 = 252.;
pub(super) const HEADER: f32 = 34.;
pub(super) const ROW: f32 = 23.;
pub(super) const MAX_POSITION: f32 = 262144.;
const FIELDS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Link {
    pub from: (usize, usize),
    pub to: (usize, usize),
}

impl Link {
    pub fn add(self, schema: &SchemaSnapshot, links: &mut Vec<Self>) -> Result<(), String> {
        for (table, column) in [self.from, self.to] {
            if !schema
                .objects
                .get(table)
                .is_some_and(|o| o.kind == Kind::Table && column < o.columns.len())
            {
                return Err("请选择有效的源列和目标列".into());
            }
        }
        if self.from == self.to {
            return Err("请选择不同的列".into());
        }
        if links.len() >= 256 {
            return Err("最多 256 条逻辑关系".into());
        }
        if links.contains(&self) {
            return Err("这条逻辑关系已存在".into());
        }
        links.push(self);
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Card {
    pub index: usize,
    pub key: String,
    pub x: f32,
    pub y: f32,
    pub title: String,
    pub fields: Vec<String>,
}

impl Card {
    pub fn height(&self) -> f32 {
        HEADER + 10. + self.fields.len() as f32 * ROW
    }
}

#[derive(Default, Clone)]
pub(super) struct Diagram {
    pub cards: Vec<Card>,
    pub foreign_count: usize,
    pub manual_count: usize,
    pub links: BTreeSet<(usize, usize, bool)>,
}

impl Diagram {
    /// Stable component order keeps related tables close. Zoom, search and
    /// selection never rebuild the graph or discard adjusted positions.
    pub fn new(schema: &SchemaSnapshot, namespace: Option<&str>, manual: &[Link]) -> Self {
        let tables: Vec<_> = schema
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind == Kind::Table && namespace.is_none_or(|ns| ns == o.namespace))
            .collect();
        let lookup: HashMap<_, _> = tables
            .iter()
            .map(|(i, o)| ((&o.namespace, &o.name), *i))
            .collect();
        let mut relations = BTreeSet::new();
        let mut adjacent: HashMap<usize, BTreeSet<usize>> = HashMap::new();
        let mut foreign_count = 0;
        for &(i, o) in &tables {
            for fk in &o.foreign_keys {
                if let Some(&to) = lookup.get(&(&fk.target_namespace, &fk.target_table)) {
                    relations.insert((i, to, false));
                    foreign_count += 1;
                }
            }
        }
        for &(a, b, _) in &relations {
            adjacent.entry(a).or_default().insert(b);
            adjacent.entry(b).or_default().insert(a);
        }
        let mut seen = HashSet::new();
        let mut order = Vec::with_capacity(tables.len());
        for &(start, _) in &tables {
            if !seen.insert(start) {
                continue;
            }
            let mut queue = VecDeque::from([start]);
            while let Some(i) = queue.pop_front() {
                order.push(i);
                for &j in adjacent.get(&i).into_iter().flatten() {
                    if seen.insert(j) {
                        queue.push_back(j);
                    }
                }
            }
        }
        let cols = (tables.len() as f32).sqrt().ceil().max(1.) as usize;
        let mut top = vec![24.; cols];
        let mut visible = HashMap::new();
        let mut cards = Vec::with_capacity(order.len());
        for index in order {
            let item = &schema.objects[index];
            let col = cards.len() % cols;
            let foreign: HashSet<_> = item
                .foreign_keys
                .iter()
                .flat_map(|fk| fk.source_columns.iter())
                .collect();
            let mut fields: Vec<_> = item
                .columns
                .iter()
                .take(FIELDS)
                .map(|f| {
                    let tag = if f.primary_key_position.is_some() {
                        "PK"
                    } else if foreign.contains(&f.name) {
                        "FK"
                    } else {
                        " · "
                    };
                    format!("{tag}   {}   {}", f.name, f.type_name)
                })
                .collect();
            if item.columns.len() > FIELDS {
                fields.push(format!("…  还有 {} 列", item.columns.len() - FIELDS));
            }
            let card = Card {
                index,
                key: files::identity(&item.namespace, &item.name),
                x: 24. + 330. * col as f32,
                y: top[col],
                title: name(item),
                fields,
            };
            top[col] += card.height() + 38.;
            visible.insert(index, cards.len());
            cards.push(card);
        }
        let mut manual_count = 0;
        for link in manual {
            if visible.contains_key(&link.from.0) && visible.contains_key(&link.to.0) {
                relations.insert((link.from.0, link.to.0, true));
                manual_count += 1;
            }
        }
        let links = relations
            .iter()
            .map(|&(a, b, m)| (visible[&a], visible[&b], m))
            .collect();
        Self {
            cards,
            links,
            foreign_count,
            manual_count,
        }
    }

    pub fn extent(&self) -> (f32, f32) {
        self.cards.iter().fold((0f32, 0f32), |(w, h), c| {
            (w.max(c.x + WIDTH + 44.), h.max(c.y + c.height() + 26.))
        })
    }

    pub fn arrows(&self) -> impl Iterator<Item = (bool, [(f32, f32); 7])> + '_ {
        self.links.iter().map(|&(a, b, manual)| {
            let (from, to) = (&self.cards[a], &self.cards[b]);
            let off = if manual { 9. } else { 0. };
            let y1 = from.y + 10. + off;
            let y2 = to.y + 22. + off;
            let (x1, x2, mid, dir) = if from.x + WIDTH < to.x {
                (from.x + WIDTH, to.x, (from.x + WIDTH + to.x) / 2. + off, 1.)
            } else if to.x + WIDTH < from.x {
                (
                    from.x,
                    to.x + WIDTH,
                    (from.x + WIDTH + to.x) / 2. + off,
                    -1.,
                )
            } else {
                (
                    from.x + WIDTH,
                    to.x + WIDTH,
                    from.x.max(to.x) + WIDTH + 22. + off,
                    -1.,
                )
            };
            (
                manual,
                [
                    (x1, y1),
                    (mid, y1),
                    (mid, y2),
                    (x2, y2),
                    (x2 - dir * 6., y2 - 4.),
                    (x2, y2),
                    (x2 - dir * 6., y2 + 4.),
                ],
            )
        })
    }

    pub fn svg(&self) -> Result<String, String> {
        let (w, h) = self.extent();
        let mut svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" font-family="sans-serif" font-size="13"><rect width="100%" height="100%" fill="#f4f7fa"/>"##
        );
        for (manual, points) in self.arrows() {
            if manual {
                svg.push_str(r##"<polyline fill="none" stroke="#b26508" stroke-width="2" stroke-dasharray="6 4" points=""##);
            } else {
                svg.push_str(
                    r##"<polyline fill="none" stroke="#0e7490" stroke-width="2" points=""##,
                );
            }
            for (x, y) in points {
                let _ = write!(svg, "{x},{y} ");
            }
            svg.push_str("\"/>");
            if svg.len() > files::MAX_SVG_BYTES {
                return Err("图表超过 8 MiB，请选择单一模式".into());
            }
        }
        for (i, card) in self.cards.iter().enumerate() {
            let (x, y, height) = (card.x, card.y, card.height());
            let fill = if i == 0 { "#045d68" } else { "#273957" };
            let _ = write!(
                svg,
                r##"<svg x="{x}" y="{y}" width="{WIDTH}" height="{height}" overflow="hidden"><rect width="100%" height="100%" fill="white" stroke="#ccd7e2"/><rect fill="{fill}" width="{WIDTH}" height="{HEADER}"/><text x="12" y="22" fill="white">{}</text>"##,
                escape(&card.title)
            );
            for (row, field) in card.fields.iter().enumerate() {
                let baseline = HEADER + 20. + ROW * row as f32;
                let _ = write!(
                    svg,
                    r##"<text x="12" y="{baseline}" fill="#21334c">{}</text>"##,
                    escape(field)
                );
            }
            svg.push_str("</svg>");
            if svg.len() > files::MAX_SVG_BYTES {
                return Err("图表超过 8 MiB，请选择单一模式".into());
            }
        }
        svg.push_str("</svg>");
        Ok(svg)
    }
}

fn escape(value: &str) -> String {
    let mut escaped = String::new();
    for c in value.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => escaped.push(' '),
            _ => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use anovadbstudio_core::{ForeignKey, SchemaObject};

    #[test]
    fn logical_links_validate_endpoints_render_dashed_and_export_png() {
        use anovadbstudio_core::SchemaColumn;
        let schema = SchemaSnapshot {
            namespaces: vec!["a".into(), "b".into()],
            objects: ["a", "b"]
                .into_iter()
                .map(|ns| SchemaObject {
                    name: "订单".into(),
                    namespace: ns.into(),
                    kind: Kind::Table,
                    parent: None,
                    definition: None,
                    columns: vec![SchemaColumn {
                        name: "id".into(),
                        type_name: "INTEGER".into(),
                        nullable: false,
                        default_sql: None,
                        primary_key_position: Some(1),
                    }],
                    foreign_keys: vec![],
                    attributes: Default::default(),
                })
                .collect(),
        };
        let mut links = vec![];
        let link = Link {
            from: (0, 0),
            to: (1, 0),
        };
        link.add(&schema, &mut links).unwrap();
        assert!(link.add(&schema, &mut links).is_err());
        assert!(
            Link {
                from: (1, 0),
                to: (1, 0)
            }
            .add(&schema, &mut links)
            .is_err()
        );
        assert!(
            Link {
                from: (0, 1),
                to: (1, 0)
            }
            .add(&schema, &mut links)
            .is_err()
        );
        let mut graph = Diagram::new(&schema, None, &links);
        assert_eq!((graph.manual_count, graph.foreign_count), (1, 0));
        assert!(graph.svg().unwrap().contains("stroke-dasharray"));
        assert_eq!(Diagram::new(&schema, Some("a"), &links).manual_count, 0);
        let bytes = files::png(&graph).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let canvas = resvg::tiny_skia::Pixmap::decode_png(&bytes).unwrap();
        assert!(canvas.width() > 600 && canvas.height() > 100);
        assert!(
            canvas
                .pixels()
                .iter()
                .any(|p| p.red() < 100 && p.green() < 140 && p.blue() > 80)
        );
        let saved = graph.layout();
        graph.cards[0].x = MAX_POSITION;
        assert!(files::png(&graph).is_err());
        assert_eq!(graph.apply_layout(&saved), 2);
        assert_eq!(graph.layout(), saved);
    }

    #[test]
    fn diagram_keeps_schema_identity_escapes_markup_and_never_overwrites() {
        let table = |ns: &str| SchemaObject {
            namespace: ns.into(),
            kind: Kind::Table,
            name: "t".into(),
            columns: vec![],
            parent: None,
            definition: None,
            foreign_keys: vec![],
            attributes: Default::default(),
        };
        let mut child = table("main");
        child.name = "</text><script>&\"'\0".into();
        child.foreign_keys.push(ForeignKey {
            name: "fk".into(),
            target_namespace: "b".into(),
            target_table: "t".into(),
            source_columns: vec![],
            target_columns: vec![],
        });
        let schema = SchemaSnapshot {
            namespaces: vec![],
            objects: vec![child, table("a"), table("b")],
        };
        let diagram = Diagram::new(&schema, None, &[]);
        assert_eq!(diagram.cards[1].title, "b.t");
        assert_eq!(diagram.arrows().count(), 1);
        let svg = diagram.svg().unwrap();
        assert!(!svg.contains("<script>") && !svg.contains('\0'));
        assert!(svg.contains("&lt;script&gt;&amp;&quot;&apos;"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("diagram.svg");
        files::save(&path, "svg", svg.as_bytes()).unwrap();
        assert!(files::save(&path, "svg", b"changed").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), svg);
    }
}
