//! What else has been gathered about an artist or record: pictures, reviews
//! and controversies, after the text on the page, and the picture across its
//! top. Each is there only once there is something in it, opens with a few,
//! and leads to where every item is from.

use std::rc::Rc;
use std::time::{Duration, Instant};

use koan_core::gathered::{quotation, review_url, stars};
use koan_kit::app::*;
use koan_runtime::{Controversy, Gathered, Picture, Review};

use super::tile::Grid;
use super::tokens::{Paint, Type};
use crate::components::{
    Cover, CoverArt, FadeIn, Masthead, SectionHeading, Stack, Stars, Strip, StripState, Text,
};
use crate::pictures::Seen;
use crate::theme::{Measure, Space, Tone};

/// What the reviews open with: those quoted, and those that are a score.
const QUOTES: usize = 4;
const SCORES: usize = 6;
/// Text longer than this opens clamped.
const CLAMP: usize = 160;
/// How many pictures an artist's page fetches to choose the one across it.
const CONSIDERED: usize = 6;

/// A page whose answer was not complete asks again as more is gathered of its
/// own, and this often where nothing says that it was, for as long as a server
/// looks for it.
pub const PATIENCE: Duration = Duration::from_secs(2 * 60);
pub const PAUSE: Duration = Duration::from_secs(5);

/// What a page holds of it, and which sections are shown whole.
#[derive(Default)]
pub struct Extras {
    pub found: Gathered,
    pub all_reviews: bool,
    pub all_controversies: bool,
}

fn link(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(a11y::Role::Link)
        .aria_label(label.clone())
        .cursor_pointer()
        .underline()
        .child(label)
}

fn more(
    id: &'static str,
    label: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stack {
    Stack::row()
        .type_role(Type::Fine)
        .tone(Tone::Muted)
        .child(link(id, label).role(a11y::Role::Button).on_click(on_click))
}

fn section(id: &'static str, title: &'static str, body: Stack) -> AnyElement {
    Stack::block()
        .w_full()
        .child(SectionHeading::new(title))
        .child(FadeIn::new(id, body.w_full()))
        .into_any_element()
}

/// "Greg Kot, 1997", or whichever of them is known.
fn byline(review: &Review) -> Option<String> {
    let year = review.published_at.as_deref().and_then(|at| at.get(..4));
    let said = [review.author.as_deref(), year];
    let said: Vec<&str> = said.into_iter().flatten().collect();
    (!said.is_empty()).then(|| said.join(", "))
}

pub fn reviews(
    extras: &Extras,
    p: &Paint,
    grid: Grid,
    on_more: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    // Two abreast where each still has a readable measure.
    let gap = p.look.space(Space::Xl);
    let columns = grid.columns as f32;
    let room = grid.side * columns + grid.gap * (columns - 1.0);
    // Short of half by a hair, so rounding never wraps the second.
    let half = (room - gap) / 2.0 - Pixels::from(1.0);
    let across = if half >= p.look.spaced(340.0) {
        half.min(p.look.measure(Measure::Prose))
    } else {
        room.min(p.look.measure(Measure::Prose))
    };
    let all = &extras.found.reviews;
    if all.is_empty() {
        return None;
    }
    // Those with words lead, as on a film's poster; the rest are a list of
    // scores.
    let (quoted, scored): (Vec<_>, Vec<_>) = all
        .iter()
        .enumerate()
        .partition(|(_, review)| review.excerpt.is_some());
    let most = |of: &[(usize, &Review)], few: usize| {
        if extras.all_reviews {
            of.len()
        } else {
            few.min(of.len())
        }
    };
    let (quotes, scores) = (most(&quoted, QUOTES), most(&scored, SCORES));
    let left = all.len() - quotes - scores;
    let across_page = |gap_y: Space, cells: Vec<Stack>| {
        div()
            .flex()
            .flex_wrap()
            .w(room)
            .gap_x(gap)
            .gap_y(p.look.space(gap_y))
            .children(cells)
    };
    let quotes: Vec<Stack> = quoted[..quotes]
        .iter()
        .map(|(i, review)| {
            Stack::column()
                .space(Space::S)
                .w(across)
                .children(verdict(review, Type::TitleSmall))
                .children(
                    review
                        .excerpt
                        .as_deref()
                        .map(|words| Text::new(Type::Body).w_full().child(quotation(words))),
                )
                .child(credit(*i, review))
        })
        .collect();
    let scores: Vec<Stack> = scored[..scores]
        .iter()
        .map(|(i, review)| {
            Stack::row()
                .space(Space::M)
                .w(across)
                .items_baseline()
                .justify_between()
                .child(credit(*i, review))
                .children(verdict(review, Type::Control))
        })
        .collect();
    let body = Stack::column()
        .space(Space::L)
        .when(!quotes.is_empty(), |d| {
            d.child(across_page(Space::Xl, quotes))
        })
        .when(!scores.is_empty(), |d| {
            d.child(across_page(Space::M, scores))
        })
        .when(left > 0, |d| {
            d.child(more("reviews-more", format!("{left} more"), on_more))
        });
    Some(section("reviews", "reviews", body))
}

/// The score: in stars where it was printed so, else as it was printed.
fn verdict(review: &Review, role: Type) -> Option<AnyElement> {
    let rating = review.rating.as_deref()?;
    Some(match stars(rating) {
        Some(score) => {
            let id = SharedString::from(format!("verdict-{}", review.url));
            Stars::new(id, score.halves, score.of)
                .role(role)
                .into_any_element()
        }
        None => Text::new(role)
            .tone(Tone::Strong)
            .flex_none()
            .max_w_1_2()
            .child(rating.to_owned())
            .into_any_element(),
    })
}

/// Who said it: the publication, leading to the review where it is online,
/// then the critic and the year.
fn credit(i: usize, review: &Review) -> Stack {
    let publication = review.publication.clone();
    Stack::row()
        .space(Space::S)
        .min_w_0()
        .flex_wrap()
        .items_baseline()
        .type_role(Type::Control)
        .child(match review_url(&review.url).map(str::to_owned) {
            Some(url) => link(("review", i), publication)
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element(),
            // Said aloud too: text alone is not.
            None => div()
                .id(("review", i))
                .role(a11y::Role::Label)
                .aria_label(publication.clone())
                .child(publication)
                .into_any_element(),
        })
        .children(byline(review).map(|by| Text::new(Type::Fine).tone(Tone::Muted).child(by)))
}

/// The picture across the top of an artist's page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Across {
    /// Its place among the artist's.
    pub at: usize,
    /// False while its room alone is kept, the pictures it is chosen from
    /// being on their way.
    pub chosen: bool,
}

