//! Sway's window list, from `get_tree` on its IPC socket (`$SWAYSOCK`, the i3 protocol: `i3-ipc`, the length, the
//! message type, both in native byte order, then JSON).

use super::hyprland_ipc::Window;
use serde_json::Value;
use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_millis(100);
/// More than any tree.
const REPLY_LIMIT: u32 = 8 * 1024 * 1024;
const MAGIC: &[u8; 6] = b"i3-ipc";
const GET_TREE: u32 = 4;

/// The windows on screen, topmost first. `None` when Sway does not answer.
pub(crate) fn windows() -> Option<Vec<Window>> {
    let mut stream = UnixStream::connect(std::env::var_os("SWAYSOCK")?).ok()?;
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    parse_tree(&request(&mut stream, GET_TREE)?)
}

fn request(stream: &mut UnixStream, kind: u32) -> Option<Vec<u8>> {
    let message = [&MAGIC[..], &0u32.to_ne_bytes(), &kind.to_ne_bytes()].concat();
    stream.write_all(&message).ok()?;
    let mut header = [0; 14];
    stream.read_exact(&mut header).ok()?;
    let length = u32::from_ne_bytes(header[6..10].try_into().ok()?);
    if &header[..6] != MAGIC || header[10..14] != kind.to_ne_bytes() || length > REPLY_LIMIT {
        return None;
    }
    let mut reply = vec![0; length as usize];
    stream.read_exact(&mut reply).ok()?;
    Some(reply)
}

