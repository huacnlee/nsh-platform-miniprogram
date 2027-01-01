//! The batches the engine commits, as the operations the Mini Program's
//! runtime applies (`runtime/nsh-mp.js`): one JSON array per commit, each
//! operation an array led by its code. Everything here is plain Rust over
//! NSH's mount items, so it is tested on the host.
//!
//! | Op | Fields | Meaning |
//! |---|---|---|
//! | `c` | id, kind | create a view (`view`, `text`, `scroll`, `image`, `canvas`, `stack`, `screen`, `modal`) |
//! | `i` | parent, child, before | insert `child` below sibling `before` (`null`: on top) |
//! | `r` | id | detach a view, keeping it |
//! | `d` | id | destroy a view |
//! | `f` | id, x, y, width, height | the frame, in the parent (px) |
//! | `s` | id, css, tint?, border? | the view's decoration as inline CSS, with optional border overlay CSS at index 4 (trailing absent parts omitted) |
//! | `t` | id, text | the lines of a text: `{ font, color, lineHeight, x, y, lines: [[text, x, y]] }` |
//! | `e` | id, events | the events it reports ([`events`]: bits) |
//! | `sc` | id, horizontal | a scroll view's axis |
//! | `ss` | id, width, height | a scroll view's content size |
//! | `im` | id, src, mode | an image's source (`null`: none) and WeChat `mode` |
//! | `vd` | id, video | a video's `{ src, poster, autoplay, paused, loop, muted, rate, controls, fit }` |
//! | `cv` | id, ops | what a canvas draws ([`crate::canvas`]) |
//! | `scr` | id, config | a screen's `{ title, header, preventBack }`: each screen pushed over a stack's first is a page of the Mini Program |
//!
//! Items this platform does not show yet are left out (`MountItem`'s other
//! kinds: the README's "Status").

use std::fmt::Write as _;

use nsh_core::{
    BorderStyle, Color, EventKind, MountBatch, MountItem, NativeProps, ResizeMode, ViewKind,
    ViewStyle,
};
use serde_json::{Value, json};

use crate::text::Layout;

/// The bits of op `e`.
pub mod events {
    /// `onPress`.
    pub const PRESS: u32 = 1;
    /// `onPressIn` / `onPressOut`.
    pub const PRESS_IN_OUT: u32 = 2;
    /// `onLongPress`.
    pub const LONG_PRESS: u32 = 4;
}

/// A batch's operations, `[]` when it has none for this platform.
pub fn batch(batch: &MountBatch) -> Value {
    Value::Array(batch.items.iter().filter_map(item).collect())
}

