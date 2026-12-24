//! The transport on a phone, as the iOS app has it. At a phone's width there
//! is room for the sleeve, what is playing and two buttons: the mini player
//! along the foot, whose tap opens Now Playing, the page everything else is
//! on (the art or the lyrics, the names leading to their pages, the heart,
//! the seek bar, the controls).

use super::*;
use crate::components::KoanInsets as _;
use crate::components::{Inset, Stack, Text};
use crate::theme::{Space, Tone};

/// What the transport is drawn as.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Form {
    /// The desktop's bar.
    #[default]
    Bar,
    /// The phone's mini player.
    Mini,
    /// The phone's Now Playing.
    Full,
}

/// The mini player, tapped: Now Playing is asked for.
pub struct Expand;
/// Now Playing's close: tapped (`None`), or swiped down and already on its
/// way off the screen, gone after the length it carries.
pub struct Collapse(pub Option<std::time::Duration>);
/// Now Playing's title, tapped: the playing track's details are asked for.
pub struct ShowInfo(pub i64);

impl EventEmitter<Expand> for Transport {}
impl EventEmitter<Collapse> for Transport {}
impl EventEmitter<ShowInfo> for Transport {}

impl Transport {
    /// Draws the transport as `form` from now on. The phone's forms follow
    /// the playhead themselves: the mini player's line and Now Playing's
    /// times.
    pub fn set_form(&mut self, form: Form, cx: &mut Context<Self>) {
        self.form = form;
        self.seek.update(cx, |seek, cx| seek.set_form(form, cx));
        self.playhead_followed = (form != Form::Bar).then(|| {
            let playhead = cx.global::<Mirror>().playhead.clone();
            cx.observe(&playhead, |_, _, cx| cx.notify())
        });
        cx.notify();
    }