/// An output's name and logical rectangle.
struct Output {
    name: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Visible windows by layer, as Sway draws them.
#[derive(Default)]
struct Layers {
    fullscreen: Vec<Window>,
    /// Bottom first, as in `floating_nodes`.
    floating: Vec<Window>,
    tiled: Vec<Window>,
}

fn parse_tree(tree: &[u8]) -> Option<Vec<Window>> {
    // A window title cut inside a character must not lose the whole list.
    let tree: Value = serde_json::from_str(&String::from_utf8_lossy(tree)).ok()?;
    let mut layers = Layers::default();
    for node in tree["nodes"].as_array()? {
        // `__i3` holds the scratchpad; what is on it is not on screen.
        if node["type"].as_str() != Some("output") || node["name"].as_str() == Some("__i3") {
            continue;
        }
        let rect = &node["rect"];
        let output = Output {
            name: node["name"].as_str()?.to_owned(),
            x: rect["x"].as_f64()?,
            y: rect["y"].as_f64()?,
            width: rect["width"].as_f64()?,
            height: rect["height"].as_f64()?,
        };
        walk(node, &output, false, 1, &mut layers);
    }
    let Layers { mut fullscreen, mut floating, tiled } = layers;
    floating.reverse();
    fullscreen.append(&mut floating);
    fullscreen.extend(tiled);
    Some(fullscreen)
}

/// `bars` is how many title bars this node has above it: all of its siblings' in a stacked container.
fn walk(node: &Value, output: &Output, floating: bool, bars: usize, layers: &mut Layers) {
    // Only views have a process. `visible` is false on other workspaces, behind tabs and under a fullscreen window.
    if node["pid"].is_u64()
        && node["visible"].as_bool() == Some(true)
        && let Some(window) = window(node, output, bars)
    {
        if node["fullscreen_mode"].as_i64().unwrap_or(0) != 0 {
            layers.fullscreen.push(window);
        } else if floating {
            layers.floating.push(window);
        } else {
            layers.tiled.push(window);
        }
    }
    let tiled = node["nodes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let bars = if node["layout"].as_str() == Some("stacked") { tiled.len() } else { 1 };
    for child in tiled {
        walk(child, output, floating, bars, layers);
    }
    for child in node["floating_nodes"].as_array().into_iter().flatten() {
        walk(child, output, true, 1, layers);
    }
}

/// The view with its title bar, which Sway leaves out of `rect`, cut to its output.
fn window(node: &Value, output: &Output, bars: usize) -> Option<Window> {
    let rect = &node["rect"];
    let title_bars = node["deco_rect"]["height"].as_f64().unwrap_or(0.0) * bars as f64;
    let (x, y) = (rect["x"].as_f64()? - output.x, rect["y"].as_f64()? - output.y);
    let (right, bottom) = ((x + rect["width"].as_f64()?).min(output.width), (y + rect["height"].as_f64()?).min(output.height));
    let (left, top) = (x.max(0.0), (y - title_bars).max(0.0));
    if right <= left || bottom <= top {
        return None;
    }
    Some(Window {
        title: node["name"].as_str().unwrap_or_default().to_owned(),
        // Native windows have an `app_id`, X11 ones a class.
        class: node["app_id"].as_str().or_else(|| node["window_properties"]["class"].as_str()).unwrap_or_default().to_owned(),
        pid: node["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).unwrap_or(0),
        handle: node["id"].as_u64().unwrap_or(0),
        monitor: output.name.clone(),
        rect: (left, top, right - left, bottom - top),
        monitor_size: (output.width, output.height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `get_tree` reply cut to the fields read here: two outputs, a tiled and two floating windows, one window on a
    /// hidden workspace and one on the scratchpad.
    const TREE: &str = r#"{"type":"root","nodes":[
      {"type":"output","name":"__i3","rect":{"x":0,"y":0,"width":3072,"height":1728},"nodes":[
        {"type":"workspace","name":"__i3_scratch","nodes":[],"floating_nodes":[
          {"type":"floating_con","id":9,"pid":90,"visible":false,"name":"scratch","rect":{"x":0,"y":0,"width":10,"height":10},"nodes":[],"floating_nodes":[]}]}]},
      {"type":"output","name":"eDP-1","rect":{"x":0,"y":0,"width":3072,"height":1728},"nodes":[
        {"type":"workspace","name":"1","layout":"splith","nodes":[
          {"type":"con","id":4,"pid":40,"visible":true,"name":"foot","app_id":"foot","fullscreen_mode":0,
           "rect":{"x":0,"y":30,"width":1536,"height":1698},"deco_rect":{"x":0,"y":0,"width":1536,"height":30},"nodes":[],"floating_nodes":[]}],
         "floating_nodes":[
          {"type":"floating_con","id":5,"pid":50,"visible":true,"name":"below","app_id":null,"window_properties":{"class":"XTerm"},
           "rect":{"x":100,"y":130,"width":400,"height":300},"deco_rect":{"x":100,"y":100,"width":400,"height":30},"nodes":[],"floating_nodes":[]},
          {"type":"floating_con","id":6,"pid":60,"visible":true,"name":"above","app_id":"imv",
           "rect":{"x":3000,"y":200,"width":200,"height":100},"deco_rect":{"height":0},"nodes":[],"floating_nodes":[]}]},
        {"type":"workspace","name":"2","nodes":[
          {"type":"con","id":7,"pid":70,"visible":false,"name":"elsewhere","rect":{"x":0,"y":0,"width":10,"height":10},"nodes":[],"floating_nodes":[]}],"floating_nodes":[]}]},
      {"type":"output","name":"DP-1","rect":{"x":3072,"y":0,"width":1920,"height":1080},"nodes":[
        {"type":"workspace","name":"3","layout":"stacked","floating_nodes":[],"nodes":[
          {"type":"con","id":8,"pid":80,"visible":true,"name":"stacked","app_id":"a",
           "rect":{"x":3072,"y":60,"width":1920,"height":1020},"deco_rect":{"height":30},"nodes":[],"floating_nodes":[]},
          {"type":"con","id":10,"pid":100,"visible":false,"name":"behind","rect":{"x":3072,"y":60,"width":1920,"height":1020},"nodes":[],"floating_nodes":[]}]}]}
    ]}"#;

    #[test]
    fn lists_visible_windows_topmost_first_with_title_bars() {
        let windows = parse_tree(TREE.as_bytes()).unwrap();
        assert_eq!(windows.iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), ["above", "below", "foot", "stacked"]);
        assert_eq!(windows[0].rect, (3000.0, 200.0, 72.0, 100.0));
        assert_eq!((windows[1].class.as_str(), windows[1].rect), ("XTerm", (100.0, 100.0, 400.0, 330.0)));
        assert_eq!((windows[2].pid, windows[2].handle, windows[2].rect), (40, 4, (0.0, 0.0, 1536.0, 1728.0)));
        assert_eq!((windows[3].monitor.as_str(), windows[3].rect, windows[3].monitor_size), ("DP-1", (0.0, 0.0, 1920.0, 1080.0), (1920.0, 1080.0)));
    }

    #[test]
    fn a_fullscreen_window_is_on_top() {
        let tree = TREE.replace(r#""app_id":"foot","fullscreen_mode":0"#, r#""app_id":"foot","fullscreen_mode":1"#);
        assert_eq!(parse_tree(tree.as_bytes()).unwrap()[0].title, "foot");
        assert_eq!(parse_tree(b"not json"), None);
        assert_eq!(parse_tree(b"{}"), None);
    }

    #[test]
    fn frames_the_request_and_refuses_a_wrong_reply() {
        let (mut ours, mut sway) = UnixStream::pair().unwrap();
        let reply = [&MAGIC[..], &2u32.to_ne_bytes(), &GET_TREE.to_ne_bytes(), b"{}"].concat();
        sway.write_all(&reply).unwrap();
        assert_eq!(request(&mut ours, GET_TREE), Some(b"{}".to_vec()));
        let mut sent = [0; 14];
        sway.read_exact(&mut sent).unwrap();
        assert_eq!(&sent[..6], MAGIC);
        sway.write_all(b"not-i3--------").unwrap();
        assert_eq!(request(&mut ours, GET_TREE), None);
    }
}