/// One item's operation, if this platform shows it.
// Keep out-of-line so `Sink::submit` and `batch` share one dispatch body in wasm32.
#[inline(never)]
pub fn item(item: &MountItem) -> Option<Value> {
    Some(match item {
        MountItem::Create { id, kind } => json!(["c", id, kind_name(*kind)]),
        MountItem::Insert {
            parent,
            child,
            before,
        } => json!(["i", parent, child, before]),
        MountItem::Remove { id } => json!(["r", id]),
        MountItem::Delete { id } => json!(["d", id]),
        MountItem::Frame { id, frame } => json!([
            "f",
            id,
            round(frame.origin.x.0),
            round(frame.origin.y.0),
            round(frame.size.width.0),
            round(frame.size.height.0)
        ]),
        MountItem::ViewStyle { id, style } => {
            let mut op = vec![Value::from("s"), Value::from(*id), Value::from(css(style))];
            if let Some(border) = border_css(style) {
                op.push(Value::Null);
                op.push(Value::from(border));
            }
            Value::Array(op)
        }
        MountItem::Text {
            id,
            layout,
            content,
            ..
        } => {
            let layout = layout.downcast::<Layout>()?;
            let runs: Vec<Value> = layout
                .lines
                .iter()
                .flat_map(|l| &l.runs)
                .filter(|r| !r.text.is_empty())
                .map(|r| json!([r.text, round(r.x), round(r.y), round(r.height), r.style]))
                .collect();
            let styles: Vec<&str> = layout.styles.iter().map(|s| s.css.as_str()).collect();
            json!(["t", id, {
                "x": round(content.origin.x.0),
                "y": round(content.origin.y.0),
                "styles": styles,
                "runs": runs,
            }])
        }
        MountItem::Events { id, events } => {
            let mut bits = 0;
            if events.contains(EventKind::Press) {
                bits |= events::PRESS;
            }
            if events.contains(EventKind::PressDown) || events.contains(EventKind::PressUp) {
                bits |= events::PRESS_IN_OUT;
            }
            if events.contains(EventKind::LongPress) {
                bits |= events::LONG_PRESS;
            }
            json!(["e", id, bits])
        }
        MountItem::ScrollConfig { id, horizontal, .. } => json!(["sc", id, horizontal]),
        MountItem::ScrollContent { id, size } => {
            json!(["ss", id, round(size.width.0), round(size.height.0)])
        }
        MountItem::Image {
            id,
            source,
            resize_mode,
            ..
        } => {
            let mode = match resize_mode {
                ResizeMode::Cover => "aspectFill",
                ResizeMode::Contain | ResizeMode::ScaleDown => "aspectFit",
                ResizeMode::Stretch => "scaleToFill",
                ResizeMode::Center => "center",
            };
            json!(["im", id, source.as_ref().map(|s| image_src(&s.uri)), mode])
        }
        MountItem::NativeProps {
            id,
            props: NativeProps::Video(video),
        } => {
            let fit = match video.resize_mode {
                ResizeMode::Cover => "cover",
                ResizeMode::Stretch => "fill",
                _ => "contain",
            };
            json!(["vd", id, {
                "src": video.source.as_deref().map(image_src),
                "poster": video.poster.as_deref().map(image_src),
                "autoplay": !video.paused,
                "paused": video.paused,
                "loop": video.repeat,
                "muted": video.muted,
                "rate": round(video.rate),
                "controls": video.controls,
                "fit": fit,
            }])
        }
        MountItem::ScreenConfig { id, config } => json!(["scr", id, {
            "title": config.title.as_deref(),
            "header": config.header_view,
            "preventBack": config.prevent_back,
        }]),
        MountItem::Canvas { id, drawing } => {
            json!([
                "cv",
                id,
                serde_json::from_str::<Value>(&crate::canvas::encode(drawing)).ok()?
            ])
        }
        MountItem::TrackStates { id, states } => json!(["ts", id, states]),
        MountItem::Input { id, config } => json!(["in", id, input(config)]),
        MountItem::InputValue { id, text, count } => json!(["iv", id, text, count]),
        MountItem::InputContent { id, content } => json!([
            "ic",
            id,
            round(content.origin.x.0),
            round(content.origin.y.0),
            round(content.size.width.0),
            round(content.size.height.0)
        ]),
        MountItem::Command {
            id,
            command: nsh_core::Command::Focus,
        } => json!(["fo", id, true]),
        MountItem::Command {
            id,
            command: nsh_core::Command::Blur,
        } => json!(["fo", id, false]),
        MountItem::ScrollBy { id, dx, dy } => json!(["sb", id, round(dx.0), round(dy.0)]),
        MountItem::Command {
            id,
            command: nsh_core::Command::ScrollTo { x, y, animated },
        } => json!(["st", id, round(x.0), round(y.0), animated]),
        _ => return None,
    })
}

