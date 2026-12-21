//! Storage: what this device keeps of a server's library. The cache as a
//! bar, how much of what plays it keeps and how far ahead it fetches,
//! removing what was cached to play or everything, and what each mark means.
//! Hidden on a desktop with no server, where there is nothing to keep.

use std::time::Duration;

use crate::components::{
    Availability, AvailabilityMark, Button, ButtonKind, FieldWidth, Picker, ProgressRing, Slider,
    Stepper, TextField, Toggle,
};
use crate::theme::Look;
use koan_kit::app::input::{InputEvent, InputState, TextContentType};
use koan_kit::app::*;
use koan_runtime::{CacheUsage, Settings};

use super::cache::{self, Keeping};
use crate::engine::engine;
use crate::mirror::{Mirror, Slice};
use crate::settings::Ctx;
use crate::settings::form::{Row, page, section};
use crate::settings::model::{Uses, bytes};
use crate::settings::sheet::{Action, Sheet};

/// How often the bar is read again while the cache moves.
const USAGE_EVERY: Duration = Duration::from_secs(1);

pub struct StoragePane {
    ctx: Ctx,
    cache_limit: Entity<InputState>,
    /// "Up to a limit" chosen and no limit typed yet: nothing is written,
    /// and nothing deleted, until there is a number.
    choosing_limit: bool,
    /// The limit's own question is up: focus moving into it blurs the field,
    /// which must not ask again.
    asking_limit: bool,
    cache: Entity<Slice<u64>>,
    /// Download ahead's stop while its slider is dragged, written when let go.
    ahead_held: Option<u32>,
    usage: CacheUsage,
    usage_reading: bool,
    usage_again: bool,
    _usage: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl StoragePane {
    pub fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let limit = ctx
            .model
            .read(cx)
            .settings()
            .map(|s| cache::limit_gb(&s.cache_limit))
            .unwrap_or_default();
        let cache_limit = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::theme::label("50"))
                .content(TextContentType::Unspecified)
                .default_value(limit)
        });
        let mirror = cx.global::<Mirror>().clone();
        let cache = mirror.cache.clone();
        let subscriptions = vec![
            cx.observe(&ctx.model, |_, _, cx| cx.notify()),
            cx.observe(&cache, |pane, _, cx| {
                pane.ask_usage(cx);
                cx.notify();
            }),
            // A save or an unsave moves bytes between the bar's kinds
            // without changing the total, and is a library write.
            cx.observe(&mirror.library, |pane, _, cx| pane.ask_usage(cx)),
            cx.subscribe_in(
                &cache_limit,
                window,
                |pane, _, event: &InputEvent, window, cx| {
                    // Focus moving into the limit's own question blurs the
                    // field too: that question is the one being asked. Any
                    // other sheet takes the typed limit with it.
                    let commit = match event {
                        InputEvent::PressEnter { .. } => true,
                        InputEvent::Blur => !pane.asking_limit,
                        _ => false,
                    };
                    if commit {
                        pane.commit_cache_limit(window, cx);
                    }
                },
            ),
        ];
        let mut pane = Self {
            ctx,
            cache_limit,
            choosing_limit: false,
            asking_limit: false,
            cache,
            ahead_held: None,
            usage: CacheUsage::default(),
            usage_reading: false,
            usage_again: false,
            _usage: Task::ready(()),
            _subscriptions: subscriptions,
        };
        pane.ask_usage(cx);
        pane
    }

    /// Reads the cache by kind, or, with a read under way, reads again once
    /// it and a pause have passed.
    fn ask_usage(&mut self, cx: &mut Context<Self>) {
        if self.usage_reading {
            self.usage_again = true;
            return;
        }
        self.usage_reading = true;
        let read = engine(cx).cache_usage();
        self._usage = cx.spawn(async move |this, cx| {
            let usage = read.await;
            this.update(cx, |this, cx| {
                if let Ok(usage) = usage
                    && this.usage != usage
                {
                    this.usage = usage;
                    cx.notify();
                }
            })
            .ok();
            cx.background_executor().timer(USAGE_EVERY).await;
            this.update(cx, |this, cx| {
                this.usage_reading = false;
                if std::mem::take(&mut this.usage_again) {
                    this.ask_usage(cx);
                }
            })
            .ok();
        });
    }

    fn keep(&mut self, choice: Keeping, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.ctx.model.read(cx).settings() else {
            return;
        };
        let keeping = Keeping::of(&settings.cache_limit);
        if choice == Keeping::Limited {
            self.choosing_limit = keeping != Keeping::Limited;
            if self.choosing_limit {
                self.cache_limit.update(cx, |s, cx| s.focus(window, cx));
            }
            cx.notify();
            return;
        }
        // Back from a limit not yet typed, to what is already set.
        self.choosing_limit = false;
        cx.notify();
        if choice == keeping {
            return;
        }
        let stored = self.cache.read(cx).0;
        if choice == Keeping::Off && stored > 0 {
            self.confirm_limit("0".into(), stored, window, cx);
        } else {
            let limit = if choice == Keeping::Off { "0" } else { "" };
            self.set_limit(limit.into(), cx);
        }
    }

    fn set_limit(&mut self, limit: String, cx: &mut Context<Self>) {
        self.choosing_limit = false;
        self.ctx.model.update(cx, |m, cx| {
            if m.settings().is_some_and(|s| s.cache_limit != limit) {
                m.edit(cx, move |s| s.cache_limit = limit.clone());
            }
        });
    }

    /// Asks before downloads are deleted, saying how much is stored.
    fn confirm_limit(
        &mut self,
        limit: String,
        stored: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = if limit == "0" {
            "Keep only what plays next?".to_owned()
        } else {
            format!("Lower the limit to {limit}?")
        };
        let message = if limit == "0" {
            format!(
                "{} of downloads are stored. Files cached to play that are not in the queue ahead are deleted now. What you offlined stays.",
                bytes(stored)
            )
        } else {
            format!(
                "{} of downloads are stored. Those over the limit are deleted now, the tracks played longest ago first. What you offlined stays.",
                bytes(stored)
            )
        };
        let pane = cx.entity();
        let kept = pane.clone();
        let sheet = Sheet::new(title)
            .message(message)
            // Cancelled, the field shows the limit kept, so leaving it does
            // not ask again.
            .dismiss_with("Cancel", move |window, cx| {
                kept.update(cx, |pane, cx| {
                    pane.asking_limit = false;
                    pane.show_stored_limit(window, cx)
                })
            })
            .action(
                Action::new("Delete Cached Files", move |_, _, cx| {
                    let limit = limit.clone();
                    pane.update(cx, |pane, cx| {
                        pane.asking_limit = false;
                        pane.set_limit(limit, cx)
                    })
                })
                .destructive(),
            );
        self.asking_limit = true;
        self.ctx
            .sheets
            .update(cx, |s, cx| s.show(sheet, window, cx));
    }

    /// The field back to the limit stored.
    fn show_stored_limit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.ctx.model.read(cx).settings() else {
            return;
        };
        let stored = cache::limit_gb(&settings.cache_limit);
        self.cache_limit
            .update(cx, |s, cx| s.set_value(stored, window, cx));
    }

    fn commit_cache_limit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.cache_limit.read(cx).value().to_string();
        let Some(settings) = self.ctx.model.read(cx).settings() else {
            return;
        };
        if typed.trim() == cache::limit_gb(&settings.cache_limit) {
            return;
        }
        let current = settings.cache_limit.clone();
        match cache::parse_limit(&typed) {
            None => {}
            Some(Err(why)) => self.ctx.model.update(cx, |m, cx| m.report(why, cx)),
            Some(Ok(limit)) => {
                let stored = self.cache.read(cx).0;
                if cache::lowers(&limit, &current, stored) {
                    self.confirm_limit(limit, stored, window, cx);
                } else {
                    self.set_limit(limit, cx);
                }
            }
        }
    }

    /// The cache against its limit, and how much is stored.
    fn usage_section(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let stored = self.cache.read(cx).0;
        let mut rows = vec![Row::new("Using").value(bytes(stored)).into_any_element()];
        if let Some(bar) = crate::downloads::usage_bar(&self.usage) {
            rows.push(bar.into_any_element());
        }
        section(Some("On this device"), rows, None, look)
    }

    /// Removing what was cached to play, or everything, saved included.
    fn remove_section(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let busy = self.ctx.model.read(cx).conflicts(Uses::DOWNLOADS);
        let stored = self.cache.read(cx).0;
        let cached = {
            let entity = entity.clone();
            Button::new("clear-cached", ButtonKind::Compact)
                .label("Remove…")
                .disabled(busy || self.usage.fetched == 0)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |pane, cx| pane.confirm_clear_cached(window, cx))
                })
        };
        let all = Button::new("clear-all", ButtonKind::Compact)
            .label("Remove…")
            .destructive(true)
            .disabled(busy || stored == 0)
            .on_click(move |_, window, cx| {
                entity.update(cx, |pane, cx| pane.confirm_clear_all(window, cx))
            });
        section(
            Some("Remove"),
            vec![
                Row::new("Cached files")
                    .value(bytes(self.usage.fetched))
                    .control(cached)
                    .into_any_element(),
                Row::new("Everything").value(bytes(stored)).control(all).into_any_element(),
            ],
            Some("Cached files go and what you offlined stays. Everything takes the offlined files too, and unofflines them.".into()),
            look,
        )
    }

    /// What each mark beside a track means.
    fn key_section(&self, look: &Look) -> AnyElement {
        let mark = |state: Availability| AvailabilityMark::new(Some(state)).into_any_element();
        let ring = ProgressRing::new(Some(0.6), look.palette.muted.hsla()).into_any_element();
        let row = |what: &'static str, glyph: AnyElement| {
            Row::new(what).control(glyph).into_any_element()
        };
        let mut rows = vec![
            row(
                "On the server, not on this device",
                mark(Availability::Stored {
                    on_server: true,
                    on_disk: false,
                }),
            ),
            row(
                "Cached to play: goes when the cache needs the room",
                mark(Availability::Stored {
                    on_server: true,
                    on_disk: true,
                }),
            ),
            row(
                "Offlined, still to download",
                mark(Availability::Saved {
                    on_disk: false,
                    reachable: true,
                }),
            ),
            row(
                "Offlined: stays until you unoffline it",
                mark(Availability::Saved {
                    on_disk: true,
                    reachable: true,
                }),
            ),
            row(
                "Offlined, waiting for the server",
                mark(Availability::Saved {
                    on_disk: false,
                    reachable: false,
                }),
            ),
            row("Downloading", ring),
        ];
        if !crate::mobile::handheld() {
            rows.push(row(
                "In your music folders",
                mark(Availability::Stored {
                    on_server: false,
                    on_disk: true,
                }),
            ));
        }
        section(
            Some("What the marks mean"),
            rows,
            Some("Offlining is asking to keep something here: it downloads by itself and eviction never takes it. Caching is what is here now, offlined or not.".into()),
            look,
        )
    }

    fn downloads(&self, settings: &Settings, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let keeping = Keeping::of(&settings.cache_limit);
        let shown = if self.choosing_limit {
            Keeping::Limited
        } else {
            keeping
        };
        let stops = cache::ahead_stops(settings.download_ahead);
        let last = (stops.len() - 1) as f32;
        let ahead = self
            .ahead_held
            .unwrap_or_else(|| stops[cache::ahead_stop(&stops, settings.download_ahead)]);
        let ahead_index = stops.iter().position(|s| *s == ahead).unwrap_or(0);

        let workers = {
            let model = self.ctx.model.clone();
            Stepper::new(
                "workers",
                "Parallel downloads",
                settings.download_workers as i64,
                1..=16,
            )
            .shown(settings.download_workers.to_string())
            .on_change(move |n, _, cx| {
                let n = *n as u32;
                model.update(cx, |m, cx| m.edit(cx, move |s| s.download_workers = n))
            })
        };
        let ahead_slider = {
            let (moving, landing) = (entity.clone(), entity.clone());
            Slider::new("ahead", ahead_index as f32 / last)
                .named("download ahead")
                .ends("0", "∞")
                .step(1.0 / last)
                .on_change(move |f, _, cx| {
                    let to = stops[(f.clamp(0.0, 1.0) * last).round() as usize];
                    moving.update(cx, |pane, cx| {
                        if pane.ahead_held != Some(to) {
                            pane.ahead_held = Some(to);
                            cx.notify();
                        }
                    })
                })
                .on_commit(move |_, _, cx| {
                    landing.update(cx, |pane, cx| {
                        let Some(to) = pane.ahead_held.take() else {
                            return;
                        };
                        pane.ctx
                            .model
                            .update(cx, |m, cx| m.edit(cx, move |s| s.download_ahead = Some(to)))
                    })
                })
        };
        let keeping_picker = Picker::new(
            "keeping",
            Keeping::ALL.map(Keeping::label),
            Keeping::ALL.iter().position(|k| *k == shown),
        )
        .named("keep cached files")
        .on_change({
            let entity = entity.clone();
            move |index, window, cx| {
                let choice = Keeping::ALL[*index];
                entity.update(cx, |pane, cx| pane.keep(choice, window, cx))
            }
        });

        let mut rows = vec![
            workers.into_any_element(),
            Row::new(format!("Download ahead: {}", cache::ahead_label(ahead)))
                .stacked()
                .control(div().w_full().child(ahead_slider))
                .into_any_element(),
            Row::new("Keep cached files")
                .control(keeping_picker)
                .into_any_element(),
        ];
        if shown == Keeping::Limited {
            rows.push(
                Row::new("Limit in GB")
                    .control(TextField::new(&self.cache_limit).width(FieldWidth::Number))
                    .into_any_element(),
            );
        }
        let note = cache::downloads_note(ahead, keeping);
        section(
            Some("Caching"),
            rows,
            (!note.is_empty()).then(|| note.into()),
            look,
        )
    }

    /// Asks, then deletes what was cached to play; what was saved stays.
    fn confirm_clear_cached(&self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.ctx.model.clone();
        let sheet = Sheet::new("Remove cached files?")
            .message(format!(
                "Deletes the {} of tracks cached to play. What you offlined stays. They are cached again when they play.",
                bytes(self.usage.fetched)
            ))
            .action(
                Action::new("Remove Cached Files", move |_, _, cx| {
                    model.update(cx, |m, cx| m.clear_unsaved(cx))
                })
                .destructive(),
            );
        self.ctx
            .sheets
            .update(cx, |s, cx| s.show(sheet, window, cx));
    }

    /// Asks, then deletes every download and unsaves everything.
    fn confirm_clear_all(&self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.ctx.model.clone();
        let sheet = Sheet::new("Remove everything?")
            .message(format!(
                "Deletes all {} of downloads, offlined ones too, and unofflines everything. Your music stays on the server.",
                bytes(self.cache.read(cx).0)
            ))
            .action(
                Action::new("Remove Everything", move |_, _, cx| {
                    model.update(cx, |m, cx| m.clear_cache(cx))
                })
                .destructive(),
            );
        self.ctx
            .sheets
            .update(cx, |s, cx| s.show(sheet, window, cx));
    }
}

impl Render for StoragePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let Some(settings) = self.ctx.model.read(cx).settings().cloned() else {
            return page("storage", &look, Vec::new());
        };
        let mut sections = vec![
            self.usage_section(&look, cx),
            self.downloads(&settings, &look, cx),
        ];
        sections.push(section(
            Some("Covers"),
            vec![{
                let model = self.ctx.model.clone();
                Toggle::new(
                    "preload-covers",
                    "Fetch every record's cover ahead",
                    settings.preload_covers,
                )
                .on_change(move |on, _, cx| {
                    let on = *on;
                    model.update(cx, |m, cx| m.edit(cx, move |s| s.preload_covers = on))
                })
                .into_any_element()
            }],
            Some("Covers are fetched in the background, after what is on screen, so browsing never waits for one. They are kept with the downloads and count against the same limit. Turning this off removes nothing already fetched.".into()),
            &look,
        ));
        sections.push(self.remove_section(&look, cx));
        sections.push(self.key_section(&look));
        page("storage", &look, sections)
    }
}