/// The first of the artist's pictures that suits the appearance, `dark` or
/// light, or where none does the nearest to it. Only those wider than they are
/// tall and large enough to fill a window: a portrait would lose all but a
/// slice of itself there. While `patient`, one still coming is waited for
/// before any after it is taken. The one `held` across the page already gives
/// way only to one that suits where it does not.
pub fn across(
    all: &[Picture],
    dark: bool,
    patient: bool,
    held: Option<i64>,
    mut seen: impl FnMut(i64) -> Seen,
) -> Option<Across> {
    let chosen = |at| Some(Across { at, chosen: true });
    let unsuited = |seen| matches!(seen, Seen::Here(light) if !Masthead::suits(light, dark));
    let held = held
        .and_then(|id| all.iter().position(|p| p.id == id))
        .map(|at| (at, seen(all[at].id)))
        .filter(|(_, seen)| *seen != Seen::Gone);
    if let Some((at, seen)) = held
        && !unsuited(seen)
    {
        return chosen(at);
    }
    // Cut short before any is asked for: each failure would otherwise have
    // another fetched in its place.
    let wide: Vec<(usize, Seen)> = all
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            p.aspect.is_some_and(|aspect| aspect >= 1.3) && p.width.is_none_or(|w| w >= 1000)
        })
        .take(CONSIDERED)
        .map(|(at, p)| (at, seen(p.id)))
        .filter(|(_, seen)| *seen != Seen::Gone)
        .collect();
    let mut nearest: Option<(usize, f64)> = None;
    for (at, seen) in &wide {
        match *seen {
            Seen::Here(light) if Masthead::suits(light, dark) => return chosen(*at),
            Seen::Here(light) => {
                if nearest.is_none_or(|(_, was)| if dark { light < was } else { light > was }) {
                    nearest = Some((*at, light));
                }
            }
            Seen::Coming if patient && held.is_none() => {
                return Some(Across {
                    at: *at,
                    chosen: false,
                });
            }
            Seen::Coming | Seen::Gone => {}
        }
    }
    match held.map(|(at, _)| at).or(nearest.map(|(at, _)| at)) {
        Some(at) => chosen(at),
        None => wide.first().map(|(at, _)| Across {
            at: *at,
            chosen: false,
        }),
    }
}

