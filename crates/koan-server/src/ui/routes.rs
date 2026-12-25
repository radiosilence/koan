//! Written by `sdo` from the files in `routes/`. What is changed here is lost.

use ::askamastar::RouterExt as _;

#[path = "routes"]
pub mod __root {
    #[path = "__root.rs"]
    mod __file;
    pub use __file::*;
}

#[path = "routes"]
pub mod _outside {
    #[path = "_outside.rs"]
    mod __file;
    pub use __file::*;

    #[path = "_outside"]
    pub mod _approvals {
        #[path = "_approvals.rs"]
        mod __file;
        pub use __file::*;

        #[path = "_approvals"]
        pub mod oauth {
            #[path = "oauth"]
            pub mod authorize {
                #[path = "authorize.rs"]
                mod __file;
                pub use __file::*;
            }
        }

        #[path = "_approvals"]
        pub mod pair {
            #[path = "pair.rs"]
            mod __file;
            pub use __file::*;
        }
    }

    #[path = "_outside"]
    pub mod auth {
        #[path = "auth.rs"]
        mod __file;
        pub use __file::*;
    }

    #[path = "_outside"]
    pub mod login {
        #[path = "login.rs"]
        mod __file;
        pub use __file::*;

        #[path = "login/-actions.rs"]
        mod __actions_rs;

        #[path = "login"]
        pub mod _actions {
            pub use super::__actions_rs::*;

            #[path = "-actions/second_step.rs"]
            pub mod second_step;
        }

        #[path = "login/-challenge.rs"]
        pub mod _challenge;
    }

    #[path = "_outside"]
    pub mod setup {
        #[path = "setup.rs"]
        mod __file;
        pub use __file::*;

        #[path = "setup/-actions.rs"]
        pub mod _actions;
    }

    #[path = "_outside"]
    pub mod ui {
        #[path = "ui.rs"]
        mod __file;
        pub use __file::*;
    }
}

#[path = "routes"]
pub mod _signed_in {
    #[path = "_signed-in.rs"]
    mod __file;
    pub use __file::*;

    #[path = "_signed-in"]
    pub mod _shell {
        #[path = "_shell.rs"]
        mod __file;
        pub use __file::*;

        #[path = "_shell"]
        pub mod _admin {
            #[path = "_admin.rs"]
            mod __file;
            pub use __file::*;

            #[path = "_admin"]
            pub mod library {
                #[path = "library"]
                pub mod caches {
                    #[path = "caches.rs"]
                    mod __file;
                    pub use __file::*;
                }

                #[path = "library"]
                pub mod scan {
                    #[path = "scan.rs"]
                    mod __file;
                    pub use __file::*;
                }
            }

            #[path = "_admin"]
            pub mod users {
                #[path = "users.rs"]
                mod __file;
                pub use __file::*;

                #[path = "users/-invites.rs"]
                pub mod _invites;

                #[path = "users/-password.rs"]
                pub mod _password;
            }
        }

        #[path = "_shell"]
        pub mod account {
            #[path = "account.rs"]
            mod __file;
            pub use __file::*;

            #[path = "account/-app_passwords.rs"]
            pub mod _app_passwords;

            #[path = "account/-credentials.rs"]
            pub mod _credentials;

            #[path = "account/-keys.rs"]
            pub mod _keys;

            #[path = "account/-two_step.rs"]
            mod __two_step_rs;

            #[path = "account"]
            pub mod _two_step {
                pub use super::__two_step_rs::*;

                #[path = "-two_step/keys.rs"]
                pub mod keys;
            }
        }

        #[path = "_shell"]
        pub mod album {
            #[path = "album"]
            pub mod id {
                #[path = "$id.rs"]
                mod __file;
                pub use __file::*;
            }
        }

        #[path = "_shell"]
        pub mod albums {
            #[path = "albums.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod artist {
            #[path = "artist"]
            pub mod id {
                #[path = "$id.rs"]
                mod __file;
                pub use __file::*;
            }
        }

        #[path = "_shell"]
        pub mod artists {
            #[path = "artists.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod assistants {
            #[path = "assistants.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod connect {
            #[path = "connect.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod favourite {
            #[path = "favourite.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod favourites {
            #[path = "favourites.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod history {
            #[path = "history.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod index {
            #[path = "index.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod keys {
            #[path = "keys.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod library {
            #[path = "library.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod playlist {
            #[path = "playlist"]
            pub mod id {
                #[path = "$id.rs"]
                mod __file;
                pub use __file::*;
            }
        }

        #[path = "_shell"]
        pub mod playlists {
            #[path = "playlists.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod queue {
            #[path = "queue.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod recent {
            #[path = "recent.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod scrobbling {
            #[path = "scrobbling.rs"]
            mod __file;
            pub use __file::*;

