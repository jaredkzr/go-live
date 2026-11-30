//! Readings in the GNOME top bar. Each reading is its own StatusNotifierItem:
//! an icon plus a text label (XAyatanaLabel), which Ubuntu's AppIndicator
//! extension shows as a separate top-bar button, spaced like the others.
//! Open dashboard comes first in each menu, since a single click on an item
//! opens its menu (a double click calls Activate, which opens the dashboard
//! directly); there are no other lines unless something is wrong.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use zbus::blocking::Connection;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, StructureBuilder, Value};

use crate::metric::Metric;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ICON_SIZE: i32 = 32;
/// The top bar places items in the order they finish loading, so register
/// them one at a time.
const REGISTER_GAP: Duration = Duration::from_millis(250);

type Pixmap = (i32, i32, Vec<u8>);

/// What the items' menus can do.
#[derive(Clone)]
pub struct Actions {
    /// Open the dashboard, with the XDG activation token for the click, if any.
    pub open: Arc<dyn Fn(Option<String>) + Send + Sync>,
    pub quit: Arc<dyn Fn() + Send + Sync>,
}

/// The token the top bar provides just before a click, shared by an item
/// and its menu.
type Token = Arc<Mutex<Option<String>>>;

/// What an item shows beside its label.
#[derive(Clone, Debug, PartialEq)]
pub enum Glyph {
    /// A status dot in a band colour, or grey.
    Dot(Option<[u8; 3]>),
    /// An outlined dot: a reading with no health ranges.
    Ring,
    Thermometer,
    Droplet,
    /// A named icon from the theme, recoloured like the system's own.
    Themed(String),
}

struct Item {
    id: String,
    label: String,
    glyph: Glyph,
    menu: OwnedObjectPath,
    token: Token,
    actions: Actions,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> String {
        "ApplicationStatus".into()
    }

    #[zbus(property)]
    fn id(&self) -> String {
        self.id.clone()
    }

    #[zbus(property)]
    fn title(&self) -> String {
        "Go Live".into()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "Active".into()
    }

    #[zbus(property)]
    fn icon_name(&self) -> String {
        match &self.glyph {
            Glyph::Themed(name) => name.clone(),
            _ => String::new(),
        }
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        let light = [0xEE, 0xEE, 0xEE];
        let grey = [0x9A, 0x8C, 0x82];
        let c = ICON_SIZE as f32 / 2.0;
        match &self.glyph {
            Glyph::Dot(color) => draw(color.unwrap_or(grey), |x, y| circle(x, y, c, c, 9.0)),
            Glyph::Ring => draw(light, |x, y| circle(x, y, c, c, 9.0) && !circle(x, y, c, c, 6.5)),
            // A stem with a bulb.
            Glyph::Thermometer => draw(light, |x, y| {
                circle(x, y, c, 22.0, 6.5) || (x - c).abs() <= 3.5 && (5.0..=22.0).contains(&y) || circle(x, y, c, 5.0, 3.5)
            }),
            // A circle with a point on top: the sides are tangents from the tip.
            Glyph::Droplet => draw(light, |x, y| {
                let (cy, r, tip) = (20.0, 9.0, 3.0);
                let tangent_y = cy - r * r / (cy - tip);
                let half_width = (y - tip) * r / ((cy - tip).powi(2) - r * r).sqrt();
                circle(x, y, c, cy, r) || (tip..=tangent_y).contains(&y) && (x - c).abs() <= half_width
            }),
            Glyph::Themed(_) => Vec::new(),
        }
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'_> {
        self.menu.as_ref()
    }

    #[zbus(property, name = "XAyatanaLabel")]
    fn x_ayatana_label(&self) -> String {
        self.label.clone()
    }

    #[zbus(property, name = "XAyatanaLabelGuide")]
    fn x_ayatana_label_guide(&self) -> String {
        self.label.clone()
    }

    fn provide_xdg_activation_token(&self, token: String) {
        *self.token.lock().unwrap() = Some(token);
    }

    /// A double click: a single one opens the menu.
    fn activate(&self, _x: i32, _y: i32) {
        (self.actions.open)(self.token.lock().unwrap().take());
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: String) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal, name = "XAyatanaNewLabel")]
    async fn x_ayatana_new_label(emitter: &SignalEmitter<'_>, label: &str, guide: &str) -> zbus::Result<()>;
}