/// `across`, or the room for it, `room` large, `found` on a page drawn without
/// it (`Masthead::found`). Opens the viewer.
pub fn banner(
    all: &Rc<[Picture]>,
    Across { at, chosen }: Across,
    name: SharedString,
    room: Size<Pixels>,
    found: Option<(Instant, Pixels)>,
    cx: &mut App,
) -> Option<Masthead> {
    let picture = all.get(at)?;
    let (all, credit) = (all.clone(), picture.credit.clone());
    let label = format!("show pictures, {credit}");
    let banner = Masthead::new(
        "artist-banner",
        room,
        label,
        credit,
        move |_, window, cx| {
            crate::artwork::show_pictures(all.clone(), at, name.clone(), window, cx)
        },
    )
    .when_some(found, |d, (at, height)| d.found(at, height));
    if !chosen {
        return Some(banner);
    }
    Some(
        banner
            .arriving(crate::pictures::just_landed(picture.id, cx))
            .art(crate::pictures::art(picture.id, false, cx))
            .art(crate::pictures::art(picture.id, true, cx)),
    )
}

/// An artist's pictures in one row that scrolls sideways, each cut square to
/// the album grid's tiles; a press opens the viewer there, where it is whole.
/// The one at `apart`, already at the head of the page, is left to it.
pub fn pictures(
    all: &Rc<[Picture]>,
    apart: Option<usize>,
    name: SharedString,
    grid: Grid,
    along: &StripState,
) -> Option<AnyElement> {
    let shown: Vec<usize> = (0..all.len()).filter(|at| Some(*at) != apart).collect();
    if shown.is_empty() {
        return None;
    }
    let (all, count, side) = (all.clone(), shown.len(), grid.side);
    let tile = move |ix: usize, near: bool, _: &mut Window, cx: &mut App| {
        let at = shown[ix];
        let picture = &all[at];
        let id = picture.id;
        let art = if near {
            crate::pictures::art(id, false, cx)
        } else {
            CoverArt::Loading
        };
        let credit = SharedString::from(picture.credit.clone());
        let label = format!("picture {} of {}, {credit}", at + 1, all.len());
        let (all, name) = (all.clone(), name.clone());
        div()
            .id(("picture", id as u64))
            .role(a11y::Role::Button)
            .aria_label(label)
            .cursor_pointer()
            .tooltip(move |window, cx| crate::components::Tooltip::view(credit.clone(), window, cx))
            .child(Cover::new(art, side).id(("picture-cover", id as u64)))
            .on_click(move |_, window, cx| {
                crate::artwork::show_pictures(all.clone(), at, name.clone(), window, cx)
            })
            .into_any_element()
    };
    let columns = (grid.side, grid.gap, grid.columns);
    let strip = Strip::new("pictures-section", "pictures", along, columns, count, tile);
    Some(FadeIn::new("pictures", strip).fill().into_any_element())
}

