use rwg::{Document, dom::NodeId, events::EventKind};
use std::{cell::RefCell, rc::Rc};

struct Projects {
    rows: Vec<NodeId>,
    yards: Vec<NodeId>,
    scope: usize,
    selected: usize,
    input: NodeId,
    list: NodeId,
}

impl Projects {
    fn select(&mut self, d: &mut Document, n: usize) {
        d.set_attribute(self.rows[self.selected - 1], "aria-pressed", "false");
        self.selected = n;
        d.set_attribute(self.rows[n - 1], "aria-pressed", "true");
        d.set_text(d.query("#name").unwrap(), &format!("project-{n:03}"));
        d.set_text(
            d.query("#yard").unwrap(),
            &format!("yard-{:02}", n.div_ceil(10)),
        );
    }

    fn filter(&self, d: &mut Document) {
        let q = d
            .dom()
            .get_attribute(self.input, "value")
            .unwrap_or_default()
            .to_owned();
        for (i, &row) in self.rows.iter().enumerate() {
            if (self.scope == 0 || self.scope == i / 10 + 1)
                && format!("project-{:03}", i + 1).contains(&q)
            {
                d.remove_attribute(row, "hidden");
            } else {
                d.set_attribute(row, "hidden", "");
            }
        }
        d.scroll_to(self.list, 0., 0., false);
    }

    fn yard(&mut self, d: &mut Document, n: usize) {
        d.set_attribute(self.yards[self.scope], "aria-pressed", "false");
        self.scope = n;
        d.set_attribute(self.yards[n], "aria-pressed", "true");
        let label = if n == 0 {
            "All projects".to_owned()
        } else {
            self.select(d, n * 10 - 9);
            format!("yard-{n:02}")
        };
        d.set_text(d.query("#scope").unwrap(), &label);
        self.filter(d);
    }
}

pub fn bind(d: &mut Document) {
    let input = d.query("#filter").unwrap();
    let projects = Rc::new(RefCell::new(Projects {
        rows: d.query_all("#projects button"),
        yards: d.query_all("#yards button"),
        scope: 0,
        selected: 1,
        input,
        list: d.query("#projects").unwrap(),
    }));
    for (i, &row) in projects.borrow().rows.iter().enumerate() {
        let projects = projects.clone();
        d.on(row, EventKind::Click, move |ctx, _| {
            let projects = projects.clone();
            ctx.post(move |d| projects.borrow_mut().select(d, i + 1));
        });
    }
    for (i, &yard) in projects.borrow().yards.iter().enumerate() {
        let projects = projects.clone();
        d.on(yard, EventKind::Click, move |ctx, _| {
            let projects = projects.clone();
            ctx.post(move |d| projects.borrow_mut().yard(d, i));
        });
    }
    d.on(input, EventKind::Input, move |ctx, _| {
        let projects = projects.clone();
        ctx.post(move |d| projects.borrow().filter(d));
    });
    let count = d.query("#count").unwrap();
    let mut revision = 0u64;
    d.on(
        d.query("#refresh").unwrap(),
        EventKind::Click,
        move |ctx, _| {
            revision += 1;
            ctx.post(move |d| d.set_text(count, &revision.to_string()));
        },
    );
    d.on_window(EventKind::KeyDown, move |ctx, event| {
        if event.key().is_some_and(|k| {
            (k.mods.ctrl || k.mods.meta) && !k.mods.alt && k.shortcut('f')
        }) {
            event.prevent_default();
            ctx.post(move |d| {
                d.set_focus(Some(input), true);
                d.invoke(input, "select", &[]).unwrap().unwrap();
            });
        }
    });
}
