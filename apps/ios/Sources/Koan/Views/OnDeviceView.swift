import KoanFFI
import SwiftUI

/// What is on this device: the records with files here, fully there first,
/// each with a bar showing how much of it is, and their artists, saved or
/// only cached to play. What can play with no server.
struct OnDeviceView: View {
    @Environment(LibraryModel.self) private var library

    var body: some View {
        ShelfView(
            title: "Downloaded",
            shelf: .downloaded,
            summary: library.visibleShelf,
            empty: EmptyShelf(
                icon: Icon.onDevice,
                title: "Nothing on this device",
                detail: "What can play here without the server: everything cached, offlined or not. What is cached only to play goes when the cache needs the room; offline it to keep it."
            )
        )
    }
}

/// What was saved to this device: the records and artists asked for, arrived
/// or not, each with a bar showing how much of it is here.
struct SavedView: View {
    @Environment(LibraryModel.self) private var library

    var body: some View {
        ShelfView(
            title: "Offlined",
            shelf: .saved,
            summary: library.visibleShelf,
            empty: EmptyShelf(
                icon: Icon.saved,
                title: "Nothing offlined yet",
                detail: "Offline a track, a record or an artist to keep it on this device. It downloads by itself, and stays until you unoffline it."
            )
        )
    }
}