            #[path = "scrobbling"]
            pub mod lastfm {
                #[path = "lastfm"]
                pub mod connect {
                    #[path = "connect.rs"]
                    mod __file;
                    pub use __file::*;
                }

                #[path = "lastfm"]
                pub mod return_ {
                    #[path = "return"]
                    pub mod state {
                        #[path = "$state.rs"]
                        mod __file;
                        pub use __file::*;
                    }
                }
            }
        }

        #[path = "_shell"]
        pub mod search {
            #[path = "search.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod track {
            #[path = "track"]
            pub mod id {
                #[path = "$id"]
                pub mod properties {
                    #[path = "properties.rs"]
                    mod __file;
                    pub use __file::*;
                }
            }
        }

        #[path = "_shell"]
        pub mod tracks {
            #[path = "tracks.rs"]
            mod __file;
            pub use __file::*;
        }

        #[path = "_shell"]
        pub mod ui {
            #[path = "ui"]
            pub mod playlist {
                #[path = "playlist"]
                pub mod id {
                    #[path = "$id"]
                    pub mod others {
                        #[path = "others.rs"]
                        mod __file;
                        pub use __file::*;
                    }
                }
            }
        }
    }

    #[path = "_signed-in"]
    pub mod ui {
        #[path = "ui.rs"]
        mod __file;
        pub use __file::*;
    }
}

#[path = "routes"]
pub mod ui {
    #[path = "ui"]
    pub mod assets {
        #[path = "assets.rs"]
        mod __file;
        pub use __file::*;
    }
}