/// An input's configuration as the `<input>` / `<textarea>` components
/// take it.
fn input(config: &nsh_core::InputConfig) -> Value {
    use nsh_core::{KeyboardType as K, ReturnKeyType as R, TextAlign};
    let style = &config.style;
    let name = style.font_family.as_ref().map(|f| f.name());
    let font = crate::text::font_css(
        style.font_size.0,
        style.font_weight,
        style.italic,
        name.as_deref(),
    );
    let mut css = format!("{font}color:{};", color(style.color));
    if let Some(c) = config.caret_color {
        let _ = write!(css, "caret-color:{};", color(c));
    }
    match config.align {
        TextAlign::Center => css.push_str("text-align:center;"),
        TextAlign::Right => css.push_str("text-align:right;"),
        _ => {}
    }
    let kind = match config.keyboard {
        K::Number => "number",
        K::Decimal | K::Numeric => "digit",
        _ => "text",
    };
    let confirm = match config.return_key {
        R::Done | R::Default => "done",
        R::Go => "go",
        R::Next => "next",
        R::Search => "search",
        R::Send => "send",
    };
    let placeholder_color = config
        .placeholder_color
        .map(|c| format!("color:{};", color(c)));
    json!({
        "css": css,
        "ph": config.placeholder,
        "phs": placeholder_color.unwrap_or_default(),
        "pw": config.secure,
        "type": kind,
        "ml": config.multiline,
        "max": config.max_length.map_or(-1, i64::from),
        "off": !config.editable,
        "confirm": confirm,
        "hold": !config.blur_on_submit,
        "auto": config.auto_focus,
    })
}

/// The kind a view is shown as.
fn kind_name(kind: ViewKind) -> &'static str {
    match kind {
        ViewKind::Text => "text",
        ViewKind::Scroll => "scroll",
        ViewKind::Image => "image",
        ViewKind::Canvas => "canvas",
        ViewKind::Stack => "stack",
        ViewKind::Screen => "screen",
        ViewKind::Modal => "modal",
        ViewKind::Input => "input",
        ViewKind::Video => "video",
        _ => "view",
    }
}

/// An image URI as the `<image>` component loads it: an app's own file
/// (`asset:/x.png`) from the package's `assets/`, a URL as it is.
fn image_src(uri: &str) -> String {
    match uri.strip_prefix("asset:/") {
        Some(path) => format!("/assets/{}", path.trim_start_matches('/')),
        None => uri.to_owned(),
    }
}

