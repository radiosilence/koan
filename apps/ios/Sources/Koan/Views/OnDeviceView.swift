import KoanFFI
import SwiftUI

/// What is on this device: the records with files here, fully there first,
/// each with a bar showing how much of it is, and their artists. What a phone
/// can play with no signal.
struct OnDeviceView: View {
    @Environment(LibraryModel.self) private var library

    var body: some View {
        ShelfView(
            title: "Downloaded",
            shelf: .downloaded,
            summary: library.visibleShelf,
            empty: EmptyShelf(
                icon: Icon.onDevice,
                title: "Nothing pinned yet",
                detail: "Records you pin to this device appear here, with how much of each is down. Pinned downloads stay until you unpin them."
            )
        )
    }
}