const OPEN: i32 = 101;
const QUIT: i32 = 102;
const SEPARATOR: i32 = 100;
const SEPARATOR_2: i32 = 103;

/// An item's popup menu: Open, any lines of text (a problem), then Quit. Served as com.canonical.dbusmenu, which the top bar renders.
struct Menu {
    lines: Vec<String>,
    revision: u32,
    token: Token,
    actions: Actions,
}

/// A menu node as dbusmenu sends it: id, properties, child nodes (each a
/// variant holding another node).
type Node = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

fn value(v: Value<'_>) -> OwnedValue {
    v.try_into().expect("menu properties hold no file descriptors")
}

impl Menu {
    fn ids(&self) -> Vec<i32> {
        let lines = (1..=self.lines.len() as i32).chain((!self.lines.is_empty()).then_some(SEPARATOR_2));
        [OPEN, SEPARATOR].into_iter().chain(lines).chain([QUIT]).collect()
    }

    fn props(&self, id: i32) -> Option<HashMap<String, OwnedValue>> {
        let (key, v) = match id {
            0 => ("children-display", "submenu".to_owned()),
            SEPARATOR | SEPARATOR_2 => ("type", "separator".to_owned()),
            OPEN => ("label", "Open dashboard".to_owned()),
            QUIT => ("label", "Quit top bar".to_owned()),
            i => ("label", self.lines.get(usize::try_from(i - 1).ok()?)?.clone()),
        };
        Some(HashMap::from([(key.to_owned(), value(Value::from(v)))]))
    }

    fn node(&self, id: i32, children: Vec<OwnedValue>) -> OwnedValue {
        let s = StructureBuilder::new()
            .add_field(id)
            .add_field(self.props(id).unwrap_or_default())
            .add_field(children)
            .build()
            .expect("three fields");
        value(Value::from(s))
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> String {
        "ltr".into()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        "normal".into()
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    /// The menu is one level deep: the root holds every item.
    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, Node) {
        let children = if parent_id == 0 { self.ids().into_iter().map(|id| self.node(id, Vec::new())).collect() } else { Vec::new() };
        (self.revision, (parent_id, self.props(parent_id).unwrap_or_default(), children))
    }

    fn get_group_properties(&self, ids: Vec<i32>, _property_names: Vec<String>) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        ids.into_iter().filter_map(|id| Some((id, self.props(id)?))).collect()
    }