    pub(super) fn mini(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Paint::of(window, cx);
        let now: NowPlaying = self.playback.read(cx).0.clone();
        let entry = now.entry.as_ref();
        self.scale = window.scale_factor();
        let sleeve = crate::components::AccessoryBar::picture(&p.look);
        self.cover = covers::art(entry.and_then(|e| e.album_id), sleeve, self.scale, cx);
        let playing =
            now.state == PlayState::Playing || (now.state == PlayState::Stopped && now.waiting);
        // The playhead's line glides on the GPU from the engine's last anchor,
        // as the seek bar does: no frame is drawn between the anchors.
        let anchor = *cx.global::<Mirror>().playhead.read(cx);
        let duration = super::known_duration(now.duration_ms, entry.and_then(|e| e.duration_ms));
        let share = if duration > 0 {
            let at = anchor.at(std::time::Instant::now(), duration);
            self.mini_glide.set(
                (anchor.position_ms as f64 / duration as f64) as f32,
                if anchor.playing {
                    1000.0 / duration as f32
                } else {
                    0.0
                },
                anchor.at,
            );
            (at as f32 / duration as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let detail = entry.map(|e| {
            if e.album.is_empty() {
                e.artist.clone()
            } else {
                format!("{} · {}", e.artist, e.album)
            }
        });
        let title = entry
            .map(|e| e.title.clone())
            .unwrap_or_else(|| theme::label("nothing playing").to_string());
        let has_entry = entry.is_some();
        let album_id = entry.and_then(|e| e.album_id).unwrap_or(0) as u64;
        let track_id = entry.and_then(|e| e.track_id).unwrap_or(0) as u64;
        let weak = cx.entity().downgrade();
        let menu = self
            .lib
            .clone()
            .zip(entry.and_then(|e| e.track_id.map(|track| (track, e.album_id))))
            .map(|(lib, (track, album))| super::playing_menu(lib, track, album));
        let controls = crate::components::ControlGroup::new()
            // Where the music plays, a thumb away on every page, as on iOS:
            // the glyph alone, lit while another device is controlled, so
            // the names keep the bar's width.
            .control(self.control_button(false, &p, window, cx))
            .control(
                Button::icon_only(
                    "mini-play-pause",
                    if playing { Icon::Pause } else { Icon::Play },
                    if playing { "pause" } else { "play" },
                )
                .disabled(!has_entry)
                .on_click(|_, _, cx| command(cx, "play/pause", |e| e.toggle_play_pause())),
            )
            .control(
                Button::icon_only("mini-next", Icon::Next, "next")
                    .disabled(!has_entry)
                    .on_click(|_, _, cx| command(cx, "next", |e| e.next())),
            );
        // The bar opens Now Playing, by a tap or pushed up by a finger, as
        // iOS players open. A new record's sleeve and a new track's names
        // fade in over what they replace, as Now Playing's do.
        let bar = crate::components::AccessoryBar::new("mini-player")
            .progress(share, Some(&self.mini_glide))
            .when(has_entry, |bar| {
                bar.on_open(move |_, cx| {
                    weak.update(cx, |_, cx| cx.emit(Expand)).ok();
                })
            })
            .child(crate::components::FadeIn::new(
                ElementId::NamedInteger("mini-sleeve".into(), album_id),
                Cover::new(self.cover.clone(), sleeve),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // Held, the playing track's menu, as a row's hold opens.
                    .when_some(menu, |d, menu| {
                        d.koan_context_menu("mini-menu", window, cx, menu)
                    })
                    .child(crate::components::FadeIn::new(
                        ElementId::NamedInteger("mini-titles".into(), track_id),
                        // A title too long for the bar scrolls through what
                        // it cuts, twice for each track.
                        crate::components::TwoLines::new(title)
                            .ticking(("mini-title-ticker", track_id), 2)
                            .when_some(detail, |lines, detail| lines.subtitle(detail)),
                    )),
            )
            .child(controls);
        // A first track's bar rises into the foot over "nothing playing".
        crate::components::Shifted::new(
            ElementId::NamedInteger("mini-arrives".into(), has_entry as u64),
            Point::new(
                Pixels::ZERO,
                if has_entry {
                    crate::components::AccessoryBar::height(&p.look)
                } else {
                    Pixels::ZERO
                },
            ),
            bar,
        )
        .into_any_element()
    }

    pub(super) fn full(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Paint::of(window, cx);
        let now: NowPlaying = self.playback.read(cx).0.clone();
        let entry = now.entry.as_ref();
        self.scale = window.scale_factor();
        let viewport = window.viewport_size();
        let margin = p.space(Space::Xl);
        // The art as wide as the page between its margins, and no more than
        // about half its height, so the controls stay on screen.
        let side = (viewport.width - margin * 2.).min(viewport.height * 0.45);
        self.cover = covers::art(entry.and_then(|e| e.album_id), side, self.scale, cx);
        let playing =
            now.state == PlayState::Playing || (now.state == PlayState::Stopped && now.waiting);
        if !self.lyrics_shown {
            self.lyrics = None;
        }
        // The heart and the track's menu, compact, on a line of their own
        // under the art, so the names below have the page's width.
        let heart =
            entry
                .and_then(|e| e.track_id)
                .zip(self.feed.as_ref())
                .map(|(track, (feed, _))| {
                    let item = crate::library::drag::Playable::Track(track);
                    let on = feed.read(cx).is_favourite(item);
                    let feed = feed.clone();
                    crate::components::Heart::new(("np-full-heart", track as u64), on)
                        .role(TypeRole::Meta)
                        .on_click(move |_, _, cx| {
                            feed.update(cx, |feed, cx| feed.toggle_favourite(item, cx))
                        })
                });
        // The track's menu, as the rows' hold opens it: its record, its
        // artist, a playlist, the queue, its details.
        let more = entry
            .and_then(|e| e.track_id.map(|track| (track, e.album_id)))
            .zip(self.lib.clone())
            .map(|((track, album), lib)| {
                div()
                    .koan_menu_on_press("np-more", window, cx, move |m, _, cx| {
                        crate::library::actions::menu(
                            m,
                            &lib,
                            std::sync::Arc::from([crate::library::drag::Playable::Track(track)]),
                            album,
                            None,
                            cx,
                        )
                    })
                    .child(
                        Button::icon_only("np-more-button", Icon::More, "more")
                            .role(TypeRole::Meta),
                    )
            });
        let mut actions = (heart.is_some() || more.is_some()).then(|| {
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_end()
                .children(heart)
                .children(more)
        });
        let stage = match (self.lyrics_shown, &self.lyrics) {
            (true, Some(lyrics)) => lyrics
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            _ => {
                let art = Cover::new(self.cover.clone(), side);
                // At the stage's foot, so the actions and the names follow
                // it closely.
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_end()
                    .child(art)
                    .children(actions.take().map(|actions| actions.w(side)))
                    .into_any_element()
            }
        };
        let titles = entry.map(|e| {
            let album = e.album_id.map(crate::navigator::Route::Album);
            let credit = links::credit(
                &e.artist_credit,
                &e.artist,
                |ix| ElementId::NamedInteger("np-full-artist".into(), ix as u64),
                &self.nav,
                p.ink,
            );
            // A held name opens its own menu, held elsewhere the track's.
            let menu = self
                .lib
                .clone()
                .zip(e.track_id)
                .map(|(lib, track)| super::playing_menu(lib, track, e.album_id));
            Stack::column()
                .space(Space::S)
                .w_full()
                .children(actions.take())
                .child(
                    div()
                        .w_full()
                        .when_some(menu, |d, menu| {
                            d.koan_context_menu("np-full-menu", window, cx, menu)
                        })
                        .child(
                            Stack::column()
                                .space(Space::Xs)
                                .w_full()
                                // The title opens the track's details, as on iOS,
                                // and scrolls through what does not fit.
                                .child(
                                    Text::new(TypeRole::TitleSmall)
                                        .tone(Tone::Strong)
                                        .id("np-full-title")
                                        .w_full()
                                        .child(crate::components::Ticker::new(
                                            ElementId::NamedInteger(
                                                "np-full-title-ticker".into(),
                                                e.track_id.unwrap_or_default() as u64,
                                            ),
                                            e.title.clone(),
                                        ))
                                        .when_some(e.track_id, |d, track| {
                                            d.on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(ShowInfo(track))
                                            }))
                                        }),
                                )
                                .child(links::names(credit, TypeRole::Body, p.ink, &p))
                                .when(!e.album.is_empty(), |d| {
                                    d.child(links::names(
                                        vec![
                                            links::ticking_link(
                                                "np-full-album".into(),
                                                ElementId::NamedInteger(
                                                    "np-full-album-ticker".into(),
                                                    e.album_id.unwrap_or_default() as u64,
                                                ),
                                                e.album.clone(),
                                                None,
                                                album,
                                                album.and_then(|route| match route {
                                                    crate::navigator::Route::Album(id) => {
                                                        Some(links::target(
                                                            crate::library::drag::Playable::Album(
                                                                id,
                                                            ),
                                                            None,
                                                        ))
                                                    }
                                                    _ => None,
                                                }),
                                                &self.nav,
                                                p.muted,
                                            )
                                            .into_any_element(),
                                        ],
                                        TypeRole::Meta,
                                        p.muted,
                                        &p,
                                    ))
                                }),
                        ),
                )
        });
        let play_pause = Button::icon_outlined(
            "np-full-play-pause",
            if playing { Icon::Pause } else { Icon::Play },
            if playing { "pause" } else { "play" },
        )
        .on_click(|_, _, cx| command(cx, "play/pause", |e| e.toggle_play_pause()));
        let lyrics_shown = self.lyrics_shown;
        // The bar's menus, as the desktop's: sleep, the device controlled,
        // the output, this output's EQ.
        let sleeping = now.sleep.is_some();
        let sleep = self.menu_button(
            super::Menu::Sleep,
            if sleeping {
                Icon::SleepSet
            } else {
                Icon::Sleep
            },
            if sleeping { "sleeping" } else { "sleep" },
            if sleeping {
                "sleep timer: set".to_owned()
            } else {
                "sleep timer".to_owned()
            },
            true,
            &p,
            window,
            cx,
        );
        let devices = self.control_button(true, &p, window, cx);
        let output = self.menu_button(
            super::Menu::Output,
            Icon::Speaker,
            "output",
            "output".to_owned(),
            true,
            &p,
            window,
            cx,
        );
        let eq = self
            .eq
            .clone()
            .filter(|_| {
                self.outputs
                    .read(cx)
                    .0
                    .as_ref()
                    .is_some_and(|o| o.owner.is_none())
            })
            .map(|eq| self.eq_button(&eq, &p, window, cx));
        let format = now.format.as_ref().map(format_badge);
        // The system's insets are padding of their own: the page's margins
        // go inside them.
        let page = Stack::column()
            .space(Space::L)
            .inset_bottom(Space::L)
            .size_full()
            .px(margin)
            .child(
                div().flex().items_center().child(
                    Button::icon_only("np-close", Icon::Expand, "close")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Collapse(None)))),
                ),
            )
            // The art and the lyrics, a new record's sleeve and a new track's
            // names fade in over what they replace rather than snapping.
            .child(
                div().flex_1().min_h_0().child(
                    crate::components::FadeIn::new(
                        ElementId::NamedInteger(
                            if self.lyrics_shown {
                                "np-lyrics"
                            } else {
                                "np-art"
                            }
                            .into(),
                            entry.and_then(|e| e.album_id).unwrap_or(0) as u64,
                        ),
                        stage,
                    )
                    .fill(),
                ),
            )
            .children(titles.map(|titles| {
                crate::components::FadeIn::new(
                    ElementId::NamedInteger(
                        "np-titles".into(),
                        entry.and_then(|e| e.track_id).unwrap_or(0) as u64,
                    ),
                    titles,
                )
            }))
            .child(
                self.seek.clone().cached(
                    StyleRefinement::default()
                        .w_full()
                        .h(TransportMetrics::SEEK),
                ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .children(controls(&now, play_pause, cx)),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::icon_only("np-lyrics", Icon::Lyrics, "lyrics")
                            .selected(lyrics_shown)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.lyrics_shown = !this.lyrics_shown;
                                if this.lyrics_shown && this.lyrics.is_none() {
                                    this.lyrics = Some(cx.new(crate::lyrics::LyricsPanel::new));
                                }
                                cx.notify();
                            })),
                    )
                    .child(sleep)
                    .child(devices)
                    .child(output)
                    .children(eq),
            )
            // What is playing as it reaches the output.
            .children(format.map(|format| {
                Stack::row()
                    .type_role(TypeRole::Fine)
                    .tone(Tone::Muted)
                    .w_full()
                    .justify_center()
                    .child(format)
            }));
        // Pulled down by a finger it follows, and closes once let go past a
        // fifth of the screen, as the iOS app's does; short of that it goes
        // back. A pan the lyrics can still scroll is theirs.
        let close_at = viewport.height * 0.2;
        // The page is a layer the GPU offsets while a finger holds it or it
        // eases back; nothing is drawn as it moves.
        let layered = self.pull.is_some() || self.released.is_some();
        let page = div()
            .id("now-playing-page")
            .size_full()
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                if event.source != ScrollSource::Touch {
                    return;
                }
                cx.stop_propagation();
                let dy = event
                    .delta
                    .pixel_delta(Pixels::from(16.), window.viewport_size())
                    .y;
                let down = |by: Pixels| Point::new(Pixels::ZERO, by.max(Pixels::ZERO));
                match event.touch_phase {
                    koan_kit::app::platform::TouchPhase::Started => {
                        if this.released == Some(true) {
                            return;
                        }
                        this.returning = None;
                        let at = dy.max(Pixels::ZERO);
                        this.pulled.follow(down(at), window);
                        this.pull = Some(at);
                        this.pull_speed = crate::components::Speed::new();
                        if this.released.take().is_none() {
                            cx.notify();
                        }
                    }
                    // With no pull held, a fling's coasting after the
                    // release decided.
                    koan_kit::app::platform::TouchPhase::Moved => {
                        if let Some(by) = this.pull {
                            let at = (by + dy).max(Pixels::ZERO);
                            this.pulled.follow(down(at), window);
                            this.pull = Some(at);
                            this.pull_speed.step(f32::from(dy));
                        }
                    }
                    koan_kit::app::platform::TouchPhase::Ended => {
                        let Some(by) = this.pull.take() else { return };
                        let at = (by + dy).max(Pixels::ZERO);
                        this.pull_speed.step(f32::from(dy));
                        let speed = this.pull_speed.get();
                        // Past a fifth of the screen, or flicked down.
                        if at > close_at
                            || (speed > crate::components::Speed::FLICK && at > Pixels::from(8.))
                        {
                            this.pulled.follow(down(at), window);
                            this.released = Some(true);
                            // The swipe is spent on closing: its fling does
                            // not carry on into the page uncovered.
                            window.end_touch_scroll();
                            let gone = this.pulled.fling(
                                down(viewport.height),
                                Point::new(0.0, speed),
                                window,
                                cx,
                            );
                            cx.emit(Collapse(Some(gone)));
                        } else {
                            this.ease_back(speed, window, cx);
                        }
                    }
                    koan_kit::app::platform::TouchPhase::Cancelled => {
                        if this.pull.take().is_some() {
                            this.ease_back(0.0, window, cx);
                        }
                    }
                }
            }))
            .clear_of_system(crate::components::Clear::System, window)
            .child(page);
        // On a wash of its own, as the iOS app's bleed is, inside the layer
        // a pull moves: the page and its ground leave together, uncovering
        // the page under them as they go, and nothing changes on screen when
        // Now Playing is let go at the foot.
        let wash = crate::theme::wash::WindowWash::shared(window, cx);
        let page = div()
            .relative()
            .size_full()
            .map(|d| match wash {
                Some(wash) => d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(wash.cached(StyleRefinement::default().size_full())),
                ),
                None => d.bg(p.bg),
            })
            .child(page);
        if layered {
            self.pulled.layer(page).into_any_element()
        } else {
            page.into_any_element()
        }
    }

    /// A pull let go short of closing, moving `speed` points a second down:
    /// the page goes back up on the GPU from the finger's speed, and its
    /// layer is let go once it is in place.
    fn ease_back(&mut self, speed: f32, window: &Window, cx: &mut Context<Self>) {
        self.released = Some(false);
        let length = self
            .pulled
            .release(Point::default(), Point::new(0.0, speed), window, cx);
        self.returning = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(length).await;
            this.update(cx, |this, cx| {
                this.released = None;
                this.returning = None;
                cx.notify();
            })
            .ok();
        }));
    }
}