#[rustfmt::skip]
pub fn router(state: &__root::Context) -> ::axum::Router<__root::Context> {
    ::axum::Router::new()
        .handle(ui::assets::serve)                                        // GET  /ui/assets/{name}
        .merge(_outside::layer(::axum::Router::new()
            .handle(_outside::auth::renew)                                // POST /auth/renew
            .handle(_outside::auth::resume)                               // GET  /auth/resume
            .handle(_outside::auth::sign_out)                             // POST /auth/signout
            .handle(_outside::login::form)                                // GET  /login
            .handle(_outside::setup::form)                                // GET  /setup
            .handle(_outside::ui::renew)                                  // POST /ui/renew
            .handle(_outside::ui::resume)                                 // GET  /ui/resume
            .merge(_outside::_approvals::layer(::axum::Router::new()
                .handle(_outside::_approvals::oauth::authorize::ask)      // GET  /oauth/authorize
                .handle(_outside::_approvals::oauth::authorize::settle)   // POST /oauth/authorize
                .handle(_outside::_approvals::pair::code)                 // GET  /pair
                .handle(_outside::_approvals::pair::confirm)              // GET  /pair/{pair}
                .handle(_outside::_approvals::pair::approve)              // POST /pair/{pair}/approve
                .handle(_outside::_approvals::pair::decline)              // POST /pair/{pair}/decline
            , state))
            .merge(_outside::login::_actions::layer(::axum::Router::new()
                .handle(_outside::login::_actions::sign_in)               // POST /login
                .handle(_outside::login::_actions::with_passkey)          // POST /login/passkey
                .handle(_outside::login::_actions::second_step::answer)   // POST /login/second
            , state))
            .merge(_outside::login::_challenge::layer(::axum::Router::new()
                .handle(_outside::login::_challenge::challenge)           // POST /login/passkey/challenge
            ))
            .merge(_outside::setup::_actions::layer(::axum::Router::new()
                .handle(_outside::setup::_actions::create)                // POST /setup
            , state))
        , state))
        .merge(_signed_in::layer(::axum::Router::new()
            .handle(_signed_in::ui::cover)                                // GET  /ui/cover/{id}
            .handle(_signed_in::ui::picture)                              // GET  /ui/picture/{id}
            .handle(_signed_in::ui::audio)                                // GET  /ui/stream/{id}
            .merge(_signed_in::_shell::layer(::axum::Router::new()
                .page::<_signed_in::_shell::index::Home>()                // GET  /
                .page::<_signed_in::_shell::account::Account>()           // GET  /account
                .handle(_signed_in::_shell::account::_app_passwords::create)  // POST /account/app-passwords
                .handle(_signed_in::_shell::account::_app_passwords::revoke)  // POST /account/app-passwords/{id}/revoke
                .handle(_signed_in::_shell::account::_keys::create)       // POST /account/keys
                .handle(_signed_in::_shell::account::_keys::revoke)       // POST /account/keys/{id}/revoke
                .handle(_signed_in::_shell::account::_two_step::keys::add)  // POST /account/two-step/keys
                .handle(_signed_in::_shell::account::_two_step::keys::begin)  // POST /account/two-step/keys/begin
                .handle(_signed_in::_shell::account::_two_step::remove_key)  // POST /account/two-step/keys/{id}/remove
                .handle(_signed_in::_shell::account::_two_step::new_codes)  // POST /account/two-step/recovery-codes
                .handle(_signed_in::_shell::account::_two_step::begin_totp)  // POST /account/two-step/totp
                .handle(_signed_in::_shell::account::_two_step::confirm_totp)  // POST /account/two-step/totp/confirm
                .handle(_signed_in::_shell::account::_two_step::remove_totp)  // POST /account/two-step/totp/remove
                .page::<_signed_in::_shell::album::id::Album>()           // GET  /album/{id}
                .handle(_signed_in::_shell::album::id::share)             // POST /album/{id}/share
                .handle(_signed_in::_shell::album::id::share_track)       // POST /album/{id}/share/{track}
                .page::<_signed_in::_shell::albums::Albums>()             // GET  /albums
                .page::<_signed_in::_shell::artist::id::Artist>()         // GET  /artist/{id}
                .handle(_signed_in::_shell::artist::id::share)            // POST /artist/{id}/share
                .page::<_signed_in::_shell::artists::Artists>()           // GET  /artists
                .page::<_signed_in::_shell::assistants::Assistants>()     // GET  /assistants
                .handle(_signed_in::_shell::connect::moved)               // GET  /connect
                .handle(_signed_in::_shell::favourite::toggle)            // POST /favourite/{kind}/{id}/{on}
                .page::<_signed_in::_shell::favourites::Favourites>()     // GET  /favourites
                .page::<_signed_in::_shell::history::History>()           // GET  /history
                .handle(_signed_in::_shell::history::forget)              // POST /history/forget
                .handle(_signed_in::_shell::keys::moved)                  // GET  /keys
                .page::<_signed_in::_shell::library::Library>()           // GET  /library
                .page::<_signed_in::_shell::playlist::id::Playlist>()     // GET  /playlist/{id}
                .page::<_signed_in::_shell::playlists::Playlists>()       // GET  /playlists
                .page::<_signed_in::_shell::queue::Queue>()               // GET  /queue
                .handle(_signed_in::_shell::queue::draw)                  // POST /queue/rows
                .page::<_signed_in::_shell::recent::RecentlyPlayed>()     // GET  /recent
                .page::<_signed_in::_shell::scrobbling::Scrobbling>()     // GET  /scrobbling
                .page::<_signed_in::_shell::scrobbling::lastfm::connect::ConnectLastfm>()  // GET  /scrobbling/lastfm/connect
                .handle(_signed_in::_shell::scrobbling::disconnect_lastfm)  // POST /scrobbling/lastfm/disconnect
                .page::<_signed_in::_shell::scrobbling::lastfm::return_::state::LastfmReturn>()  // GET  /scrobbling/lastfm/return/{state}
                .handle(_signed_in::_shell::scrobbling::connect)          // POST /scrobbling/listenbrainz
                .handle(_signed_in::_shell::scrobbling::disconnect)       // POST /scrobbling/listenbrainz/disconnect
                .page::<_signed_in::_shell::search::Search>()             // GET  /search
                .page::<_signed_in::_shell::track::id::properties::Properties>()  // GET  /track/{id}/properties
                .page::<_signed_in::_shell::tracks::Tracks>()             // GET  /tracks
                .handle(_signed_in::_shell::ui::playlist::id::others::others)  // GET  /ui/playlist/{id}/others
                .merge(_signed_in::_shell::_admin::layer(::axum::Router::new()
                    .handle(_signed_in::_shell::_admin::library::caches::clear)  // POST /library/caches/clear
                    .handle(_signed_in::_shell::_admin::library::caches::warm)  // POST /library/caches/warm
                    .handle(_signed_in::_shell::_admin::library::scan::start)  // POST /library/scan
                    .page::<_signed_in::_shell::_admin::users::Users>()   // GET  /users
                    .handle(_signed_in::_shell::_admin::users::create)    // POST /users
                    .handle(_signed_in::_shell::_admin::users::delete)    // POST /users/{id}/delete
                    .handle(_signed_in::_shell::_admin::users::_invites::reissue)  // POST /users/{id}/invite
                    .handle(_signed_in::_shell::_admin::users::_password::set)  // POST /users/{id}/password
                    .handle(_signed_in::_shell::_admin::users::_password::ask)  // POST /users/{id}/password/form
                    .handle(_signed_in::_shell::_admin::users::_invites::reset)  // POST /users/{id}/password/reset
                    .handle(_signed_in::_shell::_admin::users::set_role)  // POST /users/{id}/role
                    .handle(_signed_in::_shell::_admin::users::turn_off_two_step)  // POST /users/{id}/two-step/remove
                ))
            , state))
        , state))
}