    fn get_property(&self, id: i32, name: String) -> OwnedValue {
        self.props(id).and_then(|mut p| p.remove(&name)).unwrap_or_else(|| value(Value::from("")))
    }

    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        match id {
            OPEN => (self.actions.open)(self.token.lock().unwrap().take()),
            QUIT => (self.actions.quit)(),
            _ => {}
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event_id, data, timestamp) in events {
            self.event(id, event_id, data, timestamp);
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(emitter: &SignalEmitter<'_>, revision: u32, parent: i32) -> zbus::Result<()>;
}

/// The items exist while this lives; dropping it closes the connection and
/// the top bar removes them.
pub struct TopBar {
    conn: Connection,
    metrics: Vec<Metric>,
    shown: Vec<Option<(String, Glyph)>>,
}

fn path(m: Metric) -> String {
    format!("/StatusNotifierItem/{}", m.key())
}

fn menu_path(m: Metric) -> String {
    format!("{}/Menu", path(m))
}

impl TopBar {
    /// One item per metric, left to right.
    pub fn new(metrics: &[Metric], actions: Actions) -> Result<TopBar, String> {
        let conn = Connection::session().map_err(|e| format!("Can't reach the session bus: {e}"))?;
        let has_watcher: bool = conn
            .call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "NameHasOwner", &(WATCHER,))
            .and_then(|m| m.body().deserialize())
            .unwrap_or(false);
        if !has_watcher {
            return Err("The top bar has no indicator support (is the AppIndicator extension on?)".into());
        }
        for &m in metrics {
            let token = Token::default();
            let item = Item {
                id: format!("golive-{}", m.key()),
                label: "—".into(),
                glyph: Glyph::Dot(None),
                menu: OwnedObjectPath::try_from(menu_path(m)).map_err(|e| e.to_string())?,
                token: token.clone(),
                actions: actions.clone(),
            };
            let menu = Menu { lines: Vec::new(), revision: 1, token, actions: actions.clone() };
            let server = conn.object_server();
            server.at(path(m), item).map_err(|e| e.to_string())?;
            server.at(menu_path(m), menu).map_err(|e| e.to_string())?;
        }
        // Each new item goes in at the same slot, pushing earlier ones right,
        // so register the last first.
        let (register_conn, paths): (Connection, Vec<String>) = (conn.clone(), metrics.iter().rev().map(|&m| path(m)).collect());
        thread::spawn(move || {
            for p in paths {
                if let Err(e) = register_conn.call_method(Some(WATCHER), "/StatusNotifierWatcher", Some(WATCHER), "RegisterStatusNotifierItem", &(p.as_str(),)) {
                    eprintln!("Couldn't add {p} to the top bar: {e}");
                }
                thread::sleep(REGISTER_GAP);
            }
        });
        Ok(TopBar { conn, metrics: metrics.to_vec(), shown: vec![None; metrics.len()] })
    }

    /// Updates one item and the lines of its menu; a metric without an item is ignored.
    pub fn set(&mut self, m: Metric, label: &str, glyph: Glyph, lines: Vec<String>) {
        let Some(i) = self.metrics.iter().position(|x| *x == m) else { return };
        let old = self.shown[i].take();
        let server = self.conn.object_server();
        let Ok(iface) = server.interface::<_, Item>(path(m)) else { return };
        let emitter = iface.signal_emitter();
        if old.as_ref().is_none_or(|(_, g)| *g != glyph) {
            iface.get_mut().glyph = glyph.clone();
            let _ = zbus::block_on(Item::new_icon(emitter));
        }
        if old.as_ref().is_none_or(|(l, _)| l != label) {
            iface.get_mut().label = label.to_owned();
            let _ = zbus::block_on(Item::x_ayatana_new_label(emitter, label, label));
        }
        self.shown[i] = Some((label.to_owned(), glyph));

        let Ok(menu) = server.interface::<_, Menu>(menu_path(m)) else { return };
        if menu.get().lines != lines {
            let revision = {
                let mut menu = menu.get_mut();
                menu.lines = lines;
                menu.revision += 1;
                menu.revision
            };
            let _ = zbus::block_on(Menu::layout_updated(menu.signal_emitter(), revision, 0));
        }
    }
}

fn circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> bool {
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

/// Rasterizes a shape with 4×4 supersampling, as ARGB32 in network byte order.
fn draw(rgb: [u8; 3], inside: impl Fn(f32, f32) -> bool) -> Vec<Pixmap> {
    const SS: usize = 4;
    let mut data = Vec::with_capacity((ICON_SIZE * ICON_SIZE * 4) as usize);
    for py in 0..ICON_SIZE {
        for px in 0..ICON_SIZE {
            let mut hits = 0;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = px as f32 + (sx as f32 + 0.5) / SS as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    hits += inside(x, y) as usize;
                }
            }
            let alpha = (hits * 255 / (SS * SS)) as u8;
            data.extend_from_slice(&[alpha, rgb[0], rgb[1], rgb[2]]);
        }
    }
    vec![(ICON_SIZE, ICON_SIZE, data)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The glyphs as ASCII art, for eyeballing with `cargo test -- --nocapture`.
    #[test]
    fn glyphs_are_drawn() {
        for glyph in [Glyph::Dot(None), Glyph::Ring, Glyph::Thermometer, Glyph::Droplet] {
            let actions = Actions { open: Arc::new(|_| {}), quit: Arc::new(|| {}) };
            let menu = OwnedObjectPath::try_from("/m").unwrap();
            let item = Item { id: String::new(), label: String::new(), glyph, menu, token: Token::default(), actions };
            let (w, _, data) = &item.icon_pixmap()[0];
            let art: String = data
                .chunks(4)
                .enumerate()
                .map(|(i, px)| format!("{}{}", if px[0] > 127 { '#' } else { '.' }, if (i as i32 + 1) % w == 0 { "\n" } else { "" }))
                .collect();
            println!("{art}");
            assert!(data.chunks(4).any(|px| px[0] == 255));
        }
    }
}