pub fn controversies(
    extras: &Extras,
    on_more: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let all: &[Controversy] = &extras.found.controversies;
    if all.is_empty() {
        return None;
    }
    let whole = extras.all_controversies;
    // Only what is offered whole under "more" is cut short.
    let long = |c: &Controversy| c.text.len() > CLAMP || c.text.contains('\n');
    let cut = !whole && all.iter().any(long);
    let accounts = all.iter().enumerate().map(|(i, account)| {
        let url = account.url.clone();
        let mut text = Text::new(Type::Control)
            .tone(Tone::Muted)
            .measure(Measure::Prose)
            .child(account.text.replace('\n', "\n\n"));
        if !whole && long(account) {
            text = text.line_clamp(4).text_ellipsis();
        }
        // A heading that only repeats the section's says nothing.
        let named = !account.heading.to_lowercase().starts_with("controvers");
        Stack::column()
            .space(Space::Xs)
            .w_full()
            .when(named, |d| {
                d.child(Text::new(Type::Control).child(account.heading.clone()))
            })
            .child(text)
            .child(
                Stack::row().type_role(Type::Fine).tone(Tone::Muted).child(
                    link(
                        ("controversy", i),
                        format!("from {}", account.source.to_lowercase()),
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url)),
                ),
            )
    });
    let body = Stack::column()
        .space(Space::M)
        .children(accounts)
        .when(cut, |d| {
            d.child(more("controversies-more", "more".to_owned(), on_more))
        });
    Some(section("controversies", "controversies", body))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(id: i64, aspect: Option<f32>, width: Option<u32>) -> Picture {
        Picture {
            id,
            width,
            aspect,
            heading: false,
            url: "https://p".into(),
            credit: String::new(),
        }
    }

    fn chosen(at: usize) -> Option<Across> {
        Some(Across { at, chosen: true })
    }

    fn room(at: usize) -> Option<Across> {
        Some(Across { at, chosen: false })
    }

    #[test]
    fn a_wide_and_large_picture_goes_across_the_page() {
        let tall = picture(1, Some(0.7), Some(4000));
        let small = picture(2, Some(1.5), Some(640));
        let unknown = picture(3, None, Some(4000));
        let none = [tall.clone(), small, unknown];
        let here = |_| Seen::Here(0.0);
        assert_eq!(across(&none, true, true, None, here), None);
        let one = [tall, picture(4, Some(1.8), None)];
        assert_eq!(across(&one, true, true, None, here), chosen(1));
        assert_eq!(across(&one, true, true, None, |_| Seen::Gone), None);
    }

    #[test]
    fn the_picture_across_the_page_suits_the_appearance() {
        let all: Vec<Picture> = (0..4)
            .map(|id| picture(id, Some(1.5), Some(2000)))
            .collect();
        let of = |lights: [f64; 4]| move |id: i64| Seen::Here(lights[id as usize]);
        // The first that suits, not the darkest or the lightest.
        let mixed = of([0.4, 0.1, 0.02, 0.9]);
        assert_eq!(across(&all, true, true, None, mixed), chosen(1));
        assert_eq!(across(&all, false, true, None, mixed), chosen(0));
        // Where none does, the nearest to it.
        assert_eq!(
            across(&all, true, true, None, of([0.6, 0.5, 0.3, 0.9])),
            chosen(2)
        );
        assert_eq!(
            across(&all, false, true, None, of([0.01, 0.12, 0.05, 0.02])),
            chosen(1)
        );
    }

    #[test]
    fn a_picture_still_coming_is_waited_for_only_so_long() {
        let all: Vec<Picture> = (0..3)
            .map(|id| picture(id, Some(1.5), Some(2000)))
            .collect();
        let late = |id| match id {
            0 => Seen::Gone,
            1 => Seen::Coming,
            _ => Seen::Here(0.05),
        };
        assert_eq!(across(&all, true, true, None, late), room(1));
        assert_eq!(across(&all, true, false, None, late), chosen(2));
        assert_eq!(across(&all, false, false, None, late), chosen(2));
        // One that suits is taken whatever comes after it.
        let first = |id| match id {
            0 => Seen::Here(0.05),
            _ => Seen::Coming,
        };
        assert_eq!(across(&all, true, true, None, first), chosen(0));
        // With nothing to choose from yet the room is kept.
        assert_eq!(across(&all, true, false, None, |_| Seen::Coming), room(0));
    }

    #[test]
    fn the_picture_held_gives_way_only_to_one_that_suits() {
        let all: Vec<Picture> = (0..3)
            .map(|id| picture(id, Some(1.5), Some(2000)))
            .collect();
        let of = |lights: [f64; 3]| move |id: i64| Seen::Here(lights[id as usize]);
        // One listed before it later on does not take its place.
        let dark = of([0.02, 0.05, 0.9]);
        assert_eq!(across(&all, true, true, Some(1), dark), chosen(1));
        // One that does not suit holds it until one that does is here, and is
        // not changed for one a little nearer.
        let coming = |id| match id {
            0 => Seen::Coming,
            1 => Seen::Here(0.5),
            _ => Seen::Here(0.9),
        };
        assert_eq!(across(&all, true, true, Some(2), coming), chosen(2));
        let landed = of([0.02, 0.5, 0.9]);
        assert_eq!(across(&all, true, false, Some(2), landed), chosen(0));
        // One that is gone is no longer held.
        let gone = |id| match id {
            2 => Seen::Gone,
            _ => Seen::Here(0.05),
        };
        assert_eq!(across(&all, true, true, Some(2), gone), chosen(0));
    }

    #[test]
    fn failures_have_no_further_pictures_fetched() {
        let all: Vec<Picture> = (0..40)
            .map(|id| picture(id, Some(1.5), Some(2000)))
            .collect();
        let mut asked = 0;
        let found = across(&all, true, true, None, |_| {
            asked += 1;
            Seen::Gone
        });
        assert_eq!((found, asked), (None, CONSIDERED));
    }

    #[test]
    fn a_byline_is_what_is_known_of_it() {
        let by = |author: Option<&str>, at: Option<&str>| {
            byline(&Review {
                publication: "Q".into(),
                url: "https://q".into(),
                rating: None,
                author: author.map(String::from),
                published_at: at.map(String::from),
                excerpt: None,
            })
        };
        assert_eq!(by(Some("A"), Some("1997-07")).as_deref(), Some("A, 1997"));
        assert_eq!(by(None, Some("1997")).as_deref(), Some("1997"));
        assert_eq!(by(Some("A"), None).as_deref(), Some("A"));
        assert_eq!(by(None, None), None);
    }
}
