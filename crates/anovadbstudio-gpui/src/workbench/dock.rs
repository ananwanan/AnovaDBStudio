//! Layout data is independent of sessions. Moving a pane never clones a view,
//! closes a document or hands its result handles to another connection.
use super::*;
use serde::{Deserialize, Serialize};

pub(super) mod view;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub(super) enum Pane {
    Explorer,
    Sql,
    Results,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DropAt {
    Left,
    Right,
    Top,
    Bottom,
    Merge,
    Before,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
enum Node {
    Group {
        tabs: Vec<Pane>,
        active: Pane,
    },
    Split {
        horizontal: bool,
        ratio: f32,
        children: Box<[Node; 2]>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Floating {
    pane: Pane,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Floating {
    fn adjust(mut self, delta: Point<Pixels>, resize: bool, (width, height): (f32, f32)) -> Self {
        if resize {
            self.width = (self.width + f32::from(delta.x)).min(width - self.x);
            self.height = (self.height + f32::from(delta.y)).min(height - self.y);
        } else {
            self.x += f32::from(delta.x);
            self.y += f32::from(delta.y);
        }
        self.fit(width, height)
    }

    fn fit(self, width: f32, height: f32) -> Self {
        let w = self.width.max(300.).min(width);
        let h = self.height.max(220.).min(height);
        Self {
            x: self.x.clamp(0., width - w),
            y: self.y.clamp(0., height - h),
            width: w,
            height: h,
            ..self
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Layout {
    root: Node,
    // A floating pane keeps its place in the tree for quick reattachment.
    floating: Option<Floating>,
}

// Isolate unknown layout versions and malformed groups from other preferences.
pub(super) fn restore<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Layout>, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    Ok(serde_json::from_value::<Layout>(value)
        .ok()
        .filter(|layout| layout.root.valid()))
}

impl Node {
    fn description(&self) -> String {
        match self {
            Self::Group { tabs, active } => tabs
                .iter()
                .map(|pane| {
                    let title = match pane {
                        Pane::Explorer => "对象",
                        Pane::Sql => "查询",
                        Pane::Results => "结果",
                    };
                    if tabs.len() > 1 && pane == active {
                        format!("{title}（当前）")
                    } else {
                        title.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join(" / "),
            Self::Split {
                horizontal,
                ratio,
                children,
            } => {
                let (start, end) = if *horizontal {
                    ("左", "右")
                } else {
                    ("上", "下")
                };
                let percent = (ratio * 100.).round() as usize;
                format!(
                    "{start} {percent}%「{}」，{end} {}%「{}」",
                    children[0].description(),
                    100 - percent,
                    children[1].description()
                )
            }
        }
    }

    fn single(pane: Pane) -> Self {
        Self::Group {
            tabs: vec![pane],
            active: pane,
        }
    }

    fn split(horizontal: bool, ratio: f32, children: [Self; 2]) -> Self {
        Self::Split {
            horizontal,
            ratio: ratio.clamp(0.08, 0.92),
            children: Box::new(children),
        }
    }

    fn valid(&self) -> bool {
        fn collect(node: &Node, seen: &mut Vec<Pane>) -> bool {
            match node {
                Node::Group { tabs, active } => {
                    tabs.contains(active)
                        && tabs.iter().all(|pane| {
                            if seen.contains(pane) {
                                return false;
                            }
                            seen.push(*pane);
                            true
                        })
                }
                Node::Split {
                    ratio, children, ..
                } => (0.08..=0.92).contains(ratio) && children.iter().all(|n| collect(n, seen)),
            }
        }
        let mut seen = Vec::new();
        collect(self, &mut seen) && seen.len() == 3
    }

    fn includes(&self, pane: Pane) -> bool {
        match self {
            Self::Group { tabs, .. } => tabs.contains(&pane),
            Self::Split { children, .. } => children.iter().any(|child| child.includes(pane)),
        }
    }

    fn group_mut(&mut self, pane: Pane) -> Option<&mut Node> {
        match self {
            Self::Group { .. } => self.includes(pane).then_some(self),
            Self::Split { children, .. } => children.iter_mut().find_map(|n| n.group_mut(pane)),
        }
    }

    fn reveal(&mut self, pane: Pane) -> bool {
        if let Some(Self::Group { active, .. }) = self.group_mut(pane)
            && *active != pane
        {
            *active = pane;
            true
        } else {
            false
        }
    }

    // Collapse empty groups immediately. Hidden panes are only removed from
    // a temporary rendering tree, so the stored ratios survive hide/restore.
    fn without(self, pane: Pane) -> Option<Self> {
        match self {
            Self::Group {
                mut tabs,
                mut active,
            } => {
                tabs.retain(|&p| p != pane);
                if active == pane {
                    active = *tabs.first()?;
                }
                Some(Self::Group { tabs, active })
            }
            Self::Split {
                horizontal,
                ratio,
                children,
            } => {
                let [a, b] = *children;
                match (a.without(pane), b.without(pane)) {
                    (Some(a), Some(b)) => Some(Self::split(horizontal, ratio, [a, b])),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    fn place(&mut self, pane: Pane, target: Pane, at: DropAt) {
        if pane == target {
            return;
        }
        let Some(mut next) = self.clone().without(pane) else {
            return;
        };
        let Some(group) = next.group_mut(target) else {
            return;
        };
        match at {
            DropAt::Before | DropAt::Merge => {
                let Self::Group { tabs, active } = group else {
                    return;
                };
                let index = tabs.iter().position(|&p| p == target).unwrap_or(tabs.len());
                tabs.insert(
                    if at == DropAt::Before {
                        index
                    } else {
                        tabs.len()
                    },
                    pane,
                );
                *active = pane;
            }
            _ => {
                let horizontal = matches!(at, DropAt::Left | DropAt::Right);
                let mut children = [Self::single(pane), group.clone()];
                if matches!(at, DropAt::Right | DropAt::Bottom) {
                    children.swap(0, 1);
                }
                *group = Self::split(horizontal, 0.5, children);
            }
        }
        *self = next;
    }

    // Two panes in opposite branches identify one divider even when
    // rendering a pruned tree with the sidebar hidden or a pane floating.
    fn divider(&mut self, a: Pane, b: Pane) -> Option<(&mut bool, &mut f32)> {
        let Self::Split {
            horizontal,
            ratio,
            children,
        } = self
        else {
            return None;
        };
        let left = children[0].includes(a);
        if left != children[0].includes(b) {
            return Some((horizontal, ratio));
        }
        children[usize::from(!left)].divider(a, b)
    }

    fn resize(&mut self, a: Pane, b: Pane, fraction: f32) {
        if let Some((_, ratio)) = self.divider(a, b) {
            *ratio = fraction.clamp(0.08, 0.92);
        }
    }

    fn first(&self) -> Pane {
        match self {
            Self::Group { active, .. } => *active,
            Self::Split { children, .. } => children[0].first(),
        }
    }
}

impl Preferences {
    // Import only the projected, complete three-pane tree. Never attempt to
    // restore an external window or accept a partial/duplicated set of panes.
    pub(super) fn import_layout(&mut self, mut layout: Layout) -> Outcome<Option<String>> {
        if layout.floating.is_some() || !layout.root.valid() {
            return Err("导出的工作区布局不完整或包含无效面板。".into());
        }
        if self.show_sidebar && self.dock.as_ref() == Some(&layout) {
            return Ok(None);
        }
        self.split = layout
            .root
            .divider(Pane::Sql, Pane::Results)
            .is_some_and(|(horizontal, _)| *horizontal);
        self.show_sidebar = true;
        let preview = layout.root.description();
        self.dock = Some(layout);
        Ok(Some(preview))
    }

    pub(super) fn init_dock(&mut self, window: &Window) {
        if self.dock.is_some() {
            return;
        }
        let (width, height) = view::workspace_size(window);
        let ratio = if self.split {
            self.side_width / (width - self.sidebar).max(1.)
        } else {
            self.editor / height
        };
        let work = Node::split(
            self.split,
            ratio,
            [Node::single(Pane::Sql), Node::single(Pane::Results)],
        );
        self.dock = Some(Layout {
            root: Node::split(
                true,
                self.sidebar / width,
                [Node::single(Pane::Explorer), work],
            ),
            floating: None,
        });
    }

    pub(super) fn reveal(&mut self, pane: Pane) -> bool {
        if pane == Pane::Explorer {
            self.show_sidebar = true;
        }
        self.dock.as_mut().is_some_and(|layout| {
            layout.floating.is_none_or(|f| f.pane != pane) && layout.root.reveal(pane)
        })
    }
}

impl Workbench {
    pub(super) fn toggle_split(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.maximize = false;
        if let Some(layout) = &mut self.prefs.dock {
            if layout.floating.is_some_and(|f| f.pane != Pane::Explorer) {
                layout.floating = None;
            }
            if let Some((horizontal, ratio)) = layout.root.divider(Pane::Sql, Pane::Results) {
                *horizontal = !*horizontal;
                *ratio = 0.5;
                self.prefs.split = *horizontal;
            } else {
                layout.root.place(Pane::Results, Pane::Sql, DropAt::Bottom);
                self.prefs.split = false;
            }
        }
        self.focus_pane(Pane::Sql, win, cx);
    }

    pub(super) fn reset_layout(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let prefs = &mut self.prefs;
        prefs.dock = None;
        prefs.split = false;
        prefs.show_sidebar = true;
        prefs.sidebar = 264.;
        prefs.editor = 280.;
        prefs.side_width = 490.;
        prefs.init_dock(win);
        self.maximize = false;
        self.focus_pane(Pane::Sql, win, cx);
    }

    pub(super) fn focus_pane(&mut self, pane: Pane, win: &mut Window, cx: &mut Context<Self>) {
        self.prefs.reveal(pane);
        self.focus.focus(win);
        match pane {
            Pane::Sql => {
                if let Some(ws) = self.active() {
                    ws.editor().input.update(cx, |i, cx| i.focus(win, cx));
                }
            }
            Pane::Results => self.focus_grid(win, cx),
            Pane::Explorer => self.search.update(cx, |i, cx| i.focus(win, cx)),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{DropAt::*, Floating, Layout, Node, Pane::*, Preferences};

    fn initial() -> Node {
        Node::split(
            true,
            0.25,
            [
                Node::single(Explorer),
                Node::split(false, 0.4, [Node::single(Sql), Node::single(Results)]),
            ],
        )
    }

    #[test]
    fn merge_reorder_and_split_preserve_an_exact_partition() {
        let mut tree = initial();
        tree.place(Explorer, Sql, Merge);
        tree.place(Results, Sql, Merge);
        tree.place(Results, Sql, Before);
        assert_eq!(
            tree,
            Node::Group {
                tabs: vec![Results, Sql, Explorer],
                active: Results
            }
        );
        for (side, horizontal, first) in [
            (Left, true, true),
            (Right, true, false),
            (Top, false, true),
            (Bottom, false, false),
        ] {
            let mut next = tree.clone();
            next.place(Sql, Explorer, side);
            assert!(next.valid());
            let Node::Split {
                horizontal: orientation,
                children,
                ..
            } = &next
            else {
                panic!()
            };
            assert_eq!(*orientation, horizontal);
            assert_eq!(children[usize::from(!first)], Node::single(Sql));
            let original = next.clone();
            next.place(Sql, Sql, Top);
            assert_eq!(next, original);
            assert!(next.reveal(Explorer));
            assert!(!next.reveal(Explorer));
        }
    }

    #[test]
    fn layout_round_trips_without_sessions_and_retains_hidden_dividers() {
        let mut tree = initial();
        tree.resize(Sql, Results, 0.63);
        assert_eq!(*tree.divider(Sql, Results).unwrap().1, 0.63);
        assert_eq!(*tree.divider(Explorer, Sql).unwrap().1, 0.25);
        let floating = Floating {
            pane: Results,
            x: 1200.,
            y: 620.,
            width: 940.,
            height: 780.,
        };
        let layout = Layout {
            root: tree,
            floating: Some(floating),
        };
        let prefs = Preferences {
            dock: Some(layout.clone()),
            show_sidebar: false,
            ..Default::default()
        };
        let data = serde_json::to_string(&prefs).unwrap();
        let restored: Preferences = serde_json::from_str(&data).unwrap();
        assert!(!restored.show_sidebar);
        assert_eq!(restored.dock, Some(layout));
        let f = floating.fit(880., 476.);
        assert_eq!((f.x, f.y, f.width, f.height), (0., 0., 880., 476.));
    }

    #[test]
    fn invalid_layout_is_isolated_from_other_preferences() {
        let bad = [
            serde_json::json!({"root": {"unknown": true}}),
            serde_json::json!({"root": {"Group": {"tabs": [], "active": "Sql"}}}),
            serde_json::json!({"root": {"Group": {"tabs": ["Explorer", "Sql", "Sql"], "active": "Sql"}}}),
            serde_json::json!({"root": {"Group": {"tabs": ["Explorer", "Results"], "active": "Sql"}}}),
            serde_json::json!({"root": {"Group": {"tabs": ["Explorer", "Sql", "Results"], "active": "Results", "sql": "hidden"}}}),
            serde_json::json!({"root": {"Split": {"horizontal": true, "ratio": 0.001, "children": [Node::single(Explorer), {"Group": {"tabs": ["Sql", "Results"], "active": "Sql"}}]}}}),
        ];
        for dock in bad {
            let prefs: Preferences =
                serde_json::from_value(serde_json::json!({"dark": false, "dock": dock})).unwrap();
            assert!(prefs.dock.is_none());
            assert!(!prefs.dark);
        }
        let old: Preferences = serde_json::from_str(r#"{"sidebar":317,"split":true}"#).unwrap();
        assert!(old.dock.is_none() && old.show_sidebar && old.split);
        assert_eq!(old.sidebar, 317.);
    }
}
