//! The pages, one module per page, named as the nav names it. Each has its
//! address, what is read for it and its view beside each other, and the
//! actions it posts to; [`frame`](super::frame) is what all of them have
//! around their own content.

pub(super) use super::frame::{Refusal, Section};

pub(super) mod account;
pub(super) mod album;
pub(super) mod albums;
pub(super) mod artist;
pub(super) mod artists;
pub(super) mod assistants;
pub(super) mod favourites;
pub(super) mod history;
pub(super) mod library;
pub(super) mod playlist;
pub(super) mod playlists;
pub(super) mod properties;
pub(super) mod queue;
pub(super) mod recently_played;
pub(super) mod scrobbling;
pub(super) mod search;
pub(super) mod tracks;
pub(super) mod users;

#[cfg(test)]
mod tests;
