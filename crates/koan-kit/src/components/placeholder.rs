//! What a sleeve, a photo or a playlist's face shows while it has none, or
//! none yet: the app icon's ensō, faded back on the ground every cover is
//! laid on. Calm rather than broken-looking, and koan's own rather than a
//! generic note or a grey box. The Mac's `EnsoPlaceholder`.
//!
//! The mark is an SVG the icon assets serve, so GPUI rasterises it once per
//! size into the atlas and every placeholder after that is one sprite.
//!
//! While what it stands for is still loading, the same ensō draws itself
//! instead: the `Spinner`, placed so its stroke lies exactly on the mark's,
//! same diameter, brush and centre, in the mark's colour. Loading turning
//! into no picture leaves the mark where the spinner was, with nothing
//! moving.

use gpui::*;

use crate::theme::Look;

/// The asset path the mark is served at.
pub const ENSO: &str = "koan/enso.svg";

/// The ensō traced from the app icon, in its 512-point space: every fourth
/// of the trace's points, as the Mac's `EnsoShape` keeps them.
pub(crate) const TRACE: &str = "M230.3 401.8 L222.0 399.7 L213.9 397.3 L205.8 394.6 L198.0 391.4 L190.3 387.7 L182.8 383.8\
L175.2 380.0 L167.3 376.2 L159.4 372.4 L151.7 367.8 L145.0 362.1 L139.7 355.0 L135.7 347.0\
L132.6 338.6 L129.7 330.4 L126.3 322.6 L123.0 314.9 L120.2 307.1 L118.3 298.9 L117.2 290.6\
L116.3 282.4 L114.8 274.3 L112.2 266.3 L108.8 258.1 L105.7 249.4 L103.9 240.6 L104.0 231.7\
L106.1 223.0 L109.3 214.8 L113.0 206.8 L116.6 198.8 L120.4 191.0 L124.8 183.6 L130.3 176.8\
L136.9 171.1 L144.2 166.1 L151.1 161.2 L157.2 155.8 L162.4 149.5 L167.2 142.4 L172.4 135.3\
L178.4 128.8 L185.3 123.6 L192.9 119.4 L200.8 115.8 L208.7 112.1 L216.8 108.5 L225.1 105.4\
L233.8 103.8 L242.7 104.1 L251.6 106.4 L260.1 109.7 L268.3 112.9 L276.3 115.2 L284.4 116.6\
L292.6 117.4 L300.9 118.6 L309.0 120.8 L316.8 123.8 L324.5 127.2 L332.4 130.4 L340.6 133.3\
L349.2 136.2 L357.5 140.0 L364.8 145.2 L370.6 152.1 L374.7 160.2 L377.8 168.8 L380.7 177.2\
L383.8 185.2 L387.2 192.8 L390.4 200.6 L392.8 208.6 L394.3 216.9 L395.1 225.2 L396.2 233.3\
L398.3 241.3 L401.3 249.4 L404.7 257.8 L407.4 266.6 L408.3 275.5 L407.2 284.3 L404.5 292.8\
L401.0 300.9 L397.3 308.8 L393.7 316.7 L389.6 324.4 L384.7 331.5 L378.9 337.9 L372.5 343.8\
L366.2 349.4 L360.3 355.3 L354.8 361.6 L349.3 368.0 L343.5 374.2 L337.0 379.8 L329.9 384.6\
L322.4 388.6 L314.6 392.1 L306.6 395.1";

/// The mark as an SVG. Its stroke is lighter than the icon's own, as the
/// Mac's is: at placeholder size the icon's weight reads as a fat ring
/// rather than a brush mark.
pub fn enso_svg() -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><path d="{TRACE}" fill="none" stroke="black" stroke-width="48" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
    )
}

/// What a dial holds in its middle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnsoCentre {
    Empty,
    /// Three bars of unequal height.
    Playing,
    /// Two equal bars.
    Paused,
    /// A tick: something asked for is done.
    Done,
    /// An exclamation mark: it failed.
    Failed,
}

/// The dial's stroke, in the trace's units: about a point and three quarters
/// at a menu bar's size, as its neighbours are drawn.
const DIAL_STROKE: f32 = 36.0;
/// The part of the stroke not yet reached.
const DIAL_REST: f32 = 0.35;

