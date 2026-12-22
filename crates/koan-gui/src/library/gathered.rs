//! What else has been gathered about an artist or record: a band of pictures
//! under the artist's header, reviews and controversies after the text on the
//! page. Each is there only once there is something in it, opens with a few,
//! and leads to where every item is from.

use std::ops::Range;
use std::rc::Rc;

use koan_kit::app::*;
use koan_runtime::{Controversy, Gathered, Picture, Review};

use super::tile::Grid;
use super::tokens::{Paint, Type};
use crate::components::{Cover, FadeIn, SectionHeading};
use crate::components::{Stack, Text};
use crate::theme::{Look, Space, Tone};

/// What the reviews open with: those quoted, and those that are a score.
const QUOTES: usize = 4;
const SCORES: usize = 6;
/// The most characters of a quotation.
const QUOTED: usize = 200;
/// The widest text runs, as the page's own text.
const MEASURE: f32 = 680.0;
/// Text longer than this opens clamped.
const CLAMP: usize = 160;

/// A page whose answer was not complete asks again as more is gathered of its
/// own, and this often where nothing says that it was, for as long as a server
/// looks for it.
pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(2 * 60);
pub const PAUSE: std::time::Duration = std::time::Duration::from_secs(5);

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
        half.min(p.look.spaced(MEASURE))
    } else {
        room.min(p.look.spaced(MEASURE))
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
                .children(verdict(review, Type::Title, Type::TitleSmall))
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
                .children(verdict(review, Type::Body, Type::Control))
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

/// A score as stars where it is out of four or five, as those are printed;
/// any other, a grade or marks out of ten or a hundred, stays as it was given.
fn stars(rating: &str) -> Option<String> {
    let (score, best) = rating.split_once('/')?;
    let (score, best): (f32, f32) = (score.trim().parse().ok()?, best.trim().parse().ok()?);
    let halves = score * 2.0;
    if !(best == 4.0 || best == 5.0) || !(0.0..=best).contains(&score) || halves.fract() != 0.0 {
        return None;
    }
    let (full, half) = (score as usize, halves as usize % 2);
    Some(format!(
        "{}{}{}",
        "★".repeat(full),
        "½".repeat(half),
        "☆".repeat(best as usize - full - half)
    ))
}

/// `starred` is the larger role: a star fills less of its line than a figure.
fn verdict(review: &Review, starred: Type, printed: Type) -> Option<Stateful<Div>> {
    let rating = review.rating.as_deref()?;
    let (shown, role) = match stars(rating) {
        Some(stars) => (stars, starred),
        None => (rating.to_owned(), printed),
    };
    Some(
        div()
            .id(SharedString::from(format!("verdict-{}", review.url)))
            .role(a11y::Role::Label)
            .aria_label(rating.to_owned())
            .flex_none()
            .child(Text::new(role).tone(Tone::Strong).child(shown)),
    )
}

/// In quotation marks of its own, whatever it came with. One too long for a
/// poster ends at a sentence, or failing that at a word. One taken from the
/// middle of a sentence says so.
fn quotation(words: &str) -> String {
    let bare = words.trim().trim_matches(['"', '“', '”']);
    let open = if bare.starts_with(char::is_lowercase) {
        "“…"
    } else {
        "“"
    };
    let Some((most, _)) = bare.char_indices().nth(QUOTED) else {
        return format!("{open}{bare}”");
    };
    let opening = &bare[..most];
    let sentence = opening
        .rmatch_indices(['.', '!', '?'])
        .map(|(at, _)| at + 1)
        .find(|end| bare[*end..].starts_with(char::is_whitespace));
    if let Some(end) = sentence.filter(|end| *end > most / 4) {
        return format!("{open}{}”", &bare[..end]);
    }
    let word = opening.rfind(char::is_whitespace).unwrap_or(most);
    let cut = opening[..word].trim_end_matches(|c: char| !c.is_alphanumeric());
    format!("{open}{cut}…”")
}

/// Who said it: the publication, leading to the review, then the critic and
/// the year.
fn credit(i: usize, review: &Review) -> Stack {
    let url = review.url.clone();
    Stack::row()
        .space(Space::S)
        .min_w_0()
        .flex_wrap()
        .items_baseline()
        .type_role(Type::Control)
        .child(
            link(("review", i), review.publication.clone())
                .on_click(move |_, _, cx| cx.open_url(&url)),
        )
        .children(byline(review).map(|by| Text::new(Type::Fine).tone(Tone::Muted).child(by)))
}

/// How a band sets pictures of `aspects` across `width`: rows filled edge to
/// edge at one height each, near `target` and never above it, at most `most`
/// of them. A row short of pictures keeps `target` and ends where they do.
fn rows(
    aspects: &[f32],
    width: f32,
    target: f32,
    gap: f32,
    most: usize,
) -> Vec<(Range<usize>, f32)> {
    let mut rows = Vec::new();
    let mut start = 0;
    while start < aspects.len() && rows.len() < most {
        let (mut end, mut across) = (start, 0.0);
        let room = |end: usize| (width - gap * (end - start).saturating_sub(1) as f32).max(1.0);
        while end < aspects.len() && across * target < room(end) {
            across += aspects[end];
            end += 1;
        }
        rows.push((start..end, (room(end) / across).min(target)));
        start = end;
    }
    rows
}

/// A picture's shape in the band: a panorama or a pillar is cut to its
/// middle, and is whole in the viewer.
fn banded(picture: &Picture) -> f32 {
    picture.aspect.unwrap_or(1.0).clamp(0.67, 2.2)
}

/// The band of pictures under an artist's header, each opening the viewer on
/// itself, and its height. The one already in the header is left to it.
pub fn pictures(
    all: &Rc<[Picture]>,
    name: SharedString,
    grid: Grid,
    window: &mut Window,
    cx: &mut App,
) -> Option<(AnyElement, Size<Pixels>)> {
    let look = Look::of(window, cx);
    let shown: Vec<(usize, &Picture)> =
        all.iter().enumerate().filter(|(_, p)| !p.heading).collect();
    if shown.is_empty() {
        return None;
    }
    let columns = grid.columns as f32;
    let width = f32::from(grid.side) * columns + f32::from(grid.gap) * (columns - 1.0);
    let gap = f32::from(look.space(Space::S));
    let (target, most) = if look.compact { (130.0, 2) } else { (210.0, 1) };
    let target = target * look.scale.size;
    let aspects: Vec<f32> = shown.iter().map(|(_, p)| banded(p)).collect();
    let rows = rows(&aspects, width, target, gap, most);
    let height = rows.iter().map(|(_, h)| h).sum::<f32>() + gap * (rows.len() - 1) as f32;
    let count = all.len();
    let band = Stack::column()
        .space(Space::S)
        .children(rows.into_iter().map(|(range, high)| {
            Stack::row()
                .space(Space::S)
                .children(shown[range].iter().map(|&(at, picture)| {
                    let art = crate::pictures::art(picture.id, false, cx);
                    let frame = Size {
                        width: Pixels::from(banded(picture) * high),
                        height: Pixels::from(high),
                    };
                    let (all, name) = (all.clone(), name.clone());
                    let credit = SharedString::from(picture.credit.clone());
                    div()
                        .id(("picture", picture.id as u64))
                        .role(a11y::Role::Button)
                        .aria_label(format!("picture {} of {count}, {credit}", at + 1))
                        .cursor_pointer()
                        .tooltip(move |window, cx| {
                            crate::components::Tooltip::view(credit.clone(), window, cx)
                        })
                        .child(Cover::sized(art, frame).id(("picture-cover", picture.id as u64)))
                        .on_click(move |_, window, cx| {
                            crate::artwork::show_pictures(all.clone(), at, name.clone(), window, cx)
                        })
                }))
        }));
    Some((
        band.into_any_element(),
        Size {
            width: Pixels::from(width),
            height: Pixels::from(height),
        },
    ))
}

pub fn controversies(
    extras: &Extras,
    p: &Paint,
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
            .w_full()
            .min_w_0()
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
        .max_w(p.look.spaced(MEASURE))
        .children(accounts)
        .when(cut, |d| {
            d.child(more("controversies-more", "more".to_owned(), on_more))
        });
    Some(section("controversies", "controversies", body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_are_for_scores_printed_as_stars() {
        assert_eq!(stars("4/5").as_deref(), Some("★★★★☆"));
        assert_eq!(stars("3.5/4").as_deref(), Some("★★★½"));
        assert_eq!(stars("0/5").as_deref(), Some("☆☆☆☆☆"));
        for as_given in ["8.1/10", "B+", "6/5", "4.2/5", "85/100", "NaN/5"] {
            assert_eq!(stars(as_given), None, "{as_given}");
        }
    }

    #[test]
    fn a_quotation_is_marked_once() {
        assert_eq!(quotation(" \"Well good\" "), "“Well good”");
        assert_eq!(quotation("Well good"), "“Well good”");
        assert_eq!(quotation("is well good"), "“…is well good”");
    }

    #[test]
    fn a_long_quotation_ends_at_a_sentence_or_a_word() {
        let sentence = "It is brimming with genuine emotion, and with rather more words than that.";
        let long = format!("{sentence} {}", "é and ".repeat(60));
        assert_eq!(quotation(&long), format!("“{sentence}”"));
        let run_on = quotation(&"énorme, ".repeat(60));
        assert!(run_on.ends_with("énorme…”"), "{run_on}");
        assert!(run_on.chars().count() <= QUOTED + 4);
    }

    #[test]
    fn a_band_fills_its_rows_and_never_grows_past_its_height() {
        let set = rows(&[1.5, 1.0, 1.5, 1.0, 2.0], 600.0, 200.0, 10.0, 1);
        let [(range, high)] = &set[..] else {
            panic!("{set:?}")
        };
        assert_eq!(*range, 0..3);
        assert!((high * 4.0 + 20.0 - 600.0).abs() < 0.01 && *high <= 200.0);
        assert_eq!(rows(&[1.0], 600.0, 200.0, 10.0, 2), [(0..1, 200.0)]);
        assert_eq!(rows(&[1.0; 9], 300.0, 150.0, 0.0, 2).len(), 2);
        assert!(rows(&[], 600.0, 200.0, 10.0, 2).is_empty());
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