/// `v` to a hundredth: the render layer's pixels need no more.
fn round(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

/// A color as CSS (`rgba(…)`).
pub fn color(c: Color) -> String {
    let [r, g, b, a] = c.0.to_be_bytes();
    if a == 255 {
        format!("rgb({r},{g},{b})")
    } else {
        format!("rgba({r},{g},{b},{})", round(f32::from(a) / 255.0))
    }
}

/// A view's decoration as inline CSS: background, corners, opacity,
/// clipping, hiding.
///
/// Borders are encoded separately by [`border_css`] so they draw on an
/// overlay over children rather than shifting the padding-box origin.
pub fn css(style: &ViewStyle) -> String {
    let mut out = String::new();
    if style.background_color.0 & 0xff != 0 {
        let _ = write!(out, "background-color:{};", color(style.background_color));
    }
    let corners = style.corner_radius;
    let radius = |r: Option<nsh_core::Points>| round(r.unwrap_or(style.border_radius).0);
    let radii = [
        radius(corners.top_left),
        radius(corners.top_right),
        radius(corners.bottom_right),
        radius(corners.bottom_left),
    ];
    if radii.iter().any(|r| *r > 0.0) {
        if radii.iter().all(|r| *r == radii[0]) {
            let _ = write!(out, "border-radius:{}px;", radii[0]);
        } else {
            let _ = write!(
                out,
                "border-radius:{}px {}px {}px {}px;",
                radii[0], radii[1], radii[2], radii[3]
            );
        }
    }
    if style.opacity < 1.0 {
        let _ = write!(out, "opacity:{};", round(style.opacity));
    }
    if style.overflow_hidden {
        out.push_str("overflow:hidden;");
    }
    if style.hidden {
        out.push_str("visibility:hidden;");
    }
    crate::effects::write(&mut out, style);
    out
}

/// A view's border overlay as inline CSS, or `None` when no side has a border.
pub fn border_css(style: &ViewStyle) -> Option<String> {
    let borders = &style.borders;
    let kind = match borders.style {
        BorderStyle::Solid => "solid",
        BorderStyle::Dashed => "dashed",
        BorderStyle::Dotted => "dotted",
    };
    let widths = borders.widths;
    let mut out = String::new();
    for (side, width, c) in [
        ("top", widths.top, borders.colors[0]),
        ("right", widths.right, borders.colors[1]),
        ("bottom", widths.bottom, borders.colors[2]),
        ("left", widths.left, borders.colors[3]),
    ] {
        if width.0 > 0.0 {
            let _ = write!(
                out,
                "border-{side}:{}px {kind} {};",
                round(width.0),
                color(c)
            );
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        Points,
        geometry::{Bounds, point, size},
    };

    use super::*;

    #[test]
    fn structure_and_frames() {
        let items = [
            MountItem::Create {
                id: 2,
                kind: ViewKind::View,
            },
            MountItem::Insert {
                parent: 0,
                child: 2,
                before: None,
            },
            MountItem::Frame {
                id: 2,
                frame: Bounds::new(
                    point(Points(1.0), Points(2.5)),
                    size(Points(100.0), Points(1.0 / 3.0)),
                ),
            },
        ];
        let ops: Vec<_> = items.iter().filter_map(item).collect();
        assert_eq!(
            Value::Array(ops),
            json!([
                ["c", 2, "view"],
                ["i", 0, 2, null],
                ["f", 2, 1.0, 2.5, 100.0, 0.33]
            ])
        );
    }

    #[test]
    fn decoration_as_css() {
        let style = ViewStyle {
            background_color: Color(0xff000080),
            border_radius: Points(8.0),
            opacity: 0.5,
            overflow_hidden: true,
            ..ViewStyle::default()
        };
        assert_eq!(
            css(&style),
            "background-color:rgba(255,0,0,0.5);border-radius:8px;opacity:0.5;overflow:hidden;"
        );
        assert_eq!(css(&ViewStyle::default()), "");
    }

    #[test]
    fn image_sources() {
        assert_eq!(image_src("asset:/img/a.png"), "/assets/img/a.png");
        assert_eq!(image_src("https://x.dev/a.png"), "https://x.dev/a.png");
    }

    #[test]
    fn video_props() {
        let video = nsh_core::VideoProps {
            source: Some("https://cdn.example.com/v.mp4".into()),
            muted: true,
            paused: true,
            rate: 1.5,
            ..Default::default()
        };
        let op = item(&MountItem::NativeProps {
            id: 9,
            props: NativeProps::Video(Box::new(video)),
        })
        .unwrap();
        assert_eq!(op[0], "vd");
        assert_eq!(op[1], 9);
        assert_eq!(op[2]["src"], "https://cdn.example.com/v.mp4");
        assert_eq!(op[2]["autoplay"], false);
        assert_eq!(op[2]["paused"], true);
        assert_eq!(op[2]["loop"], false);
        assert_eq!(op[2]["muted"], true);
        assert_eq!(op[2]["rate"], 1.5);
        assert!(op[2].get("volume").is_none());
    }

    #[test]
    fn borders_encode_separately_from_view_css() {
        let mut style = ViewStyle {
            background_color: Color(0x2466_48ff),
            border_radius: Points(12.0),
            ..ViewStyle::default()
        };
        style.borders.widths.top = Points(1.0);
        style.borders.widths.right = Points(1.0);
        style.borders.widths.bottom = Points(4.0 / 3.0);
        style.borders.widths.left = Points(0.0);
        style.borders.colors = [
            Color(0x1122_33ff),
            Color(0x4455_6680),
            Color(0x7788_99ff),
            Color(0x0000_00ff),
        ];
        style.borders.style = BorderStyle::Dashed;

        assert_eq!(
            css(&style),
            "background-color:rgb(36,102,72);border-radius:12px;"
        );
        assert_eq!(
            border_css(&style).as_deref(),
            Some(
                "border-top:1px dashed rgb(17,34,51);border-right:1px dashed rgba(68,85,102,0.5);border-bottom:1.33px dashed rgb(119,136,153);"
            )
        );
        assert_eq!(border_css(&ViewStyle::default()), None);

        let batch_val = batch(&MountBatch {
            items: vec![
                MountItem::ViewStyle {
                    id: 5,
                    style: Box::new(style),
                },
                MountItem::ViewStyle {
                    id: 6,
                    style: Box::new(ViewStyle::default()),
                },
            ],
        });
        assert_eq!(
            batch_val,
            json!([
                [
                    "s",
                    5,
                    "background-color:rgb(36,102,72);border-radius:12px;",
                    null,
                    "border-top:1px dashed rgb(17,34,51);border-right:1px dashed rgba(68,85,102,0.5);border-bottom:1.33px dashed rgb(119,136,153);"
                ],
                ["s", 6, ""]
            ])
        );
        let ops = batch_val.as_array().unwrap();
        assert_eq!(ops[0].as_array().unwrap().len(), 5);
        assert!(ops[0][3].is_null());
        assert_eq!(ops[1].as_array().unwrap().len(), 3);
    }

    #[test]
    fn border_overlay_emits_and_clears_via_runtime() {
        use nsh_core::{element::Root, prelude::*};

        use crate::{Device, Runtime, text::ApproxMeasure};

        #[component]
        fn BorderToggle() -> impl IntoElement {
            let bordered = signal(true);
            view()
                .on_press(move || bordered.update(|v| *v = !*v))
                .border(move || if bordered.get() { px(1.5) } else { px(0.0) })
                .border_color(rgb(0x112233))
                .rounded(px(8.0))
                .child(view().w(px(16.0)).h(px(16.0)))
        }

        let mut runtime = Runtime::start(
            Root::of::<BorderToggle>(),
            Vec::new(),
            Device::default(),
            ApproxMeasure,
        )
        .unwrap();
        let first = runtime.pump();
        let ops: Vec<Value> = first
            .batches
            .iter()
            .flat_map(|b| b.as_array().unwrap().clone())
            .collect();
        assert!(
            ops.iter().all(|op| op[0] != "bd"),
            "separate bd ops must not be emitted: {ops:?}"
        );
        let box_id = ops
            .iter()
            .find(|op| op[0] == "e" && op[2].as_u64().unwrap() & 1 == 1)
            .map(|op| op[1].as_u64().unwrap() as u32)
            .expect("a pressable bordered view");
        let style_op = ops
            .iter()
            .rev()
            .find(|op| op[0] == "s" && op[1] == box_id)
            .expect("a view style op");
        assert_eq!(style_op.as_array().unwrap().len(), 5);
        assert!(
            !style_op[2].as_str().unwrap().contains("border-top:"),
            "container css must not include border declarations: {style_op:?}"
        );
        assert!(
            style_op[2].as_str().unwrap().contains("border-radius:8px;"),
            "container css must keep border-radius: {style_op:?}"
        );
        assert!(
            style_op[3].is_null(),
            "slot 3 is reserved as null: {style_op:?}"
        );
        assert_eq!(
            style_op[4],
            "border-top:1.5px solid rgb(17,34,51);border-right:1.5px solid rgb(17,34,51);border-bottom:1.5px solid rgb(17,34,51);border-left:1.5px solid rgb(17,34,51);"
        );
        assert!(
            ops.iter()
                .filter(|op| op[0] == "s" && op[1] != box_id)
                .all(|op| op.as_array().unwrap().len() == 3),
            "plain views must emit 3-element s ops: {ops:?}"
        );

        let cleared = runtime.event(box_id, "onPress");
        let next_ops: Vec<Value> = cleared
            .batches
            .iter()
            .flat_map(|b| b.as_array().unwrap().clone())
            .collect();
        let cleared_style = next_ops
            .iter()
            .rev()
            .find(|op| op[0] == "s" && op[1] == box_id)
            .expect("a cleared view style op");
        assert_eq!(
            cleared_style.as_array().unwrap().len(),
            3,
            "borderless update must omit trailing border slot: {cleared_style:?}"
        );
        assert!(
            cleared_style[2]
                .as_str()
                .unwrap()
                .contains("border-radius:8px;")
        );
        assert!(!cleared_style[2].as_str().unwrap().contains("border-top:"));
    }
}