/// The mark as a status icon, black on nothing, for a template image: it
/// fills its square, as icons in a menu bar do, at full strength for the
/// first `share` (0 to 1) of the brush stroke and faint for the rest, with
/// `centre` in the middle. The stroke runs clockwise from the foot.
pub fn enso_dial_svg(share: f32, centre: EnsoCentre) -> String {
    let points: Vec<(f32, f32)> = TRACE
        .split(['M', 'L'])
        .filter_map(|pair| {
            let (x, y) = pair.trim().split_once(' ')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        })
        .collect();
    let (mut from, mut to) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for (x, y) in &points {
        from = (from.0.min(*x), from.1.min(*y));
        to = (to.0.max(*x), to.1.max(*y));
    }
    let (cx, cy) = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
    let side = (to.0 - from.0).max(to.1 - from.1) + DIAL_STROKE;
    // Every path carries its own paint: macOS draws a stroke at full strength
    // whatever its `stroke-opacity` when the stroke is inherited.
    let draw = |path: String, width: f32, opacity: f32| {
        format!(
            r#"<path d="{path}" fill="none" stroke="black" stroke-opacity="{opacity}" stroke-width="{width}" stroke-linecap="round" stroke-linejoin="round"/>"#
        )
    };
    let line = |points: &[(f32, f32)], opacity: f32| {
        let path: Vec<String> = points
            .iter()
            .map(|(x, y)| format!("{x:.1} {y:.1}"))
            .collect();
        draw(format!("M{}", path.join(" L")), DIAL_STROKE, opacity)
    };
    let bar = |x: f32, height: f32, width: f32| {
        let (x, from, to) = (cx + x, cy - height / 2.0, cy + height / 2.0);
        draw(format!("M{x:.1} {from:.1} L{x:.1} {to:.1}"), width, 1.0)
    };
    let share = share.clamp(0.0, 1.0);
    let mut drawn = String::new();
    if share < 1.0 {
        drawn += &line(&points, DIAL_REST);
    }
    if share > 0.0 {
        drawn += &line(&stroke_to(&points, share), 1.0);
    }
    drawn += &match centre {
        EnsoCentre::Empty => String::new(),
        EnsoCentre::Playing => {
            bar(-52.0, 40.0, 30.0) + &bar(0.0, 110.0, 30.0) + &bar(52.0, 65.0, 30.0)
        }
        EnsoCentre::Paused => bar(-32.0, 84.0, 36.0) + &bar(32.0, 84.0, 36.0),
        EnsoCentre::Done => line(
            &[
                (cx - 62.0, cy + 4.0),
                (cx - 16.0, cy + 50.0),
                (cx + 64.0, cy - 48.0),
            ],
            1.0,
        ),
        EnsoCentre::Failed => {
            line(&[(cx, cy - 72.0), (cx, cy + 14.0)], 1.0)
                + &line(&[(cx, cy + 72.0), (cx, cy + 73.0)], 1.0)
        }
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{:.1} {:.1} {side:.1} {side:.1}">{drawn}</svg>"#,
        cx - side / 2.0,
        cy - side / 2.0
    )
}

/// The first `share` of the line through `points`, by its length.
fn stroke_to(points: &[(f32, f32)], share: f32) -> Vec<(f32, f32)> {
    let step = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0).hypot(b.1 - a.1);
    let whole: f32 = points.windows(2).map(|w| step(w[0], w[1])).sum();
    let mut left = whole * share;
    let mut out: Vec<(f32, f32)> = points.first().copied().into_iter().collect();
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let length = step(a, b);
        if length >= left {
            let k = left / length;
            out.push((a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k));
            break;
        }
        out.push(b);
        left -= length;
    }
    out
}

/// The share of the square the mark takes, centred.
const MARK: f32 = 0.48;

/// What a cover shows while it has no picture: the ensō, faded back, or
/// drawing itself while one is on its way.
#[derive(IntoElement)]
pub struct Placeholder {
    size: Size<Pixels>,
    loading: bool,
}

impl Placeholder {
    /// `side` is the square it fills.
    pub fn new(side: Pixels) -> Self {
        Self::sized(size(side, side))
    }

    /// Fills `size`, the mark in its middle: a picture that is not square.
    pub fn sized(size: Size<Pixels>) -> Self {
        Self {
            size,
            loading: false,
        }
    }

    /// Still loading: the mark draws itself.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }
}

impl RenderOnce for Placeholder {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let p = look.palette;
        let ink = p.muted.hsla().opacity(0.5);
        let mark = self.size.width.min(self.size.height) * MARK;
        let ground = div()
            .relative()
            .w(self.size.width)
            .h(self.size.height)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.rule.hsla());
        if !self.loading {
            return ground.child(svg().path(ENSO).size(mark).text_color(ink));
        }
        let (side, offset) = super::spinner::on_mark(mark);
        let middle = self.size.center();
        ground.child(
            div()
                .absolute()
                .left(middle.x + offset.x - side / 2.0)
                .top(middle.y + offset.y - side / 2.0)
                .child(super::Spinner::new(side).color(ink))
                .debug_selector(|| "placeholder-loading".into()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_mark_is_one_open_stroke() {
        let svg = enso_svg();
        assert!(svg.starts_with("<svg"));
        assert_eq!(svg.matches('M').count(), 1);
        assert!(!svg.contains('Z'));
    }

    /// A picture that is not square loads as any other: the ground is all of
    /// it, and the mark in the middle.
    #[gpui::test]
    fn the_mark_is_in_the_middle_whatever_the_shape(cx: &mut TestAppContext) {
        struct Loading(Size<Pixels>);
        impl Render for Loading {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .flex()
                    .items_start()
                    .justify_start()
                    .child(Placeholder::sized(self.0).loading(true))
            }
        }
        cx.update(crate::theme::init);
        let mut middle = |size: Size<Pixels>| {
            let (_, mut cx) = cx.add_window_view(|_, _| Loading(size));
            cx.run_until_parked_with_frame();
            let mark = cx.debug_bounds("placeholder-loading").expect("drawn");
            (mark.center() - size.center(), mark.size)
        };
        let square = middle(size(px(100.), px(100.)));
        assert_eq!(middle(size(px(240.), px(100.))), square);
        assert_eq!(middle(size(px(100.), px(240.))), square);
    }

    #[test]
    fn a_dial_draws_its_share_of_the_stroke() {
        let line = [(0.0, 0.0), (10.0, 0.0), (10.0, 30.0)];
        assert_eq!(
            stroke_to(&line, 0.5),
            [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]
        );
        assert_eq!(stroke_to(&line, 1.0), line);
        // Whole, there is no faint remainder to draw.
        let whole = enso_dial_svg(1.0, EnsoCentre::Empty);
        assert_eq!(whole.matches("<path").count(), 1);
        // An inherited stroke loses its opacity on macOS.
        let playing = enso_dial_svg(0.5, EnsoCentre::Playing);
        assert_eq!(
            playing.matches("<path").count(),
            playing.matches(r#"stroke="black""#).count()
        );
        assert_eq!(
            enso_dial_svg(0.5, EnsoCentre::Empty)
                .matches("<path")
                .count(),
            2
        );
    }
}
